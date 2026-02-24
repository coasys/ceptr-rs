//! Tree-to-JSON conversion.
//!
//! Provides two JSON export formats:
//! - [`tree_to_raw_json`] — compact JSON with semantic IDs as numeric triples
//! - [`tree_to_json`] — annotated JSON with type names and human-readable labels
//!
//! Maps from C: `_t2rawjson` and `_t2json` (tree.c:1785, tree.c:1912).

use crate::node::Surface;
use crate::semantic::SemanticID;
use crate::tree::{NodeId, Tree};

/// Name resolver: given a SemanticID, return its human-readable name.
pub type NameFn = dyn Fn(SemanticID) -> Option<String>;

/// Structure resolver: given a symbol, return its structure SemanticID.
pub type StructureFn = dyn Fn(SemanticID) -> Option<SemanticID>;

/// Convert a tree to raw JSON format.
///
/// Produces `{"sem":[ctx,type,id],"surface":...,"children":[...]}`.
/// The semantic ID is always a numeric triple. Surface values are
/// rendered according to their type.
///
/// Maps from C: `_t2rawjson` (tree.c:1785).
pub fn tree_to_raw_json(tree: &Tree, root: NodeId) -> String {
    let mut buf = String::new();
    write_raw_json(tree, root, 0, &mut buf);
    buf
}

/// Convert a tree to annotated JSON format.
///
/// Produces `{"symbol":{"context":ctx,"id":id},"type":"TYPE","name":"NAME","surface":...}`.
/// Includes type information and human-readable names.
///
/// Maps from C: `_t2json` (tree.c:1912).
pub fn tree_to_json(
    tree: &Tree,
    root: NodeId,
    name_fn: &NameFn,
    structure_fn: &StructureFn,
) -> String {
    let mut buf = String::new();
    write_json(tree, root, 0, name_fn, structure_fn, &mut buf);
    buf
}

fn write_sem(buf: &mut String, s: SemanticID) {
    buf.push_str(&format!("[{},{},{}]", s.context, s.semtype, s.id));
}

fn escape_json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < '\x20' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn write_raw_json(tree: &Tree, id: NodeId, level: i32, buf: &mut String) {
    let sym = tree.symbol(id);

    // Indentation
    if level > 0 {
        for _ in 0..level.unsigned_abs() {
            buf.push(' ');
        }
    }

    buf.push_str("{\"sem\":");
    write_sem(buf, sym);

    // Write surface based on type
    let surface = tree.surface(id);
    match surface {
        Surface::String(s) => {
            buf.push_str(&format!(",\"surface\":\"{}\"", escape_json_string(s)));
        }
        Surface::Integer(n) => {
            buf.push_str(&format!(",\"surface\":{}", n));
        }
        Surface::Integer64(n) => {
            buf.push_str(&format!(",\"surface\":{}", n));
        }
        Surface::Float(f) => {
            buf.push_str(&format!(",\"surface\":{}", f));
        }
        Surface::Boolean(b) => {
            buf.push_str(&format!(",\"surface\":{}", if *b { 1 } else { 0 }));
        }
        Surface::Char(c) => {
            let ch = *c as char;
            if ch == '"' {
                buf.push_str(",\"surface\":\"\\\"\"");
            } else {
                buf.push_str(&format!(",\"surface\":\"{}\"", ch));
            }
        }
        Surface::Symbol(s) => {
            buf.push_str(",\"surface\":");
            write_sem(buf, *s);
        }
        Surface::TreePath(p) => {
            buf.push_str(&format!(",\"surface\":\"{}\"", crate::path::sprint_path(p)));
        }
        Surface::Bytes(b) => {
            buf.push_str(&format!(",\"surface\":\"<{} bytes>\"", b.len()));
        }
        Surface::None => {}
    }

    // Children
    let child_count = tree.children(id);
    if child_count > 0 {
        buf.push_str(",\"children\":[");
        for i in 1..=child_count {
            if i > 1 { buf.push(','); }
            write_raw_json(tree, tree.child(id, i), level + 1, buf);
        }
        buf.push(']');
    }

    buf.push('}');
}

