//! Scape: indexed key-value store mapping tree hashes to instance addresses.
//!
//! A scape provides fast lookup from a [`TreeHash`] (computed from a tree node)
//! to an [`Xaddr`] (instance address in the receptor's store). This enables
//! content-addressable retrieval of instances.
//!
//! Maps from C: `scape.c` (`_s_new`, `_s_add`, `_s_get`, `_s_free`).

use std::collections::HashMap;

use ceptr_tree::SemanticID;

use crate::receptor::Xaddr;

/// Hash of a tree node, used as a scape key.
///
/// Maps from C: `TreeHash` (uint32_t from `hashfn.c`).
/// In Rust we use u64 from [`ceptr_tree::serialize::tree_hash`].
pub type TreeHash = u64;

/// An indexed key-value store mapping tree hashes to instance addresses.
///
/// Each scape is typed: `key_source` describes what kind of trees produce
/// the keys, and `data_source` describes what kind of instances are stored.
///
/// Maps from C: `Scape` struct (ceptr_types.h).
///
/// # Examples
///
/// ```
/// use ceptr_tree::SemanticID;
/// use ceptr_tree::semantic::SEM_TYPE_SYMBOL;
/// use ceptr_core::receptor::Xaddr;
/// use ceptr_core::scape::Scape;
///
/// let key_sym = SemanticID::new(0, SEM_TYPE_SYMBOL, 1);
/// let data_sym = SemanticID::new(0, SEM_TYPE_SYMBOL, 2);
/// let mut s = Scape::new(key_sym, data_sym);
///
/// let x = Xaddr { symbol: data_sym, addr: 1 };
/// s.add(0xDEAD, x);
/// assert_eq!(s.get(0xDEAD), Some(x));
/// ```
pub struct Scape {
    /// Symbol type of the keys (what trees are hashed).
    pub key_source: SemanticID,
    /// Symbol type of the data (what instances are stored).
    pub data_source: SemanticID,
    /// Hash → Xaddr mapping.
    data: HashMap<TreeHash, Xaddr>,
}

impl Scape {
    /// Create a new empty scape.
    ///
    /// Maps from C: `_s_new` (scape.c:23).
    pub fn new(key_source: SemanticID, data_source: SemanticID) -> Self {
        Scape {
            key_source,
            data_source,
            data: HashMap::new(),
        }
    }

    /// Add a key-hash to Xaddr mapping.
    ///
    /// Returns `true` if the entry was added, `false` if the key already
    /// exists (C raises an error on duplicates via HASH_FIND_INT check).
    ///
    /// Maps from C: `_s_add` (scape.c:57).
    pub fn add(&mut self, hash: TreeHash, xaddr: Xaddr) -> bool {
        use std::collections::hash_map::Entry;
        match self.data.entry(hash) {
            Entry::Occupied(_) => false,
            Entry::Vacant(e) => { e.insert(xaddr); true }
        }
    }

    /// Retrieve an Xaddr by key hash.
    ///
    /// Returns `None` if the key is not found.
    ///
    /// Maps from C: `_s_get` (scape.c:83).
    pub fn get(&self, hash: TreeHash) -> Option<Xaddr> {
        self.data.get(&hash).copied()
    }

    /// Remove a key-hash mapping, returning the old value if present.
    pub fn remove(&mut self, hash: TreeHash) -> Option<Xaddr> {
        self.data.remove(&hash)
    }

    /// Number of entries in the scape.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Returns `true` if the scape is empty.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ceptr_tree::semantic::SEM_TYPE_SYMBOL;

    fn test_syms() -> (SemanticID, SemanticID) {
        let key = SemanticID::new(99, SEM_TYPE_SYMBOL, 1);
        let data = SemanticID::new(99, SEM_TYPE_SYMBOL, 2);
        (key, data)
    }

    // Maps to testScapeNew (scape_spec.h)
    #[test]
    fn test_scape_create() {
        let (key, data) = test_syms();
        let s = Scape::new(key, data);
        assert_eq!(s.len(), 0);
        assert!(s.is_empty());
        assert_eq!(s.key_source, key);
        assert_eq!(s.data_source, data);
    }

    // Maps to testScapeAddElement (scape_spec.h)
    #[test]
    fn test_scape_add_get() {
        let (key, data) = test_syms();
        let mut s = Scape::new(key, data);

        let x1 = Xaddr { symbol: data, addr: 1 };
        let x2 = Xaddr { symbol: data, addr: 2 };

        s.add(0xAAAA, x1);
        s.add(0xBBBB, x2);
        assert_eq!(s.len(), 2);

        assert_eq!(s.get(0xAAAA), Some(x1));
        assert_eq!(s.get(0xBBBB), Some(x2));
        assert_eq!(s.get(0xCCCC), None);
    }

    #[test]
    fn test_scape_remove() {
        let (key, data) = test_syms();
        let mut s = Scape::new(key, data);

        let x = Xaddr { symbol: data, addr: 1 };
        s.add(0x1234, x);
        assert_eq!(s.len(), 1);

        let removed = s.remove(0x1234);
        assert_eq!(removed, Some(x));
        assert_eq!(s.len(), 0);
        assert_eq!(s.get(0x1234), None);

        // Removing non-existent key
        assert_eq!(s.remove(0x9999), None);
    }

    #[test]
    fn test_scape_duplicate_rejected() {
        let (key, data) = test_syms();
        let mut s = Scape::new(key, data);

        let x1 = Xaddr { symbol: data, addr: 1 };
        let x2 = Xaddr { symbol: data, addr: 2 };

        assert!(s.add(0x1234, x1));
        assert_eq!(s.get(0x1234), Some(x1));

        // Duplicate key should be rejected, preserving original
        assert!(!s.add(0x1234, x2));
        assert_eq!(s.get(0x1234), Some(x1));
        assert_eq!(s.len(), 1);
    }
}
