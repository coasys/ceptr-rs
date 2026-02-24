//! Arena-based semantic tree implementation.
//!
//! This is the core data structure of ceptr. Every piece of data — signals,
//! receptors, semtrex patterns, process code — is represented as a tree of
//! nodes where each node carries a [`Symbol`] (what it means) and a
//! [`Surface`] (its data).
//!
//! Nodes are stored in a contiguous arena (`Vec<Option<Node>>`) and referenced
//! by [`NodeId`] handles, avoiding the circular-reference issues that C
//! solved with raw pointers. A free list recycles slots from deleted nodes.
//!
//! Maps from C: `tree.h`, `tree.c`.

use crate::node::{NodeFlags, Surface};
use crate::semantic::Symbol;

/// Opaque handle to a node in the tree arena.
///
/// `NodeId` is `Copy` and cheap to pass around — it is an index into the
/// tree's internal storage. It replaces C's `T *` pointers.
///
/// A `NodeId` is only valid within the [`Tree`] that created it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub(crate) usize);

impl NodeId {
    /// Create a sentinel/placeholder NodeId.
    ///
    /// This is only useful for pre-allocating structs that will be
    /// overwritten before use. The sentinel value should never be used
    /// to access a tree node.
    pub fn sentinel() -> Self {
        NodeId(usize::MAX)
    }
}

/// A single node in the arena.
struct Node {
    symbol: Symbol,
    surface: Surface,
    flags: NodeFlags,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    /// Cached 1-based index within parent's children vec. 0 for roots/detached.
    /// Eliminates O(n) scan in `node_index()` and `next_sibling()`.
    child_index: usize,
    /// For run-tree nodes: tracks which child is being evaluated (replaces rT.cur_child)
    #[allow(dead_code)]
    cur_child: Option<u32>,
}

/// Arena-based semantic tree.
///
/// All nodes are owned by the tree and referenced via [`NodeId`] handles.
/// Nodes can be created as roots (no parent) or children, reparented,
/// cloned, and freed. Freed slots are recycled via a free list.
///
/// Children use 1-based indexing to match the C convention — the first
/// child is at index 1, not 0.
///
/// Maps from C: `tree.c`.
///
/// # Examples
///
/// ```
/// use ceptr_tree::{Tree, Surface, SemanticID};
/// use ceptr_tree::semantic::SEM_TYPE_SYMBOL;
///
/// let sym_a = SemanticID::new(0, SEM_TYPE_SYMBOL, 1);
/// let sym_b = SemanticID::new(0, SEM_TYPE_SYMBOL, 2);
///
/// let mut tree = Tree::new();
/// let root = tree.new_root(sym_a);
/// let child = tree.new_int(root, sym_b, 42);
///
/// assert_eq!(tree.children(root), 1);
/// assert_eq!(tree.child(root, 1), child);
/// assert_eq!(tree.surface(child).as_int(), 42);
/// ```
pub struct Tree {
    nodes: Vec<Option<Node>>,
    free_list: Vec<usize>,
}