fn write_json(
    tree: &Tree,
    id: NodeId,
    level: i32,
    name_fn: &NameFn,
    structure_fn: &StructureFn,
    buf: &mut String,
) {
    let sym = tree.symbol(id);
    let name = name_fn(sym).unwrap_or_else(|| format!("<{}.{}.{}>", sym.context, sym.semtype, sym.id));

    // Check if this is a process
    if sym.is_process() {
        buf.push_str(&format!("{{ \"type\":\"process\",\"name\":\"{}\"", escape_json_string(&name)));
    } else {
        buf.push_str(&format!("{{ \"symbol\":{{\"context\":{},\"id\":{}}},", sym.context, sym.id));

        // Get structure type name
        let type_name = structure_fn(sym)
            .and_then(|st| name_fn(st))
            .unwrap_or_else(|| "unknown".to_string());

        // Write surface based on structure type
        let surface = tree.surface(id);
        match surface {
            Surface::String(s) => {
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\",\"surface\":\"{}\"",
                    type_name, escape_json_string(&name), escape_json_string(s)
                ));
            }
            Surface::Integer(n) => {
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\",\"surface\":{}",
                    type_name, escape_json_string(&name), n
                ));
            }
            Surface::Integer64(n) => {
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\",\"surface\":{}",
                    type_name, escape_json_string(&name), n
                ));
            }
            Surface::Float(f) => {
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\",\"surface\":{}",
                    type_name, escape_json_string(&name), f
                ));
            }
            Surface::Boolean(b) => {
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\",\"surface\":{}",
                    type_name, escape_json_string(&name), if *b { 1 } else { 0 }
                ));
            }
            Surface::Char(c) => {
                let ch = *c as char;
                if ch == '"' {
                    buf.push_str(&format!(
                        "\"type\":\"{}\",\"name\":\"{}\",\"surface\":\"\\\"\"",
                        type_name, escape_json_string(&name)
                    ));
                } else {
                    buf.push_str(&format!(
                        "\"type\":\"{}\",\"name\":\"{}\",\"surface\":\"{}\"",
                        type_name, escape_json_string(&name), ch
                    ));
                }
            }
            Surface::Symbol(s) => {
                let sym_name = name_fn(*s).unwrap_or_else(|| "<unknown>".to_string());
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\",\"surface\":\"{}\"",
                    type_name, escape_json_string(&name), escape_json_string(&sym_name)
                ));
            }
            Surface::TreePath(p) => {
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\",\"surface\":\"{}\"",
                    type_name, escape_json_string(&name), crate::path::sprint_path(p)
                ));
            }
            Surface::Bytes(b) => {
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\",\"surface\":\"<{} bytes>\"",
                    type_name, escape_json_string(&name), b.len()
                ));
            }
            Surface::None => {
                buf.push_str(&format!(
                    "\"type\":\"{}\",\"name\":\"{}\"",
                    type_name, escape_json_string(&name)
                ));
            }
        }
    }

    // Children
    let child_count = tree.children(id);
    if child_count > 0 {
        buf.push_str(",\"children\":[");
        for i in 1..=child_count {
            if i > 1 { buf.push(','); }
            write_json(tree, tree.child(id, i), level + 1, name_fn, structure_fn, buf);
        }
        buf.push(']');
    }

    buf.push('}');
}

/// Convenience: convert tree to raw JSON using `base_def_name` for resolution.
pub fn dump_raw_json(tree: &Tree, root: NodeId) -> String {
    tree_to_raw_json(tree, root)
}

/// Convenience: convert tree to annotated JSON using base definitions.
pub fn dump_json(tree: &Tree, root: NodeId) -> String {
    tree_to_json(tree, root,
        &|sid| crate::base_defs::base_def_name(sid).map(|s| s.to_string()),
        &|_sid| {
            // Structure lookup for base symbols is not stored in base_defs,
            // so we return None (the JSON output will use "unknown" type).
            // For full structure resolution, pass a custom structure_fn.
            None
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base_defs::*;

    #[test]
    fn test_raw_json_simple() {
        let mut t = Tree::new();
        let root = t.new_root(YEAR);
        *t.surface_mut(root) = Surface::Integer(2026);

        let json = tree_to_raw_json(&t, root);
        assert!(json.contains("\"sem\":["));
        assert!(json.contains("\"surface\":2026"));
    }

    #[test]
    fn test_raw_json_with_children() {
        let mut t = Tree::new();
        let root = t.new_root(TICK);
        let today = t.new_child(root, TODAY);
        t.new_int(today, YEAR, 2026);
        t.new_int(today, MONTH, 2);

        let json = tree_to_raw_json(&t, root);
        assert!(json.contains("\"children\":["));
        assert!(json.contains("\"surface\":2026"));
        assert!(json.contains("\"surface\":2"));
    }

    #[test]
    fn test_raw_json_string_surface() {
        let mut t = Tree::new();
        let root = t.new_root(ASCII_STR);
        *t.surface_mut(root) = Surface::String("hello world".into());

        let json = tree_to_raw_json(&t, root);
        assert!(json.contains("\"surface\":\"hello world\""));
    }

    #[test]
    fn test_raw_json_symbol_surface() {
        let mut t = Tree::new();
        let root = t.new_root(SEMTREX_SYMBOL);
        *t.surface_mut(root) = Surface::Symbol(SIGNAL);

        let json = tree_to_raw_json(&t, root);
        // Should contain the symbol as a triple
        assert!(json.contains("\"surface\":["));
    }

    #[test]
    fn test_json_annotated() {
        let mut t = Tree::new();
        let root = t.new_root(YEAR);
        *t.surface_mut(root) = Surface::Integer(2026);

        let json = dump_json(&t, root);
        assert!(json.contains("\"name\":\"YEAR\""));
        assert!(json.contains("\"surface\":2026"));
    }

    #[test]
    fn test_json_escape() {
        let mut t = Tree::new();
        let root = t.new_root(ASCII_STR);
        *t.surface_mut(root) = Surface::String("he said \"hello\"".into());

        let json = tree_to_raw_json(&t, root);
        assert!(json.contains("\\\"hello\\\""));
    }
}
