//! A session's node graph.
//!
//! Lock order: the topology lock is never held while node data or the session
//! registry is locked, and node data is locked before the session registry. An
//! observer never runs under any of these locks.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use parking_lot::{Mutex, RwLock};

use crate::{
    action::{ActionDescriptor, ActionId, ActionSelector},
    error::{GraphError, RequestError},
    session::{Handler, Registry},
    sync_point::{self, SyncPoint},
    task::{Task, TaskKind},
    ProgressId,
};

/// The graph shared by every handle in a session.
pub(crate) struct Graph {
    /// The identifier of the root node.
    root: ProgressId,
    /// The nodes and edges of the graph.
    topology: RwLock<Topology>,
}

/// The topology of a session's graph.
pub(crate) struct Topology {
    /// Every node in the graph, keyed by identifier.
    entries: HashMap<ProgressId, Entry>,
}

/// A node's edges in the topology.
struct Entry {
    /// The node's data.
    node: Arc<Node>,
    /// The node's children and the weights of the edges to them.
    children: Vec<(ProgressId, f64)>,
    /// The identifiers of the node's parents.
    parents: Vec<ProgressId>,
}

/// A node and its outgoing links captured under one topology read.
pub(crate) struct Captured {
    /// The captured node.
    pub(crate) node: Arc<Node>,
    /// The node's captured children and edge weights.
    pub(crate) links: Vec<(ProgressId, f64)>,
}

/// A node's writable data.
pub(crate) struct NodeData {
    /// The node's associated task.
    pub(crate) task: Task,
    /// The actions the node's task advertises.
    pub(crate) actions: Vec<ActionDescriptor>,
}

/// A node in a session's graph.
pub(crate) struct Node {
    /// The node's unique identifier.
    id: ProgressId,
    /// Whether the node is a group, fixed at creation.
    group: bool,
    /// The number of live progress handles for the node.
    handles: AtomicUsize,
    /// The node's writable data.
    data: Mutex<NodeData>,
}

impl Graph {
    /// Creates a graph whose root owns `task`.
    ///
    /// Returns the graph and the root node.
    pub(crate) fn new(task: Task) -> (Arc<Self>, Arc<Node>) {
        let node = Node::new(task);
        let root = node.id;

        let mut entries = HashMap::new();

        entries.insert(
            root,
            Entry {
                node: Arc::clone(&node),
                children: Vec::new(),
                parents: Vec::new(),
            },
        );

        let graph = Arc::new(Self {
            root,
            topology: RwLock::new(Topology { entries }),
        });

        (graph, node)
    }

    /// Returns the root node's identifier.
    pub(crate) fn root(&self) -> ProgressId {
        self.root
    }

    /// Runs `read` under the topology read guard, then releases it.
    pub(crate) fn read<R>(&self, read: impl FnOnce(&Topology) -> R) -> R {
        let result = {
            let topology = self.topology.read();

            read(&topology)
        };

        sync_point::hit(SyncPoint::TopologyReadReleased);

        result
    }

    /// Adds a child owning `task` to `parent` by an edge of `weight`.
    ///
    /// The child's entry and the parent's edge are inserted under one topology
    /// write guard. The caller validates the parent and weight beforehand.
    pub(crate) fn add_child(&self, parent: ProgressId, task: Task, weight: f64) -> Arc<Node> {
        let child = Node::new(task);
        let child_id = child.id;

        {
            let mut topology = self.topology.write();

            topology.entries.insert(
                child_id,
                Entry {
                    node: Arc::clone(&child),
                    children: Vec::new(),
                    parents: vec![parent],
                },
            );

            let parent = topology
                .entries
                .get_mut(&parent)
                .expect("a handle always refers to a node in its graph");

            parent.children.push((child_id, weight));
        }

        child
    }

    /// Links `child` under `parent` by an edge of `weight`.
    ///
    /// Validation and insertion happen under one topology write guard, so two
    /// opposing links cannot both be accepted.
    pub(crate) fn link(
        &self,
        parent: ProgressId,
        child: ProgressId,
        weight: f64,
    ) -> Result<(), GraphError> {
        let mut topology = self.topology.write();

        if child == self.root {
            return Err(GraphError::RootLink);
        }

        let parent_children = &topology
            .entries
            .get(&parent)
            .expect("a handle always refers to a node in its graph")
            .children;

        if parent_children.iter().any(|(id, _)| *id == child) {
            return Err(GraphError::DuplicateLink);
        }

        if reaches(&topology, child, parent) {
            return Err(GraphError::Cycle);
        }

        topology
            .entries
            .get_mut(&parent)
            .expect("a handle always refers to a node in its graph")
            .children
            .push((child, weight));

        topology
            .entries
            .get_mut(&child)
            .expect("a link target is a node in the graph")
            .parents
            .push(parent);

        Ok(())
    }

