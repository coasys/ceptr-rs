//! S-expression parser for semantic trees.
//!
//! Parses the parenthesized format produced by [`dump`](crate::dump):
//! ```text
//! (TICK (TODAY (YEAR:2026) (MONTH:2) (DAY:22)))
//! ```
//!
//! The parser uses a name resolver to look up symbol names → [`SemanticID`]s,
//! and a structure resolver to determine how to interpret surface values.
//!
//! Maps from C: `__t_tokenize` and `_t_parse` (tree.c:832, tree.c:919).

use crate::node::Surface;
use crate::semantic::SemanticID;
use crate::tree::{NodeId, Tree};

/// Name resolver: given a label string, return its SemanticID.
pub type ResolveFn = dyn Fn(&str) -> Option<SemanticID>;

/// Structure resolver: given a symbol, return its structure SemanticID.
pub type StructureResolveFn = dyn Fn(SemanticID) -> Option<SemanticID>;

/// Token types produced by the tokenizer.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Open,           // (
    Close,          // )
    Label(String),  // symbol name like YEAR, TICK
    Colon,          // :
    IntVal(i32),
    Int64Val(i64),
    FloatVal(f32),
    StrVal(String),  // "quoted string"
    CharVal(u8),     // 'c'
    PathVal(Vec<i32>), // /1/2/3
}

/// Tokenize an s-expression string.
///
/// Maps from C: `__t_tokenize` (tree.c:832).
fn tokenize(s: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        match c {
            b'(' => { tokens.push(Token::Open); i += 1; }
            b')' => { tokens.push(Token::Close); i += 1; }
            b':' => { tokens.push(Token::Colon); i += 1; }
            b'\'' => {
                // Character literal: 'c'
                i += 1;
                if i >= bytes.len() { return Err("expecting char value".into()); }
                let ch = bytes[i];
                i += 1;
                if i >= bytes.len() || bytes[i] != b'\'' {
                    return Err("expecting closing '".into());
                }
                i += 1;
                tokens.push(Token::CharVal(ch));
            }
            b'"' => {
                // String literal
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b'"' { i += 1; }
                if i >= bytes.len() { return Err("no closing quote".into()); }
                let s = std::str::from_utf8(&bytes[start..i])
                    .map_err(|e| format!("invalid utf8: {}", e))?;
                tokens.push(Token::StrVal(s.to_string()));
                i += 1;
            }
            b'/' => {
                // Path literal: /1/2/3
                let mut path = Vec::new();
                while i < bytes.len() && bytes[i] == b'/' {
                    i += 1;
                    let start = i;
                    while i < bytes.len() && bytes[i].is_ascii_digit() { i += 1; }
                    if start < i {
                        let num: i32 = std::str::from_utf8(&bytes[start..i])
                            .unwrap().parse().unwrap();
                        path.push(num);
                    }
                }
                tokens.push(Token::PathVal(path));
            }
            _ if c.is_ascii_digit() || (c == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()) || c == b'.' => {
                // Number (int, int64, or float)
                let start = i;
                let mut is_float = false;
                if c == b'-' { i += 1; }
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    if bytes[i] == b'.' { is_float = true; }
                    i += 1;
                }
                let num_str = std::str::from_utf8(&bytes[start..i]).unwrap();
                if is_float {
                    let f: f32 = num_str.parse().map_err(|e| format!("bad float: {}", e))?;
                    tokens.push(Token::FloatVal(f));
                } else {
                    // Try i32 first, then i64
                    if let Ok(n) = num_str.parse::<i32>() {
                        tokens.push(Token::IntVal(n));
                    } else if let Ok(n) = num_str.parse::<i64>() {
                        tokens.push(Token::Int64Val(n));
                    } else {
                        return Err(format!("bad number: {}", num_str));
                    }
                }
            }
            _ if c.is_ascii_alphanumeric() || c == b'_' => {
                // Label
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let label = std::str::from_utf8(&bytes[start..i]).unwrap();
                tokens.push(Token::Label(label.to_string()));
            }
            _ => {
                return Err(format!("unexpected character: '{}'", c as char));
            }
        }
    }

    Ok(tokens)
}