impl Tree {
    /// Create an empty tree with no nodes.
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            free_list: Vec::new(),
        }
    }

    /// Allocate a new node in the arena, returning its NodeId
    fn alloc_node(&mut self, node: Node) -> NodeId {
        if let Some(idx) = self.free_list.pop() {
            self.nodes[idx] = Some(node);
            NodeId(idx)
        } else {
            let idx = self.nodes.len();
            self.nodes.push(Some(node));
            NodeId(idx)
        }
    }

    fn node(&self, id: NodeId) -> &Node {
        self.nodes[id.0].as_ref().expect("node not found (freed or invalid)")
    }

    fn node_mut(&mut self, id: NodeId) -> &mut Node {
        self.nodes[id.0].as_mut().expect("node not found (freed or invalid)")
    }

    // === Node creation (maps from tree.c __t_new* functions) ===

    /// Re-index `child_index` for children of `parent` starting from
    /// position `start` (0-based). Called after insert/remove operations
    /// that shift siblings.
    fn reindex_children_from(&mut self, parent: NodeId, start: usize) {
        let children: Vec<NodeId> = self.node(parent).children[start..].to_vec();
        for (offset, &child_id) in children.iter().enumerate() {
            self.node_mut(child_id).child_index = start + offset + 1; // 1-based
        }
    }

    /// Create a new root node with the given symbol and surface.
    /// Maps from _t_new_root (tree.c:160)
    pub fn new_root(&mut self, symbol: Symbol) -> NodeId {
        self.alloc_node(Node {
            symbol,
            surface: Surface::None,
            flags: NodeFlags::empty(),
            parent: None,
            children: Vec::new(),
            child_index: 0,
            cur_child: None,
        })
    }

    /// Create a child node with surface data, attached to parent.
    /// Maps from __t_new (tree.c:59)
    pub fn new_node(&mut self, parent: NodeId, symbol: Symbol, surface: Surface) -> NodeId {
        let child = self.alloc_node(Node {
            symbol,
            surface,
            flags: NodeFlags::empty(),
            parent: Some(parent),
            children: Vec::new(),
            child_index: 0, // set below
            cur_child: None,
        });
        self.node_mut(parent).children.push(child);
        let idx = self.node(parent).children.len(); // 1-based
        self.node_mut(child).child_index = idx;
        child
    }

    /// Create a child node with i32 surface. Maps from __t_newi (tree.c:97)
    pub fn new_int(&mut self, parent: NodeId, symbol: Symbol, val: i32) -> NodeId {
        self.new_node(parent, symbol, Surface::Integer(val))
    }

    /// Create a child node with i64 surface.
    pub fn new_int64(&mut self, parent: NodeId, symbol: Symbol, val: i64) -> NodeId {
        self.new_node(parent, symbol, Surface::Integer64(val))
    }

    /// Create a child node with string surface. Maps from __t_new_str (tree.c:150)
    pub fn new_str(&mut self, parent: NodeId, symbol: Symbol, s: &str) -> NodeId {
        self.new_node(parent, symbol, Surface::String(s.to_string()))
    }

    /// Create a child node with SemanticID surface. Maps from __t_news (tree.c:121)
    pub fn new_symbol(&mut self, parent: NodeId, symbol: Symbol, sem_id: Symbol) -> NodeId {
        self.new_node(parent, symbol, Surface::Symbol(sem_id))
    }

    /// Create a child node with char surface. Maps from __t_newc (tree.c:135)
    pub fn new_char(&mut self, parent: NodeId, symbol: Symbol, c: u8) -> NodeId {
        self.new_node(parent, symbol, Surface::Char(c))
    }

    /// Create a child node with float surface.
    pub fn new_float(&mut self, parent: NodeId, symbol: Symbol, val: f32) -> NodeId {
        self.new_node(parent, symbol, Surface::Float(val))
    }

    /// Create a child node with boolean surface.
    pub fn new_bool(&mut self, parent: NodeId, symbol: Symbol, val: bool) -> NodeId {
        self.new_node(parent, symbol, Surface::Boolean(val))
    }

    /// Create a child node with no surface (structural only). Maps from __t_newr (tree.c:176)
    pub fn new_child(&mut self, parent: NodeId, symbol: Symbol) -> NodeId {
        self.new_node(parent, symbol, Surface::None)
    }

    // === Tree navigation ===

    /// Number of children. Maps from _t_children (tree.c:1205)
    pub fn children(&self, id: NodeId) -> usize {
        self.node(id).children.len()
    }

    /// Get child by 1-based index (matching C convention).
    ///
    /// # Panics
    ///
    /// Panics if `idx` is 0 or greater than the child count.
    ///
    /// Maps from `_t_child` (tree.c:1251).
    pub fn child(&self, id: NodeId, idx: usize) -> NodeId {
        let node = self.node(id);
        assert!(idx >= 1 && idx <= node.children.len(),
            "child index {} out of range (1..={})", idx, node.children.len());
        node.children[idx - 1]
    }

    /// Iterator over children NodeIds
    pub fn children_iter(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let node = self.node(id);
        node.children.iter().copied()
    }

    /// Get parent. Maps from _t_parent (tree.c:1262)
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }

    /// Get root node by walking up parents. Maps from _t_root (tree.c:1272)
    pub fn root(&self, id: NodeId) -> NodeId {
        let mut current = id;
        while let Some(p) = self.parent(current) {
            current = p;
        }
        current
    }

    /// Get surface. Maps from _t_surface (tree.c:1215)
    pub fn surface(&self, id: NodeId) -> &Surface {
        &self.node(id).surface
    }

    /// Get surface mutably
    pub fn surface_mut(&mut self, id: NodeId) -> &mut Surface {
        &mut self.node_mut(id).surface
    }

    /// Get symbol. Maps from _t_symbol (tree.c:1228)
    pub fn symbol(&self, id: NodeId) -> Symbol {
        self.node(id).symbol
    }

    /// Get 1-based index of node within its parent's children. O(1).
    ///
    /// Returns 0 for root nodes (no parent).
    /// Maps from _t_node_index (tree.c:1284).
    pub fn node_index(&self, id: NodeId) -> usize {
        self.node(id).child_index
    }

    /// Get next sibling. O(1).
    ///
    /// Returns `None` if the node is the last child or has no parent.
    /// Maps from _t_next_sibling (tree.c:1306).
    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.parent(id)?;
        let idx = self.node(id).child_index; // 1-based
        let parent_node = self.node(parent);
        if idx < parent_node.children.len() {
            Some(parent_node.children[idx]) // idx is 1-based, so [idx] is the next child
        } else {
            None
        }
    }

    // === Tree modification ===

    /// Add an existing detached node as a child. Maps from _t_add (tree.c:261)
    pub fn add(&mut self, parent: NodeId, child: NodeId) {
        self.node_mut(child).parent = Some(parent);
        self.node_mut(parent).children.push(child);
        let idx = self.node(parent).children.len(); // 1-based
        self.node_mut(child).child_index = idx;
    }

    /// Detach child at 1-based index, returns the detached node.
    /// Maps from _t_detach_by_idx (tree.c:278)
    pub fn detach(&mut self, parent: NodeId, idx: usize) -> NodeId {
        let child = {
            let parent_node = self.node_mut(parent);
            assert!(idx >= 1 && idx <= parent_node.children.len());
            parent_node.children.remove(idx - 1)
        };
        self.node_mut(child).parent = None;
        self.node_mut(child).child_index = 0;
        self.reindex_children_from(parent, idx - 1);
        child
    }

    /// Replace child at 1-based index with a new node. Returns old child (detached).
    /// Maps from _t_replace (tree.c:372)
    pub fn replace(&mut self, parent: NodeId, idx: usize, new_child: NodeId) -> NodeId {
        let old_child = {
            let parent_node = self.node_mut(parent);
            assert!(idx >= 1 && idx <= parent_node.children.len());
            let old = parent_node.children[idx - 1];
            parent_node.children[idx - 1] = new_child;
            old
        };
        self.node_mut(old_child).parent = None;
        self.node_mut(old_child).child_index = 0;
        self.node_mut(new_child).parent = Some(parent);
        self.node_mut(new_child).child_index = idx; // 1-based
        old_child
    }

    /// Swap child at 1-based index with new_child. Returns old child (detached).
    /// Maps from _t_swap (tree.c:418)
    pub fn swap(&mut self, parent: NodeId, idx: usize, new_child: NodeId) -> NodeId {
        self.replace(parent, idx, new_child)
    }

    /// Insert node at a specific path position, shifting later siblings.
    /// Maps from _t_insert_at (tree.c:438)
    pub fn insert_at(&mut self, parent: NodeId, idx: usize, child: NodeId) {
        self.node_mut(child).parent = Some(parent);
        {
            let parent_node = self.node_mut(parent);
            assert!(idx >= 1 && idx <= parent_node.children.len() + 1);
            parent_node.children.insert(idx - 1, child);
        }
        self.node_mut(child).child_index = idx; // 1-based
        self.reindex_children_from(parent, idx); // re-index shifted siblings (0-based start = idx)
    }

    /// Move a detached (parentless) node to be a child of another node.
    ///
    /// The child is appended to `new_parent`'s child list. The node must
    /// not already have a parent — use [`detach`](Self::detach) first if
    /// it does.
    ///
    /// # Panics
    ///
    /// Debug-asserts that `child` has no parent.
    pub fn reparent(&mut self, child: NodeId, new_parent: NodeId) {
        debug_assert!(self.node(child).parent.is_none(), "reparent: node already has a parent");
        self.node_mut(child).parent = Some(new_parent);
        self.node_mut(new_parent).children.push(child);
        let idx = self.node(new_parent).children.len(); // 1-based
        self.node_mut(child).child_index = idx;
    }

    /// Change a node's symbol and surface in place.
    /// Maps from __t_morph (tree.c:325)
    pub fn morph(&mut self, id: NodeId, symbol: Symbol, surface: Surface) {
        let node = self.node_mut(id);
        node.symbol = symbol;
        node.surface = surface;
    }

    /// Deep clone a subtree rooted at `id`. Returns the new root.
    /// Maps from _t_clone (tree.c:589)
    pub fn clone_subtree(&mut self, id: NodeId) -> NodeId {
        let symbol = self.symbol(id);
        let surface = self.surface(id).clone();
        let flags = self.node(id).flags;

        let new_root = self.alloc_node(Node {
            symbol,
            surface,
            flags,
            parent: None,
            children: Vec::new(),
            child_index: 0,
            cur_child: None,
        });

        // Clone children recursively
        let child_ids: Vec<NodeId> = self.node(id).children.clone();
        for child_id in child_ids {
            let new_child = self.clone_subtree(child_id);
            self.add(new_root, new_child);
        }

        new_root
    }

    /// Deep clone a subtree with run-node flags set on all nodes.
    ///
    /// Like [`clone_subtree`](Self::clone_subtree), but marks every node with
    /// `NodeFlags::RUN_NODE` and initializes `cur_child = Some(0)`
    /// (`RUN_TREE_NOT_EVALUATED`). This creates an execution-aware copy
    /// suitable for process reduction.
    ///
    /// Maps from `_t_rclone` (tree.c:554).
    pub fn rclone_subtree(&mut self, id: NodeId) -> NodeId {
        let symbol = self.symbol(id);
        let surface = self.surface(id).clone();

        let new_root = self.alloc_node(Node {
            symbol,
            surface,
            flags: NodeFlags::RUN_NODE,
            parent: None,
            children: Vec::new(),
            child_index: 0,
            cur_child: Some(0), // RUN_TREE_NOT_EVALUATED
        });

        let child_ids: Vec<NodeId> = self.node(id).children.clone();
        for child_id in child_ids {
            let new_child = self.rclone_subtree(child_id);
            self.add(new_root, new_child);
        }

        new_root
    }

    /// Check whether a node has the `RUN_NODE` flag set.
    pub fn is_run_node(&self, id: NodeId) -> bool {
        self.node(id).flags.contains(NodeFlags::RUN_NODE)
    }

    /// Free a node and all its children. Maps from _t_free (tree.c:526)
    pub fn free(&mut self, id: NodeId) {
        // Free children first (depth-first)
        let children: Vec<NodeId> = self.node(id).children.clone();
        for child in children {
            self.free(child);
        }
        // Remove from parent if any
        let parent_and_idx = self.node(id).parent.map(|p| {
            let idx = self.node(id).child_index; // 1-based
            (p, idx)
        });
        if let Some((parent, idx)) = parent_and_idx {
            let parent_node = self.node_mut(parent);
            parent_node.children.retain(|&c| c != id);
            if idx > 0 {
                self.reindex_children_from(parent, idx - 1);
            }
        }
        // Mark as free
        self.nodes[id.0] = None;
        self.free_list.push(id.0);
    }

    /// Find first child with matching symbol. Maps from __t_find (tree.c:1328)
    pub fn find_by_symbol(&self, id: NodeId, symbol: Symbol) -> Option<NodeId> {
        for &child in &self.node(id).children {
            if self.symbol(child) == symbol {
                return Some(child);
            }
        }
        None
    }
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::{SemanticID, SEM_TYPE_SYMBOL};

    // Test symbols (maps from spec_utils.h sYt macros)
    const TEST_STR_SYMBOL: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 1 };
    const TEST_INT_SYMBOL: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 2 };
    const TEST_INT64_SYMBOL: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 3 };
    const SYM_A: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 10 };
    const SYM_B: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 11 };
    const SYM_C: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 12 };
    const SYM_D: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 13 };
    const SYM_E: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 14 };
    const SYM_F: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 15 };
    const SYM_ROOT: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 16 };
    const PARAMS: Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 20 };

    // Maps to testCreateTreeNodes (tree_spec.h:11)
    #[test]
    fn test_create_nodes() {
        let mut t = Tree::new();

        // Create root with string surface
        let root = t.new_root(TEST_STR_SYMBOL);
        *t.surface_mut(root) = Surface::String("hello".to_string());

        assert_eq!(t.children(root), 0);
        assert_eq!(t.surface(root).as_str(), "hello");
        assert_eq!(t.parent(root), None);
        assert_eq!(t.root(root), root);

        // Add integer child
        let c1 = t.new_int(root, TEST_INT_SYMBOL, 101);
        assert_eq!(t.children(root), 1);
        assert_eq!(t.parent(c1), Some(root));
        assert_eq!(t.surface(c1).as_int(), 101);
        assert_eq!(t.child(root, 1), c1);
        assert_eq!(t.root(c1), root);

        // Add second child
        let c2 = t.new_int(root, TEST_INT_SYMBOL, 102);
        assert_eq!(t.children(root), 2);
        assert_eq!(t.child(root, 2), c2);

        // Next sibling
        assert_eq!(t.next_sibling(c1), Some(c2));
        assert_eq!(t.next_sibling(c2), None);

        // Detach
        let detached = t.detach(root, 1);
        assert_eq!(detached, c1);
        assert_eq!(t.children(root), 1);
        assert_eq!(t.parent(c1), None);
    }

    // Maps to testTreeRealloc (tree_spec.h:145)
    #[test]
    fn test_realloc_children() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);

        // Add 12 children (C uses blocks of 5, Rust Vec handles this)
        for i in 0..12 {
            t.new_int(root, TEST_INT_SYMBOL, i * 100);
        }
        assert_eq!(t.children(root), 12);

        // Verify last child
        let last = t.child(root, 12);
        assert_eq!(t.surface(last).as_int(), 1100);
    }

    // Maps to testTreeNodeIndex (tree_spec.h:353)
    #[test]
    fn test_node_index() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let c1 = t.new_int(root, TEST_INT_SYMBOL, 1);
        let c2 = t.new_int(root, TEST_INT_SYMBOL, 2);

        assert_eq!(t.node_index(root), 0); // root
        assert_eq!(t.node_index(c1), 1);
        assert_eq!(t.node_index(c2), 2);
    }

    // Maps to testTreeClone (tree_spec.h:365)
    #[test]
    fn test_clone() {
        let mut t = Tree::new();
        let root = t.new_root(SYM_A);
        t.new_int(root, SYM_B, 42);
        let c2 = t.new_str(root, SYM_C, "test");
        t.new_int(c2, SYM_D, 99);

        let cloned = t.clone_subtree(root);

        // Same structure
        assert_ne!(root, cloned);
        assert_eq!(t.symbol(cloned), SYM_A);
        assert_eq!(t.children(cloned), 2);

        let cc1 = t.child(cloned, 1);
        assert_ne!(cc1, t.child(root, 1));
        assert_eq!(t.surface(cc1).as_int(), 42);

        let cc2 = t.child(cloned, 2);
        assert_eq!(t.surface(cc2).as_str(), "test");
        assert_eq!(t.children(cc2), 1);
        assert_eq!(t.surface(t.child(cc2, 1)).as_int(), 99);
    }

    /// M13: rclone_subtree sets RUN_NODE flag and cur_child on all nodes.
    ///
    /// Maps from `_t_rclone` (tree.c:554).
    #[test]
    fn test_rclone_sets_run_node_flags() {
        let mut t = Tree::new();
        let root = t.new_root(SYM_A);
        t.new_int(root, SYM_B, 42);
        let c2 = t.new_str(root, SYM_C, "test");
        t.new_int(c2, SYM_D, 99);

        // Original should NOT be run nodes
        assert!(!t.is_run_node(root));

        let cloned = t.rclone_subtree(root);

        // Same structure
        assert_ne!(root, cloned);
        assert_eq!(t.symbol(cloned), SYM_A);
        assert_eq!(t.children(cloned), 2);
        assert_eq!(t.surface(t.child(cloned, 1)).as_int(), 42);
        assert_eq!(t.surface(t.child(cloned, 2)).as_str(), "test");

        // All cloned nodes should have RUN_NODE flag
        assert!(t.is_run_node(cloned));
        assert!(t.is_run_node(t.child(cloned, 1)));
        assert!(t.is_run_node(t.child(cloned, 2)));
        let grandchild = t.child(t.child(cloned, 2), 1);
        assert!(t.is_run_node(grandchild));
    }

    // Maps to testTreeReplace (tree_spec.h:388)
    #[test]
    fn test_replace() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let _c1 = t.new_int(root, TEST_INT_SYMBOL, 1);
        let _c2 = t.new_int(root, TEST_INT_SYMBOL, 2);

        // Create replacement
        let new_node = t.new_root(TEST_STR_SYMBOL);
        *t.surface_mut(new_node) = Surface::String("replaced".to_string());

        let old = t.replace(root, 1, new_node);
        assert_eq!(t.parent(old), None); // detached
        assert_eq!(t.parent(new_node), Some(root));
        assert_eq!(t.child(root, 1), new_node);
        assert_eq!(t.surface(t.child(root, 1)).as_str(), "replaced");
    }

    // Maps to testTreeSwap (tree_spec.h:425)
    #[test]
    fn test_swap() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let c1 = t.new_int(root, SYM_A, 1);
        let _c2 = t.new_int(root, SYM_B, 2);

        let new_node = t.new_root(SYM_C);
        let old = t.swap(root, 1, new_node);

        assert_eq!(old, c1);
        assert_eq!(t.parent(old), None);
        assert_eq!(t.child(root, 1), new_node);
        assert_eq!(t.symbol(t.child(root, 1)), SYM_C);
    }

    // Maps to testTreeInsertAt (tree_spec.h:446)
    #[test]
    fn test_insert_at() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let c1 = t.new_int(root, SYM_A, 1);
        let c2 = t.new_int(root, SYM_B, 2);

        // Insert between c1 and c2
        let new_node = t.new_root(SYM_C);
        t.insert_at(root, 2, new_node);

        assert_eq!(t.children(root), 3);
        assert_eq!(t.child(root, 1), c1);
        assert_eq!(t.child(root, 2), new_node);
        assert_eq!(t.child(root, 3), c2);
    }

    // Maps to testTreeMorph (tree_spec.h:470)
    #[test]
    fn test_morph() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let c1 = t.new_int(root, TEST_INT_SYMBOL, 42);

        t.morph(c1, TEST_STR_SYMBOL, Surface::String("morphed".to_string()));
        assert_eq!(t.symbol(c1), TEST_STR_SYMBOL);
        assert_eq!(t.surface(c1).as_str(), "morphed");
    }

    // Maps to testTreeDetach (tree_spec.h:495)
    #[test]
    fn test_detach() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let c1 = t.new_int(root, SYM_A, 1);
        let _c2 = t.new_int(root, SYM_B, 2);

        let detached = t.detach(root, 1);
        assert_eq!(detached, c1);
        assert_eq!(t.parent(detached), None);
        assert_eq!(t.children(root), 1);
        // Remaining child should now be at index 1
        assert_eq!(t.symbol(t.child(root, 1)), SYM_B);
    }

    // Maps to testTreeInt64 (tree_spec.h:743)
    #[test]
    fn test_int64() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let c = t.new_int64(root, TEST_INT64_SYMBOL, 123456789012345);
        assert_eq!(t.surface(c).as_int64(), 123456789012345);
    }

    // Maps to testTreeFindBySymbol (tree_spec.h:749)
    #[test]
    fn test_find_by_symbol() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let _c1 = t.new_int(root, SYM_A, 1);
        let c2 = t.new_int(root, SYM_B, 2);
        let _c3 = t.new_int(root, SYM_C, 3);

        assert_eq!(t.find_by_symbol(root, SYM_B), Some(c2));
        assert_eq!(t.find_by_symbol(root, SYM_F), None);
    }

    #[test]
    fn test_node_id_is_copy() {
        let id = NodeId(42);
        let id2 = id; // Copy
        assert_eq!(id, id2); // Both still valid
    }

    #[test]
    fn test_tree_free() {
        let mut t = Tree::new();
        let root = t.new_root(PARAMS);
        let c1 = t.new_int(root, SYM_A, 1);
        t.new_int(c1, SYM_B, 2); // grandchild

        assert_eq!(t.children(root), 1);
        t.free(c1);
        assert_eq!(t.children(root), 0);
    }

    // Helper: build the test tree used in path tests
    // Structure: root -> [A -> [D, E], B -> [F], C]
    fn make_test_tree(t: &mut Tree) -> NodeId {
        let root = t.new_root(SYM_ROOT);
        let a = t.new_child(root, SYM_A);
        t.new_child(a, SYM_D);
        t.new_child(a, SYM_E);
        let b = t.new_child(root, SYM_B);
        t.new_child(b, SYM_F);
        t.new_child(root, SYM_C);
        root
    }

    // Maps to testTreePathGet (tree_spec.h:160)
    #[test]
    fn test_path_get() {
        use crate::path;

        let mut t = Tree::new();
        let root = make_test_tree(&mut t);

        // Path [1] -> A
        assert_eq!(t.symbol(path::get_by_path(&t, root, &[1]).unwrap()), SYM_A);
        // Path [1,1] -> D
        assert_eq!(t.symbol(path::get_by_path(&t, root, &[1, 1]).unwrap()), SYM_D);
        // Path [1,2] -> E
        assert_eq!(t.symbol(path::get_by_path(&t, root, &[1, 2]).unwrap()), SYM_E);
        // Path [2] -> B
        assert_eq!(t.symbol(path::get_by_path(&t, root, &[2]).unwrap()), SYM_B);
        // Path [2,1] -> F
        assert_eq!(t.symbol(path::get_by_path(&t, root, &[2, 1]).unwrap()), SYM_F);
        // Path [3] -> C
        assert_eq!(t.symbol(path::get_by_path(&t, root, &[3]).unwrap()), SYM_C);
        // Path [] -> root
        assert_eq!(path::get_by_path(&t, root, &[]).unwrap(), root);
    }

    // Maps to testTreePathGetPath (tree_spec.h:220)
    #[test]
    fn test_path_get_path() {
        use crate::path;

        let mut t = Tree::new();
        let root = make_test_tree(&mut t);

        // Root path is empty
        assert_eq!(path::get_path(&t, root), vec![]);

        // First child
        let a = t.child(root, 1);
        assert_eq!(path::get_path(&t, a), vec![1]);

        // Deep child (D = [1,1])
        let d = t.child(a, 1);
        assert_eq!(path::get_path(&t, d), vec![1, 1]);

        // F = [2,1]
        let b = t.child(root, 2);
        let f = t.child(b, 1);
        assert_eq!(path::get_path(&t, f), vec![2, 1]);
    }

    // Maps to testTreePathEqual (tree_spec.h:246)
    #[test]
    fn test_path_equal() {
        use crate::path;

        assert!(path::path_equal(&[1, 2, 3], &[1, 2, 3]));
        assert!(!path::path_equal(&[1, 2], &[1, 2, 3]));
        assert!(!path::path_equal(&[1, 2, 3], &[1, 2]));
        assert!(!path::path_equal(&[1, 2, 3], &[1, 2, 4]));
        assert!(path::path_equal(&[], &[]));
    }

    // Maps to testTreePathDepth (tree_spec.h:267)
    #[test]
    fn test_path_depth() {
        use crate::path;

        assert_eq!(path::path_depth(&[]), 0);
        assert_eq!(path::path_depth(&[1]), 1);
        assert_eq!(path::path_depth(&[1, 2]), 2);
        assert_eq!(path::path_depth(&[3, 0, 2, 1, 1]), 5);
    }

    // Maps to testTreePathCopy (tree_spec.h:283)
    #[test]
    fn test_path_copy() {
        use crate::path;

        let p = vec![1, 2, 3];
        let p2 = path::path_copy(&p);
        assert!(path::path_equal(&p, &p2));
    }

    // Maps to testTreePathSprint (tree_spec.h:293)
    #[test]
    fn test_path_sprint() {
        use crate::path;

        assert_eq!(path::sprint_path(&[3, 0, 2, 1, 1]), "/3/0/2/1/1");
        assert_eq!(path::sprint_path(&[]), "/");
        assert_eq!(path::sprint_path(&[1]), "/1");
    }

    // Maps to testTreePathWalk (tree_spec.h:302)
    // Walks tree in depth-first left-to-right order
    #[test]
    fn test_path_walk() {
        use crate::path;

        let mut t = Tree::new();
        let root = make_test_tree(&mut t);

        let mut walked = Vec::new();
        let mut cursor: Option<Vec<i32>> = None;
        loop {
            match path::path_walk(&t, root, &mut cursor) {
                Some(node) => walked.push(t.symbol(node)),
                None => break,
            }
        }

        // Expected order: A, D, E, B, F, C (depth-first, children before siblings)
        assert_eq!(walked, vec![SYM_A, SYM_D, SYM_E, SYM_B, SYM_F, SYM_C]);
    }

    // Maps to testTreePathGetSurface (tree_spec.h:194)
    #[test]
    fn test_path_get_surface() {
        use crate::path;

        let mut t = Tree::new();
        let root = t.new_root(SYM_ROOT);
        t.new_str(root, SYM_A, "first");
        let b = t.new_child(root, SYM_B);
        t.new_str(b, SYM_C, "deep");

        let node = path::get_by_path(&t, root, &[1]).unwrap();
        assert_eq!(t.surface(node).as_str(), "first");

        let node = path::get_by_path(&t, root, &[2, 1]).unwrap();
        assert_eq!(t.surface(node).as_str(), "deep");
    }
}