    /// Reweights the edge from `parent` to `child`.
    ///
    /// Returns whether the weight changed. A missing node or edge is rejected
    /// without a change.
    pub(crate) fn set_link_weight(
        &self,
        parent: ProgressId,
        child: ProgressId,
        weight: f64,
    ) -> Result<bool, GraphError> {
        let mut topology = self.topology.write();

        if !topology.entries.contains_key(&child) {
            return Err(GraphError::UnknownNode);
        }

        let children = &mut topology
            .entries
            .get_mut(&parent)
            .expect("a handle always refers to a node in its graph")
            .children;

        let Some(link) = children.iter_mut().find(|(id, _)| *id == child) else {
            return Err(GraphError::MissingLink);
        };

        if link.1 == weight {
            return Ok(false);
        }

        link.1 = weight;

        Ok(true)
    }

    /// Removes the link from `parent` to `child` and prunes what the removal
    /// no longer retains.
    ///
    /// Returns whether the link existed and the removed nodes. The caller drops
    /// the removed nodes after the topology guard is released. A missing child
    /// is rejected; a missing link is not an error.
    pub(crate) fn unlink(
        &self,
        parent: ProgressId,
        child: ProgressId,
    ) -> Result<(bool, Vec<Arc<Node>>), GraphError> {
        let mut topology = self.topology.write();

        if !topology.entries.contains_key(&child) {
            return Err(GraphError::UnknownNode);
        }

        {
            let parent_entry = topology
                .entries
                .get_mut(&parent)
                .expect("a handle always refers to a node in its graph");

            let Some(position) = parent_entry
                .children
                .iter()
                .position(|(id, _)| *id == child)
            else {
                return Ok((false, Vec::new()));
            };

            parent_entry.children.remove(position);
        }

        topology
            .entries
            .get_mut(&child)
            .expect("a checked child is a node in the graph")
            .parents
            .retain(|id| *id != parent);

        let pruned = self.prune_locked(&mut topology, child);

        Ok((true, pruned))
    }

    /// Prunes `id` when nothing retains it and returns the removed nodes.
    ///
    /// The removed nodes are returned so the caller can drop them and retire
    /// their action registrations after the topology guard is released.
    pub(crate) fn prune_unretained(&self, id: ProgressId) -> Vec<Arc<Node>> {
        let mut topology = self.topology.write();

        self.prune_locked(&mut topology, id)
    }

    /// Removes `id` and every descendant the removal no longer retains.
    ///
    /// The caller holds the topology write guard. Removed entries are returned
    /// so their nodes can be dropped after the guard is released.
    fn prune_locked(&self, topology: &mut Topology, id: ProgressId) -> Vec<Arc<Node>> {
        let mut pruned = Vec::new();
        let mut pending = vec![id];

        while let Some(id) = pending.pop() {
            if self.is_retained(topology, id) {
                continue;
            }

            let Some(entry) = topology.entries.remove(&id) else {
                continue;
            };

            for (child, _) in &entry.children {
                if let Some(child) = topology.entries.get_mut(child) {
                    child.parents.retain(|parent| *parent != id);
                }

                pending.push(*child);
            }

            pruned.push(entry.node);
        }

        pruned
    }

    /// Returns whether `id` is retained by its root role, an incoming link, or
    /// a live handle.
    ///
    /// The handle count is read under the caller's topology guard, so a handle
    /// that still exists cannot be pruned by a concurrent unlink.
    fn is_retained(&self, topology: &Topology, id: ProgressId) -> bool {
        if id == self.root {
            return true;
        }

        let Some(entry) = topology.entries.get(&id) else {
            return false;
        };

        !entry.parents.is_empty() || entry.node.handle_count() > 0
    }
}

/// Returns whether `target` is reachable from `from` through child edges.
fn reaches(topology: &Topology, from: ProgressId, target: ProgressId) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from];

    while let Some(id) = stack.pop() {
        if id == target {
            return true;
        }

        if !seen.insert(id) {
            continue;
        }

        if let Some(entry) = topology.entries.get(&id) {
            stack.extend(entry.children.iter().map(|(child, _)| *child));
        }
    }

    false
}

impl Topology {
    /// Returns the node with `id`, if it is in the topology.
    pub(crate) fn node(&self, id: ProgressId) -> Option<&Arc<Node>> {
        self.entries.get(&id).map(|entry| &entry.node)
    }

