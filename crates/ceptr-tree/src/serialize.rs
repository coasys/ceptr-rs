//! Tree serialization and hashing.
//!
//! Provides deterministic hashing of tree content (structure + surfaces)
//! using FNV-1a, plus full binary serialization and deserialization.
//!
//! ## Binary Format
//!
//! Each node is serialized depth-first as:
//!
//! | Field | Size | Description |
//! |-------|------|-------------|
//! | Symbol.context | 4 bytes | LE u32 |
//! | Symbol.semtype | 2 bytes | LE u16 |
//! | Symbol.id | 2 bytes | LE u16 |
//! | child_count | 4 bytes | LE u32 |
//! | surface_tag | 1 byte | Discriminant for [`Surface`] variant |
//! | surface_data | variable | Payload bytes (see below) |
//! | children | recursive | Each child serialized in order |
//!
//! Surface tags: 0=None, 1=Integer(4B), 2=Integer64(8B), 3=Float(4B),
//! 4=Char(1B), 5=Boolean(1B), 6=String(len:4B + UTF-8), 7=Symbol(8B),
//! 8=Bytes(len:4B + data), 9=TreePath(count:4B + i32s).
//!
//! Maps from C: `_t_hash`, `_t_serialize`, `_t_unserialize` (tree.c).

use crate::tree::{NodeId, Tree};
use crate::node::Surface;

/// Compute a deterministic FNV-1a hash of a subtree.
///
/// The hash covers every node's symbol, surface data, and child structure
/// recursively. Cloned trees produce the same hash as the original.
///
/// Maps from `_t_hash` (tree.c).
pub fn tree_hash(tree: &Tree, root: NodeId) -> u64 {
    let mut hasher = SimpleHasher::new();
    hash_node(tree, root, &mut hasher);
    hasher.finish()
}

fn hash_node(tree: &Tree, id: NodeId, hasher: &mut SimpleHasher) {
    let sym = tree.symbol(id);
    hasher.write_u32(sym.context);
    hasher.write_u16(sym.semtype);
    hasher.write_u16(sym.id);
    hash_surface(tree.surface(id), hasher);

    // Hash children in order
    for i in 1..=tree.children(id) {
        hash_node(tree, tree.child(id, i), hasher);
    }
}

fn hash_surface(surface: &Surface, hasher: &mut SimpleHasher) {
    match surface {
        Surface::None => hasher.write_u8(0),
        Surface::Integer(v) => { hasher.write_u8(1); hasher.write_i32(*v); }
        Surface::Integer64(v) => { hasher.write_u8(2); hasher.write_i64(*v); }
        Surface::Float(v) => { hasher.write_u8(3); hasher.write_u32(v.to_bits()); }
        Surface::Char(v) => { hasher.write_u8(4); hasher.write_u8(*v); }
        Surface::Boolean(v) => { hasher.write_u8(5); hasher.write_u8(if *v { 1 } else { 0 }); }
        Surface::String(s) => { hasher.write_u8(6); hasher.write_bytes(s.as_bytes()); }
        Surface::Symbol(s) => {
            hasher.write_u8(7);
            hasher.write_u32(s.context);
            hasher.write_u16(s.semtype);
            hasher.write_u16(s.id);
        }
        Surface::Bytes(b) => { hasher.write_u8(8); hasher.write_bytes(b); }
        Surface::TreePath(p) => {
            hasher.write_u8(9);
            for &v in p {
                hasher.write_i32(v);
            }
        }
    }
}

/// Simple FNV-1a-like hasher (no external dependency needed)
struct SimpleHasher {
    state: u64,
}

impl SimpleHasher {
    fn new() -> Self {
        Self { state: 0xcbf29ce484222325 } // FNV offset basis
    }

    fn write_u8(&mut self, v: u8) {
        self.state ^= v as u64;
        self.state = self.state.wrapping_mul(0x100000001b3); // FNV prime
    }

    fn write_u16(&mut self, v: u16) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_i32(&mut self, v: i32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_i64(&mut self, v: i64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u8(b);
        }
    }

    fn finish(&self) -> u64 {
        self.state
    }
}

/// Serialize a subtree to a binary byte vector.
///
/// Recursively writes each node depth-first: symbol (8 bytes), child count
/// (4 bytes), surface tag + data, then each child. The output is
/// self-contained and can be deserialized back with [`deserialize`].
///
/// Maps from `_t_serialize` (tree.c:1544).
pub fn serialize(tree: &Tree, root: NodeId) -> Vec<u8> {
    let mut buf = Vec::new();
    serialize_node(tree, root, &mut buf);
    buf
}

