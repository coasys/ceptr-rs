//! Tree-to-string conversion.
//! Maps from __t2s / _t2s in def.c.
//!
//! Produces the parenthesized s-expression format used by the C codebase:
//!   (TICK (TODAY (YEAR:2026) (MONTH:2) (DAY:22)) (NOW (HOUR:14) (MINUTE:30) (SECOND:5)))

use crate::node::Surface;
use crate::semantic::SemanticID;
use crate::tree::{NodeId, Tree};

/// Name resolver: given a SemanticID, return its human-readable name.
pub type NameFn = dyn Fn(SemanticID) -> String;

/// Convert a tree to a parenthesized string representation.
/// Maps from __t2s (def.c).
///
/// `name_fn` resolves SemanticIDs to names; if it returns an empty string
/// the numeric triple is used instead.
pub fn tree_to_string(tree: &Tree, root: NodeId, name_fn: &NameFn) -> String {
    let mut buf = String::new();
    write_node(tree, root, name_fn, &mut buf, 0, false);
    buf
}

/// Like `tree_to_string` but with indented (pretty-printed) output.
pub fn tree_to_string_indent(tree: &Tree, root: NodeId, name_fn: &NameFn) -> String {
    let mut buf = String::new();
    write_node(tree, root, name_fn, &mut buf, 0, true);
    buf
}

fn write_node(tree: &Tree, id: NodeId, name_fn: &NameFn, buf: &mut String, depth: usize, indent: bool) {
    let sym = tree.symbol(id);
    let name = name_fn(sym);
    let label = if name.is_empty() {
        format!("({}.{}.{})", sym.context, sym.semtype, sym.id)
    } else {
        name
    };

    if indent && depth > 0 {
        buf.push('\n');
        for _ in 0..depth {
            buf.push_str("  ");
        }
    }

    let child_count = tree.children(id);
    let surface = tree.surface(id);

    if child_count == 0 && matches!(surface, Surface::None) {
        // Leaf with no surface: just the symbol name
        buf.push('(');
        buf.push_str(&label);
        buf.push(')');
        return;
    }

    if child_count == 0 {
        // Leaf with surface value
        buf.push('(');
        buf.push_str(&label);
        write_surface(surface, name_fn, buf);
        buf.push(')');
        return;
    }

    // Node with children
    buf.push('(');
    buf.push_str(&label);
    write_surface_if_present(surface, name_fn, buf);

    if !indent {
        buf.push(' ');
    }

    for i in 1..=child_count {
        if !indent && i > 1 {
            buf.push(' ');
        }
        write_node(tree, tree.child(id, i), name_fn, buf, depth + 1, indent);
    }

    buf.push(')');
}

fn write_surface_if_present(surface: &Surface, name_fn: &NameFn, buf: &mut String) {
    match surface {
        Surface::None => {}
        _ => write_surface(surface, name_fn, buf),
    }
}

fn write_surface(surface: &Surface, name_fn: &NameFn, buf: &mut String) {
    match surface {
        Surface::None => {}
        Surface::Integer(v) => { buf.push(':'); buf.push_str(&v.to_string()); }
        Surface::Integer64(v) => { buf.push(':'); buf.push_str(&v.to_string()); }
        Surface::Float(v) => { buf.push(':'); buf.push_str(&v.to_string()); }
        Surface::Char(c) => { buf.push(':'); buf.push('\''); buf.push(*c as char); buf.push('\''); }
        Surface::Boolean(b) => { buf.push(':'); buf.push_str(if *b { "1" } else { "0" }); }
        Surface::String(s) => { buf.push(':'); buf.push_str(s); }
        Surface::Symbol(s) => {
            buf.push(':');
            let n = name_fn(*s);
            if n.is_empty() {
                buf.push_str(&format!("({}.{}.{})", s.context, s.semtype, s.id));
            } else {
                buf.push_str(&n);
            }
        }
        Surface::Bytes(b) => { buf.push(':'); buf.push_str(&format!("<{} bytes>", b.len())); }
        Surface::TreePath(p) => {
            buf.push(':');
            buf.push_str(&crate::path::sprint_path(p));
        }
    }
}

/// Convenience: dump a tree using `base_def_name` for symbol resolution.
pub fn dump_tree(tree: &Tree, root: NodeId) -> String {
    tree_to_string(tree, root, &|sid| {
        crate::base_defs::base_def_name(sid)
            .unwrap_or("")
            .to_string()
    })
}

/// Convenience: dump a tree with indentation using `base_def_name`.
pub fn dump_tree_indent(tree: &Tree, root: NodeId) -> String {
    tree_to_string_indent(tree, root, &|sid| {
        crate::base_defs::base_def_name(sid)
            .unwrap_or("")
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base_defs::*;

    #[test]
    fn test_dump_simple() {
        let mut t = Tree::new();
        let root = t.new_root(TICK);
        let today = t.new_child(root, TODAY);
        t.new_int(today, YEAR, 2026);
        t.new_int(today, MONTH, 2);
        t.new_int(today, DAY, 22);
        let now = t.new_child(root, NOW);
        t.new_int(now, HOUR, 14);
        t.new_int(now, MINUTE, 30);
        t.new_int(now, SECOND, 5);

        let s = dump_tree(&t, root);
        assert_eq!(s, "(TICK (TODAY (YEAR:2026) (MONTH:2) (DAY:22)) (NOW (HOUR:14) (MINUTE:30) (SECOND:5)))");
    }

    #[test]
    fn test_dump_leaf_no_surface() {
        let mut t = Tree::new();
        let root = t.new_root(SIGNAL);
        assert_eq!(dump_tree(&t, root), "(SIGNAL)");
    }

    #[test]
    fn test_dump_string_surface() {
        let mut t = Tree::new();
        let root = t.new_root(ASCII_STR);
        *t.surface_mut(root) = Surface::String("hello".into());
        assert_eq!(dump_tree(&t, root), "(ASCII_STR:hello)");
    }

    #[test]
    fn test_dump_indent() {
        let mut t = Tree::new();
        let root = t.new_root(TICK);
        let today = t.new_child(root, TODAY);
        t.new_int(today, YEAR, 2026);

        let s = dump_tree_indent(&t, root);
        assert!(s.contains('\n'));
        assert!(s.contains("  (YEAR:2026)"));
    }
}
