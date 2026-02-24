//! Node data types: surface values and flags.
//!
//! In C, every tree node stores an opaque `void *surface` plus a byte count.
//! This module replaces that with a type-safe [`Surface`] enum and
//! [`NodeFlags`] bitflags.

use crate::semantic::SemanticID;
use bitflags::bitflags;

/// Typed surface data carried by each tree node.
///
/// Replaces C's `void *surface` + `size_t size` with a safe Rust enum.
/// Each variant corresponds to one of the `__t_new*` constructor functions
/// in tree.c.
///
/// # Examples
///
/// ```
/// use ceptr_tree::Surface;
///
/// let s = Surface::Integer(42);
/// assert_eq!(s.as_int(), 42);
///
/// let s = Surface::String("hello".into());
/// assert_eq!(s.as_str(), "hello");
/// ```
#[derive(Debug, Clone, PartialEq)]
pub enum Surface {
    /// No surface data (e.g., structural-only nodes)
    None,
    /// 32-bit integer (maps from __t_newi, tree.c:97)
    Integer(i32),
    /// 64-bit integer (maps from tree_spec.h testTreeInt64)
    Integer64(i64),
    /// 32-bit float (maps from tree.c float handling)
    Float(f32),
    /// Single byte/char (maps from ASCII_CHAR usage)
    Char(u8),
    /// Boolean value (maps from BOOLEAN symbol)
    Boolean(bool),
    /// String data (maps from __t_new_str, tree.c:150)
    String(String),
    /// Semantic ID stored as surface (maps from __t_news, tree.c:121)
    Symbol(SemanticID),
    /// Raw bytes (maps from generic __t_new with arbitrary surface)
    Bytes(Vec<u8>),
    /// Tree path (maps from TREE_PATH usage)
    TreePath(Vec<i32>),
}

impl Surface {
    /// Get surface as `i32`.
    ///
    /// # Panics
    ///
    /// Panics if the surface is not [`Surface::Integer`].
    pub fn as_int(&self) -> i32 {
        match self {
            Surface::Integer(v) => *v,
            _ => panic!("Surface is not Integer: {:?}", self),
        }
    }

    /// Get surface as `i64`. Panics if not [`Surface::Integer64`].
    pub fn as_int64(&self) -> i64 {
        match self {
            Surface::Integer64(v) => *v,
            _ => panic!("Surface is not Integer64: {:?}", self),
        }
    }

    /// Get surface as `f32`. Panics if not [`Surface::Float`].
    pub fn as_float(&self) -> f32 {
        match self {
            Surface::Float(v) => *v,
            _ => panic!("Surface is not Float: {:?}", self),
        }
    }

    /// Get surface as `&str`. Panics if not [`Surface::String`].
    pub fn as_str(&self) -> &str {
        match self {
            Surface::String(s) => s.as_str(),
            _ => panic!("Surface is not String: {:?}", self),
        }
    }

    /// Get surface as `bool`. Panics if not [`Surface::Boolean`].
    pub fn as_bool(&self) -> bool {
        match self {
            Surface::Boolean(v) => *v,
            _ => panic!("Surface is not Boolean: {:?}", self),
        }
    }

    /// Get surface as [`SemanticID`]. Panics if not [`Surface::Symbol`].
    pub fn as_symbol(&self) -> SemanticID {
        match self {
            Surface::Symbol(s) => *s,
            _ => panic!("Surface is not Symbol: {:?}", self),
        }
    }
}

bitflags! {
    /// Node flags (maps from tree.h line 31 TFLAG_*)
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct NodeFlags: u32 {
        const RUN_NODE = 0x0040;
        const DELETED  = 0x0020;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::SemanticID;

    #[test]
    fn test_surface_enum_variants() {
        // Verify all variants construct and match correctly
        assert_eq!(Surface::None, Surface::None);
        assert_eq!(Surface::Integer(42).as_int(), 42);
        assert_eq!(Surface::Integer64(123456789012345).as_int64(), 123456789012345);
        assert!((Surface::Float(3.14).as_float() - 3.14).abs() < 0.001);
        assert_eq!(Surface::Boolean(true).as_bool(), true);
        assert_eq!(Surface::String("hello".to_string()).as_str(), "hello");

        let sym = SemanticID::new(0, 2, 5);
        assert_eq!(Surface::Symbol(sym).as_symbol(), sym);

        assert_eq!(Surface::Char(b'A'), Surface::Char(b'A'));
        assert_eq!(Surface::Bytes(vec![1, 2, 3]), Surface::Bytes(vec![1, 2, 3]));
        assert_eq!(Surface::TreePath(vec![1, 2, -1]), Surface::TreePath(vec![1, 2, -1]));
    }

    #[test]
    fn test_surface_inequality() {
        assert_ne!(Surface::Integer(1), Surface::Integer(2));
        assert_ne!(Surface::Integer(1), Surface::None);
        assert_ne!(Surface::String("a".into()), Surface::String("b".into()));
    }

    #[test]
    fn test_node_flags() {
        let flags = NodeFlags::RUN_NODE | NodeFlags::DELETED;
        assert!(flags.contains(NodeFlags::RUN_NODE));
        assert!(flags.contains(NodeFlags::DELETED));
        assert_eq!(NodeFlags::empty(), NodeFlags::empty());
    }
}
