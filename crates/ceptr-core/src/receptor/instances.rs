use ceptr_tree::{NodeId, SemanticID};

use super::{Receptor, Xaddr};

impl Receptor {
    // === Instance CRUD (maps from _a_new_instance, _a_get_instance, etc.) ===

    /// Store a new instance, returning its [`Xaddr`].
    ///
    /// The `node` should be a detached root in this receptor's tree.
    /// It is stored by reference; the tree retains ownership.
    ///
    /// Maps from `_a_new_instance` / `_r_new_instance` (accumulator.c / receptor.c).
    pub fn new_instance(&mut self, symbol: SemanticID, node: NodeId) -> Xaddr {
        let bucket = self.instances.entry(symbol).or_default();
        bucket.push(Some(node));
        Xaddr { symbol, addr: bucket.len() }
    }

    /// Retrieve an instance by [`Xaddr`].
    ///
    /// Returns the [`NodeId`] if the instance exists and hasn't been deleted.
    ///
    /// Maps from `_a_get_instance` (accumulator.c).
    pub fn get_instance(&self, xaddr: Xaddr) -> Option<NodeId> {
        let bucket = self.instances.get(&xaddr.symbol)?;
        bucket.get(xaddr.addr - 1)?.as_ref().copied()
    }

    /// Update an existing instance.
    ///
    /// Replaces the stored `NodeId` at `xaddr`. Returns `true` if the
    /// xaddr was valid.
    ///
    /// Maps from `_a_set_instance` (accumulator.c).
    pub fn set_instance(&mut self, xaddr: Xaddr, node: NodeId) -> bool {
        if let Some(bucket) = self.instances.get_mut(&xaddr.symbol) {
            if xaddr.addr >= 1 && xaddr.addr <= bucket.len() {
                bucket[xaddr.addr - 1] = Some(node);
                return true;
            }
        }
        false
    }

    /// Delete an instance by [`Xaddr`].
    ///
    /// Marks the slot as deleted. Returns the old [`NodeId`] if it existed.
    ///
    /// Maps from `_a_delete_instance` (accumulator.c).
    pub fn delete_instance(&mut self, xaddr: Xaddr) -> Option<NodeId> {
        let bucket = self.instances.get_mut(&xaddr.symbol)?;
        if xaddr.addr >= 1 && xaddr.addr <= bucket.len() {
            bucket[xaddr.addr - 1].take()
        } else {
            None
        }
    }

    /// Get all instances of a given symbol type.
    ///
    /// Returns a vec of `(Xaddr, NodeId)` for all non-deleted instances.
    ///
    /// Maps from `_a_get_instances` (accumulator.c).
    pub fn get_instances_by_symbol(&self, symbol: SemanticID) -> Vec<(Xaddr, NodeId)> {
        match self.instances.get(&symbol) {
            Some(bucket) => {
                bucket.iter().enumerate()
                    .filter_map(|(i, entry)| {
                        entry.map(|nid| (Xaddr { symbol, addr: i + 1 }, nid))
                    })
                    .collect()
            }
            None => Vec::new(),
        }
    }

    /// Get the total number of stored (non-deleted) instances.
    pub fn instance_count(&self) -> usize {
        self.instances.values()
            .flat_map(|bucket| bucket.iter())
            .filter(|entry| entry.is_some())
            .count()
    }
}

/// Instance store for a receptor — maps Xaddrs to stored tree instances.
///
/// Each stored instance is identified by a 1-based index (its Xaddr)
/// and carries both a semantic type and a reference to a tree node.
/// Provides basic CRUD operations: [`store`](Instances::store),
/// [`get`](Instances::get), [`delete`](Instances::delete).
pub struct Instances {
    entries: Vec<(SemanticID, NodeId)>,
}

impl Instances {
    /// Create an empty instance store.
    pub fn new() -> Self {
        Instances { entries: Vec::new() }
    }

    /// Store a new instance, return its index (1-based)
    pub fn store(&mut self, symbol: SemanticID, node: NodeId) -> usize {
        self.entries.push((symbol, node));
        self.entries.len()
    }

    /// Get an instance by 1-based index
    pub fn get(&self, idx: usize) -> Option<(SemanticID, NodeId)> {
        self.entries.get(idx - 1).copied()
    }

    /// Delete an instance by 1-based index
    pub fn delete(&mut self, idx: usize) -> bool {
        if idx >= 1 && idx <= self.entries.len() {
            self.entries.remove(idx - 1);
            true
        } else {
            false
        }
    }

    /// Returns the total number of stored instances.
    pub fn count(&self) -> usize {
        self.entries.len()
    }
}
