//! Pending JS Promise settlement table bridged to `compio` completions.

use std::collections::HashMap;

use lumen::embed::Value;

/// Monotonic, never-reused identifier for a pending host-backed Promise.
pub type PromiseId = u64;

/// `Send`-safe host value returned from async I/O completions into JS.
#[derive(Debug, Clone, PartialEq)]
pub enum HostValue {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Bytes(Vec<u8>),
    HeaderPairs(Vec<(String, String)>),
    Object(Vec<(String, HostValue)>),
}

/// Thread-local map from [`PromiseId`] to `(resolve, reject)` JS functions.
pub struct PromiseTable {
    next_id: PromiseId,
    factory: Value,
    entries: HashMap<PromiseId, (Value, Value)>,
}

impl PromiseTable {
    pub fn new(factory: Value) -> Self {
        Self {
            next_id: 1,
            factory,
            entries: HashMap::new(),
        }
    }

    pub fn factory(&self) -> &Value {
        &self.factory
    }

    /// Inserts a `(resolve, reject)` pair and returns a unique [`PromiseId`].
    pub fn insert(&mut self, resolve: Value, reject: Value) -> PromiseId {
        let id = self.next_id;
        self.next_id += 1;
        self.entries.insert(id, (resolve, reject));
        id
    }

    /// Removes and returns the `(resolve, reject)` pair for `id`, if still pending.
    pub fn take(&mut self, id: PromiseId) -> Option<(Value, Value)> {
        self.entries.remove(&id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
