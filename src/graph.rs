//! A session's node graph.
//!
//! Lock order: topology, then node data, then the session registry. Node data
//! is never locked while the topology lock is held, and an observer never runs
//! under either lock.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use parking_lot::{Mutex, RwLock};

use crate::{
    error::GraphError,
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
    pub(crate) entries: HashMap<ProgressId, Entry>,
}

/// A node's edges in the topology.
pub(crate) struct Entry {
    /// The node's data.
    pub(crate) node: Arc<Node>,
    /// The node's children and the weights of the edges to them.
    pub(crate) children: Vec<(ProgressId, f64)>,
    /// The identifiers of the node's parents.
    #[allow(dead_code)]
    pub(crate) parents: Vec<ProgressId>,
}

/// A node's writable data.
pub(crate) struct NodeData {
    /// The node's associated task.
    pub(crate) task: Task,
}

/// A node in a session's graph.
pub(crate) struct Node {
    /// The node's unique identifier.
    id: ProgressId,
    /// Whether the node is a group, fixed at creation.
    group: bool,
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

impl Node {
    /// Creates a node owning `task`.
    fn new(task: Task) -> Arc<Self> {
        Arc::new(Self {
            id: ProgressId::new_unique(),
            group: task.kind == TaskKind::Group,
            data: Mutex::new(NodeData { task }),
        })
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

    /// Clones the node's task under one data lock.
    pub(crate) fn sample(&self) -> Task {
        self.data.lock().task.clone()
    }
}