/// Parse an s-expression string into a tree.
///
/// Uses `resolve_fn` to look up symbol names to SemanticIDs, and
/// `structure_fn` to determine how to interpret surface values
/// (which structure a symbol has).
///
/// The format is: `(SYMBOL:value child1 child2 ...)`
/// - Parenthesized nodes with optional `:value` surface
/// - Values can be integers, floats, strings (quoted), chars, or paths
///
/// Maps from C: `_t_parse` (tree.c:919).
pub fn t_parse(
    tree: &mut Tree,
    parent: Option<NodeId>,
    input: &str,
    resolve_fn: &ResolveFn,
    structure_fn: &StructureResolveFn,
) -> Result<NodeId, String> {
    let tokens = tokenize(input)?;
    let mut idx = 0;
    let result = parse_node(tree, parent, &tokens, &mut idx, resolve_fn, structure_fn)?;
    Ok(result)
}

fn parse_node(
    tree: &mut Tree,
    parent: Option<NodeId>,
    tokens: &[Token],
    idx: &mut usize,
    resolve_fn: &ResolveFn,
    structure_fn: &StructureResolveFn,
) -> Result<NodeId, String> {
    // Expect '('
    if *idx >= tokens.len() { return Err("unexpected end of input".into()); }
    if tokens[*idx] != Token::Open { return Err(format!("expected '(', got {:?}", tokens[*idx])); }
    *idx += 1;

    // Expect label
    if *idx >= tokens.len() { return Err("unexpected end after '('".into()); }
    let label = match &tokens[*idx] {
        Token::Label(l) => l.clone(),
        other => return Err(format!("expected symbol label, got {:?}", other)),
    };
    *idx += 1;

    let sym = resolve_fn(&label)
        .ok_or_else(|| format!("unknown symbol: {}", label))?;

    // Create the node
    let node = if let Some(p) = parent {
        tree.new_child(p, sym)
    } else {
        tree.new_root(sym)
    };

    // Check for ':' (surface value)
    if *idx < tokens.len() && tokens[*idx] == Token::Colon {
        *idx += 1;
        if *idx >= tokens.len() { return Err("expected value after ':'".into()); }

        let surface = match &tokens[*idx] {
            Token::IntVal(n) => Surface::Integer(*n),
            Token::Int64Val(n) => Surface::Integer64(*n),
            Token::FloatVal(f) => Surface::Float(*f),
            Token::StrVal(s) => Surface::String(s.clone()),
            Token::CharVal(c) => Surface::Char(*c),
            Token::PathVal(p) => Surface::TreePath(p.clone()),
            Token::Label(l) => {
                // Could be a symbol reference
                if let Some(sid) = resolve_fn(l) {
                    Surface::Symbol(sid)
                } else {
                    // Treat as string
                    Surface::String(l.clone())
                }
            }
            other => return Err(format!("expected value, got {:?}", other)),
        };
        *tree.surface_mut(node) = surface;
        *idx += 1;
    }

    // Parse children until ')'
    while *idx < tokens.len() && tokens[*idx] != Token::Close {
        if tokens[*idx] == Token::Open {
            parse_node(tree, Some(node), tokens, idx, resolve_fn, structure_fn)?;
        } else {
            return Err(format!("expected '(' or ')', got {:?}", tokens[*idx]));
        }
    }

    // Consume ')'
    if *idx >= tokens.len() { return Err("expected ')'".into()); }
    *idx += 1;

    Ok(node)
}