fn serialize_node(tree: &Tree, id: NodeId, buf: &mut Vec<u8>) {
    let sym = tree.symbol(id);
    buf.extend_from_slice(&sym.context.to_le_bytes());
    buf.extend_from_slice(&sym.semtype.to_le_bytes());
    buf.extend_from_slice(&sym.id.to_le_bytes());

    let child_count = tree.children(id) as u32;
    buf.extend_from_slice(&child_count.to_le_bytes());

    serialize_surface(tree.surface(id), buf);

    for i in 1..=tree.children(id) {
        serialize_node(tree, tree.child(id, i), buf);
    }
}

fn serialize_surface(surface: &Surface, buf: &mut Vec<u8>) {
    match surface {
        Surface::None => buf.push(0),
        Surface::Integer(v) => {
            buf.push(1);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        Surface::Integer64(v) => {
            buf.push(2);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        Surface::Float(v) => {
            buf.push(3);
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        Surface::Char(v) => {
            buf.push(4);
            buf.push(*v);
        }
        Surface::Boolean(v) => {
            buf.push(5);
            buf.push(if *v { 1 } else { 0 });
        }
        Surface::String(s) => {
            buf.push(6);
            let bytes = s.as_bytes();
            buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            buf.extend_from_slice(bytes);
        }
        Surface::Symbol(s) => {
            buf.push(7);
            buf.extend_from_slice(&s.context.to_le_bytes());
            buf.extend_from_slice(&s.semtype.to_le_bytes());
            buf.extend_from_slice(&s.id.to_le_bytes());
        }
        Surface::Bytes(b) => {
            buf.push(8);
            buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
            buf.extend_from_slice(b);
        }
        Surface::TreePath(p) => {
            buf.push(9);
            buf.extend_from_slice(&(p.len() as u32).to_le_bytes());
            for &v in p {
                buf.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
}

/// Deserialize a subtree from bytes, adding it to the given tree.
///
/// Returns the [`NodeId`] of the deserialized root node. The node is
/// created without a parent (as a root); the caller can attach it to
/// an existing tree with [`Tree::add`].
///
/// # Panics
///
/// Panics if `data` is truncated or contains an unknown surface tag.
///
/// Maps from `_t_unserialize` (tree.c:1620).
pub fn deserialize(tree: &mut Tree, data: &[u8]) -> NodeId {
    let mut cursor = 0;
    deserialize_node(tree, data, &mut cursor, None)
}

fn deserialize_node(
    tree: &mut Tree,
    data: &[u8],
    cursor: &mut usize,
    parent: Option<NodeId>,
) -> NodeId {
    let context = read_u32(data, cursor);
    let semtype = read_u16(data, cursor);
    let id = read_u16(data, cursor);
    let sym = crate::semantic::SemanticID { context, semtype, id };

    let child_count = read_u32(data, cursor) as usize;
    let surface = deserialize_surface(data, cursor);

    let node = match parent {
        Some(p) => tree.new_node(p, sym, surface),
        None => {
            let root = tree.new_root(sym);
            *tree.surface_mut(root) = surface;
            root
        }
    };

    for _ in 0..child_count {
        deserialize_node(tree, data, cursor, Some(node));
    }

    node
}

fn deserialize_surface(data: &[u8], cursor: &mut usize) -> Surface {
    let tag = data[*cursor];
    *cursor += 1;
    match tag {
        0 => Surface::None,
        1 => Surface::Integer(read_i32(data, cursor)),
        2 => Surface::Integer64(read_i64(data, cursor)),
        3 => Surface::Float(f32::from_bits(read_u32(data, cursor))),
        4 => {
            let v = data[*cursor];
            *cursor += 1;
            Surface::Char(v)
        }
        5 => {
            let v = data[*cursor];
            *cursor += 1;
            Surface::Boolean(v != 0)
        }
        6 => {
            let len = read_u32(data, cursor) as usize;
            let s = std::str::from_utf8(&data[*cursor..*cursor + len])
                .expect("invalid UTF-8 in serialized string")
                .to_string();
            *cursor += len;
            Surface::String(s)
        }
        7 => {
            let context = read_u32(data, cursor);
            let semtype = read_u16(data, cursor);
            let id = read_u16(data, cursor);
            Surface::Symbol(crate::semantic::SemanticID { context, semtype, id })
        }
        8 => {
            let len = read_u32(data, cursor) as usize;
            let b = data[*cursor..*cursor + len].to_vec();
            *cursor += len;
            Surface::Bytes(b)
        }
        9 => {
            let count = read_u32(data, cursor) as usize;
            let mut path = Vec::with_capacity(count);
            for _ in 0..count {
                path.push(read_i32(data, cursor));
            }
            Surface::TreePath(path)
        }
        _ => panic!("unknown surface tag: {tag}"),
    }
}

fn read_u16(data: &[u8], cursor: &mut usize) -> u16 {
    let v = u16::from_le_bytes([data[*cursor], data[*cursor + 1]]);
    *cursor += 2;
    v
}

fn read_u32(data: &[u8], cursor: &mut usize) -> u32 {
    let v = u32::from_le_bytes([
        data[*cursor], data[*cursor + 1], data[*cursor + 2], data[*cursor + 3],
    ]);
    *cursor += 4;
    v
}

fn read_i32(data: &[u8], cursor: &mut usize) -> i32 {
    let v = i32::from_le_bytes([
        data[*cursor], data[*cursor + 1], data[*cursor + 2], data[*cursor + 3],
    ]);
    *cursor += 4;
    v
}

fn read_i64(data: &[u8], cursor: &mut usize) -> i64 {
    let v = i64::from_le_bytes([
        data[*cursor], data[*cursor + 1], data[*cursor + 2], data[*cursor + 3],
        data[*cursor + 4], data[*cursor + 5], data[*cursor + 6], data[*cursor + 7],
    ]);
    *cursor += 8;
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::{SemanticID, SEM_TYPE_SYMBOL};

    const SYM_A: crate::semantic::Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 10 };
    const SYM_B: crate::semantic::Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 11 };

    // Maps to testTreeHash (tree_spec.h:514)
    #[test]
    fn test_hash_deterministic() {
        let mut t = Tree::new();
        let r1 = t.new_root(SYM_A);
        t.new_int(r1, SYM_B, 42);

        let h1 = tree_hash(&t, r1);
        let h2 = tree_hash(&t, r1);
        assert_eq!(h1, h2, "hash should be deterministic");
    }

    #[test]
    fn test_hash_changes_with_content() {
        let mut t = Tree::new();

        // Tree 1: A -> B(42)
        let r1 = t.new_root(SYM_A);
        t.new_int(r1, SYM_B, 42);
        let h1 = tree_hash(&t, r1);

        // Tree 2: A -> B(99) - different value
        let r2 = t.new_root(SYM_A);
        t.new_int(r2, SYM_B, 99);
        let h2 = tree_hash(&t, r2);

        assert_ne!(h1, h2, "different values should produce different hashes");
    }

    #[test]
    fn test_hash_changes_with_symbol() {
        let mut t = Tree::new();

        let r1 = t.new_root(SYM_A);
        let h1 = tree_hash(&t, r1);

        let r2 = t.new_root(SYM_B);
        let h2 = tree_hash(&t, r2);

        assert_ne!(h1, h2, "different symbols should produce different hashes");
    }

    #[test]
    fn test_hash_clone_equal() {
        let mut t = Tree::new();
        let r1 = t.new_root(SYM_A);
        t.new_int(r1, SYM_B, 42);

        let r2 = t.clone_subtree(r1);
        assert_eq!(tree_hash(&t, r1), tree_hash(&t, r2),
            "cloned tree should have same hash");
    }

    // === Serialization tests (maps to testTreeSerialize in tree_spec.h) ===

    const SYM_C: crate::semantic::Symbol = SemanticID { context: 99, semtype: SEM_TYPE_SYMBOL, id: 12 };

    /// Round-trip: serialize then deserialize, verify hashes match.
    #[test]
    fn test_serialize_roundtrip_simple() {
        let mut t = Tree::new();
        let r = t.new_root(SYM_A);
        t.new_int(r, SYM_B, 42);

        let bytes = serialize(&t, r);
        assert!(!bytes.is_empty());

        let mut t2 = Tree::new();
        let r2 = deserialize(&mut t2, &bytes);

        assert_eq!(tree_hash(&t, r), tree_hash(&t2, r2),
            "deserialized tree should have same hash as original");
    }

    /// Round-trip with multiple surface types.
    #[test]
    fn test_serialize_roundtrip_all_surfaces() {
        let mut t = Tree::new();
        let root = t.new_root(SYM_A);
        t.new_int(root, SYM_B, -123);
        t.new_int64(root, SYM_B, 9876543210);
        t.new_float(root, SYM_B, 3.14);
        t.new_char(root, SYM_B, b'Z');
        t.new_bool(root, SYM_B, true);
        t.new_str(root, SYM_B, "hello world");
        t.new_symbol(root, SYM_B, SYM_C);
        t.new_node(root, SYM_B, Surface::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]));
        t.new_node(root, SYM_B, Surface::TreePath(vec![1, 2, 3]));

        let bytes = serialize(&t, root);
        let mut t2 = Tree::new();
        let r2 = deserialize(&mut t2, &bytes);

        // Verify structure
        assert_eq!(t2.children(r2), 9);

        // Verify each surface
        assert_eq!(t2.surface(t2.child(r2, 1)).as_int(), -123);
        assert_eq!(t2.surface(t2.child(r2, 2)).as_int64(), 9876543210);
        assert!((t2.surface(t2.child(r2, 3)).as_float() - 3.14).abs() < 0.001);
        assert_eq!(*t2.surface(t2.child(r2, 4)), Surface::Char(b'Z'));
        assert_eq!(t2.surface(t2.child(r2, 5)).as_bool(), true);
        assert_eq!(t2.surface(t2.child(r2, 6)).as_str(), "hello world");
        assert_eq!(t2.surface(t2.child(r2, 7)).as_symbol(), SYM_C);
        assert_eq!(*t2.surface(t2.child(r2, 8)), Surface::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]));
        assert_eq!(*t2.surface(t2.child(r2, 9)), Surface::TreePath(vec![1, 2, 3]));

        // Hash should match
        assert_eq!(tree_hash(&t, root), tree_hash(&t2, r2));
    }

    /// Round-trip with nested tree structure (depth > 2).
    #[test]
    fn test_serialize_roundtrip_deep() {
        let mut t = Tree::new();
        let root = t.new_root(SYM_A);
        let a = t.new_child(root, SYM_B);
        t.new_int(a, SYM_C, 10);
        t.new_int(a, SYM_C, 20);
        let b = t.new_child(root, SYM_B);
        let c = t.new_child(b, SYM_C);
        t.new_str(c, SYM_A, "deep");

        let bytes = serialize(&t, root);
        let mut t2 = Tree::new();
        let r2 = deserialize(&mut t2, &bytes);

        assert_eq!(tree_hash(&t, root), tree_hash(&t2, r2));

        // Verify deep structure
        assert_eq!(t2.children(r2), 2);
        let a2 = t2.child(r2, 1);
        assert_eq!(t2.children(a2), 2);
        assert_eq!(t2.surface(t2.child(a2, 1)).as_int(), 10);
        assert_eq!(t2.surface(t2.child(a2, 2)).as_int(), 20);
        let b2 = t2.child(r2, 2);
        let c2 = t2.child(b2, 1);
        assert_eq!(t2.surface(t2.child(c2, 1)).as_str(), "deep");
    }

    /// Leaf node (no children, no surface data).
    #[test]
    fn test_serialize_leaf_node() {
        let mut t = Tree::new();
        let r = t.new_root(SYM_A);

        let bytes = serialize(&t, r);
        let mut t2 = Tree::new();
        let r2 = deserialize(&mut t2, &bytes);

        assert_eq!(t2.symbol(r2), SYM_A);
        assert_eq!(*t2.surface(r2), Surface::None);
        assert_eq!(t2.children(r2), 0);
    }

    /// Empty string and empty bytes round-trip correctly.
    #[test]
    fn test_serialize_empty_string_and_bytes() {
        let mut t = Tree::new();
        let root = t.new_root(SYM_A);
        t.new_str(root, SYM_B, "");
        t.new_node(root, SYM_B, Surface::Bytes(vec![]));
        t.new_node(root, SYM_B, Surface::TreePath(vec![]));

        let bytes = serialize(&t, root);
        let mut t2 = Tree::new();
        let r2 = deserialize(&mut t2, &bytes);

        assert_eq!(t2.surface(t2.child(r2, 1)).as_str(), "");
        assert_eq!(*t2.surface(t2.child(r2, 2)), Surface::Bytes(vec![]));
        assert_eq!(*t2.surface(t2.child(r2, 3)), Surface::TreePath(vec![]));
    }

    /// Bytes consumed equals bytes produced (no trailing data).
    #[test]
    fn test_serialize_exact_length() {
        let mut t = Tree::new();
        let root = t.new_root(SYM_A);
        t.new_int(root, SYM_B, 42);
        t.new_str(root, SYM_C, "test");

        let bytes = serialize(&t, root);

        // Deserialize and verify we consumed all bytes
        let mut cursor = 0usize;
        deserialize_node(&mut Tree::new(), &bytes, &mut cursor, None);
        assert_eq!(cursor, bytes.len(), "should consume all serialized bytes");
    }
}