    /// Returns whether `task` is reachable from `root` by walking parent edges.
    ///
    /// A node stays in the topology while a handle or another parent retains it,
    /// so presence in the graph does not by itself make a task reachable.
    pub(crate) fn is_reachable(&self, root: ProgressId, task: ProgressId) -> bool {
        if !self.entries.contains_key(&task) {
            return false;
        }

        let mut seen = HashSet::new();
        let mut pending = vec![task];

        while let Some(id) = pending.pop() {
            if id == root {
                return true;
            }

            if !seen.insert(id) {
                continue;
            }

            if let Some(entry) = self.entries.get(&id) {
                pending.extend(entry.parents.iter().copied());
            }
        }

        false
    }

    /// Captures the nodes reachable from `root` once, in post-order.
    pub(crate) fn capture_post_order(&self, root: ProgressId) -> Vec<Captured> {
        let mut order = Vec::new();
        let mut visited = HashSet::new();
        let mut stack = vec![(root, false)];

        while let Some((id, expanded)) = stack.pop() {
            if expanded {
                order.push(id);

                continue;
            }

            if !visited.insert(id) {
                continue;
            }

            stack.push((id, true));

            if let Some(entry) = self.entries.get(&id) {
                for (child, _) in entry.children.iter().rev() {
                    stack.push((*child, false));
                }
            }
        }

        order
            .into_iter()
            .map(|id| {
                let entry = self
                    .entries
                    .get(&id)
                    .expect("every captured node has a topology entry");

                Captured {
                    node: Arc::clone(&entry.node),
                    links: entry.children.clone(),
                }
            })
            .collect()
    }
}

impl Node {
    /// Creates a node owning `task` with one live handle.
    fn new(task: Task) -> Arc<Self> {
        Arc::new(Self {
            id: ProgressId::new_unique(),
            group: task.kind == TaskKind::Group,
            handles: AtomicUsize::new(1),
            data: Mutex::new(NodeData {
                task,
                actions: Vec::new(),
            }),
        })
    }

    /// Registers one additional live handle for the node.
    pub(crate) fn acquire_handle(&self) {
        self.handles.fetch_add(1, Ordering::Relaxed);
    }

    /// Releases one live handle and returns whether it was the last.
    pub(crate) fn release_handle(&self) -> bool {
        self.handles.fetch_sub(1, Ordering::AcqRel) == 1
    }

    /// Returns the number of live handles.
    pub(crate) fn handle_count(&self) -> usize {
        self.handles.load(Ordering::Acquire)
    }

    /// Returns the node's unique identifier.
    pub(crate) fn id(&self) -> ProgressId {
        self.id
    }

    /// Returns whether the node is a group.
    pub(crate) fn is_group(&self) -> bool {
        self.group
    }

    /// Applies `edit` under the node's data lock, then releases it.
    ///
    /// The sync point runs after the lock is released, so an edit never holds
    /// it while a hook runs.
    pub(crate) fn edit<R>(&self, edit: impl FnOnce(&mut NodeData) -> R) -> R {
        let result = {
            let mut data = self.data.lock();

            edit(&mut data)
        };

        sync_point::hit(SyncPoint::NodeEditReleased(self.id));

        result
    }

    /// Resolves `selector` against the node's advertised actions and claims its
    /// handler from `registry` under one node data lock.
    ///
    /// The registry is locked after node data. Holding the data lock across
    /// both steps keeps a concurrent registration from retiring the resolved
    /// identifier before it is claimed.
    ///
    /// # Errors
    ///
    /// Returns [`RequestError::ActionUnavailable`] when a kind selector matches
    /// no advertised action or the claim finds no matching registration, and
    /// [`RequestError::SessionClosed`] when the registry is closed.
    pub(crate) fn claim_action(
        &self,
        selector: &ActionSelector,
        registry: &Mutex<Registry>,
    ) -> Result<(Handler, ActionId), RequestError> {
        let data = self.data.lock();

        let action = match selector {
            ActionSelector::Id(id) => *id,
            ActionSelector::Kind(kind) => data
                .actions
                .iter()
                .find(|action| action.kind.same_slot(kind))
                .map(|action| action.id)
                .ok_or(RequestError::ActionUnavailable)?,
        };

        registry
            .lock()
            .claim(action, self.id)
            .map(|handler| (handler, action))
    }

    /// Clones the node's task and action descriptors under one data lock.
    pub(crate) fn sample(&self) -> (Task, Vec<ActionDescriptor>) {
        let data = self.data.lock();

        (data.task.clone(), data.actions.clone())
    }
}