/// Convenience: parse using `base_def_name_to_id` for symbol resolution.
pub fn parse_with_base_defs(tree: &mut Tree, input: &str) -> Result<NodeId, String> {
    t_parse(
        tree,
        None,
        input,
        &|label| crate::base_defs::base_def_name_to_id(label),
        &|_sym| None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base_defs::*;

    #[test]
    fn test_tokenize_simple() {
        let tokens = tokenize("(YEAR:2026)").unwrap();
        assert_eq!(tokens, vec![
            Token::Open,
            Token::Label("YEAR".into()),
            Token::Colon,
            Token::IntVal(2026),
            Token::Close,
        ]);
    }

    #[test]
    fn test_tokenize_string() {
        let tokens = tokenize("(ASCII_STR:\"hello world\")").unwrap();
        assert_eq!(tokens, vec![
            Token::Open,
            Token::Label("ASCII_STR".into()),
            Token::Colon,
            Token::StrVal("hello world".into()),
            Token::Close,
        ]);
    }

    #[test]
    fn test_tokenize_nested() {
        let tokens = tokenize("(TICK (TODAY (YEAR:2026)))").unwrap();
        assert_eq!(tokens.len(), 11);
        assert_eq!(tokens[0], Token::Open);
        assert_eq!(tokens[1], Token::Label("TICK".into()));
        assert_eq!(tokens[2], Token::Open);
        assert_eq!(tokens[8], Token::Close);
    }

    #[test]
    fn test_parse_simple() {
        let mut tree = Tree::new();
        let root = parse_with_base_defs(&mut tree, "(YEAR:2026)").unwrap();
        assert!(crate::semantic::semeq(tree.symbol(root), YEAR));
        assert_eq!(*tree.surface(root), Surface::Integer(2026));
    }

    #[test]
    fn test_parse_nested() {
        let mut tree = Tree::new();
        let root = parse_with_base_defs(
            &mut tree,
            "(TICK (TODAY (YEAR:2026) (MONTH:2) (DAY:22)))",
        ).unwrap();

        assert!(crate::semantic::semeq(tree.symbol(root), TICK));
        assert_eq!(tree.children(root), 1);

        let today = tree.child(root, 1);
        assert!(crate::semantic::semeq(tree.symbol(today), TODAY));
        assert_eq!(tree.children(today), 3);

        let year = tree.child(today, 1);
        assert_eq!(*tree.surface(year), Surface::Integer(2026));
    }

    #[test]
    fn test_parse_string_surface() {
        let mut tree = Tree::new();
        let root = parse_with_base_defs(
            &mut tree,
            "(ASCII_STR:\"hello\")",
        ).unwrap();
        assert_eq!(*tree.surface(root), Surface::String("hello".into()));
    }

    #[test]
    fn test_parse_roundtrip() {
        // Build a tree, dump it, parse it back
        let mut tree = Tree::new();
        let root = tree.new_root(TICK);
        let today = tree.new_child(root, TODAY);
        tree.new_int(today, YEAR, 2026);
        tree.new_int(today, MONTH, 2);
        tree.new_int(today, DAY, 22);

        let s = crate::dump::dump_tree(&tree, root);

        let mut tree2 = Tree::new();
        let root2 = parse_with_base_defs(&mut tree2, &s).unwrap();

        let s2 = crate::dump::dump_tree(&tree2, root2);
        assert_eq!(s, s2);
    }

    #[test]
    fn test_parse_symbol_surface() {
        let mut tree = Tree::new();
        let root = parse_with_base_defs(
            &mut tree,
            "(SEMTREX_SYMBOL:SIGNAL)",
        ).unwrap();
        assert!(crate::semantic::semeq(tree.symbol(root), SEMTREX_SYMBOL));
        assert_eq!(*tree.surface(root), Surface::Symbol(SIGNAL));
    }

    #[test]
    fn test_parse_unknown_symbol_error() {
        let mut tree = Tree::new();
        let result = parse_with_base_defs(&mut tree, "(NONEXISTENT:42)");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("unknown symbol"));
    }
}
