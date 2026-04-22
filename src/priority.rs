//! A progress event.

/// A message's priority level.
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Default, Debug)]
#[repr(u8)]
pub enum PriorityLevel {
    /// A message at the "trace" level.
    #[default]
    Trace = 1,
    /// A message at the "debug" level.
    Debug = 2,
    /// A message at the "info" level.
    Info = 3,
    /// A message at the "warn" level.
    Warn = 4,
    /// A message at the "error" level.
    Error = 5,
}

impl PriorityLevel {
    /// The minimum available priority level (`Self::Trace`).
    pub const MIN: Self = Self::Trace;

    /// The maximum available priority level (`Self::Error`).
    pub const MAX: Self = Self::Error;

    /// All available priority level in increasing order.
    pub const ALL: [Self; 5] = [
        Self::Trace,
        Self::Debug,
        Self::Info,
        Self::Warn,
        Self::Error,
    ];
}
