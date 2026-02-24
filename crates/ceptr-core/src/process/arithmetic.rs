//! Arithmetic, comparison, and string operation process reductions.

use ceptr_tree::{NodeId, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::semeq;

use super::{ReductionError, get_int};

/// Integer binary operation: extracts two i32 params, applies op, morphs code to result
pub(super) fn reduce_int_binop<F>(tree: &mut Tree, code: NodeId, op: F) -> Result<(), ReductionError>
where F: FnOnce(i32, i32) -> Result<i32, ReductionError>
{
    if tree.children(code) < 2 {
        return Err(ReductionError::TooFewParams);
    }
    let c1 = tree.child(code, 1);
    let c2 = tree.child(code, 2);

    let a = get_int(tree, c1)?;
    let b = get_int(tree, c2)?;
    let result_sym = tree.symbol(c1); // Preserve the symbol of the first operand

    let result = op(a, b)?;
    tree.morph(code, result_sym, Surface::Integer(result));
    while tree.children(code) > 0 {
        tree.free(tree.child(code, 1));
    }
    Ok(())
}

/// Integer comparison: extracts two i32 params, returns BOOLEAN
pub(super) fn reduce_int_cmp<F>(tree: &mut Tree, code: NodeId, cmp: F) -> Result<(), ReductionError>
where F: FnOnce(i32, i32) -> bool
{
    if tree.children(code) < 2 {
        return Err(ReductionError::TooFewParams);
    }
    let c1 = tree.child(code, 1);
    let c2 = tree.child(code, 2);

    let a = get_int(tree, c1)?;
    let b = get_int(tree, c2)?;
    let result = cmp(a, b);

    tree.morph(code, BOOLEAN, Surface::Boolean(result));
    while tree.children(code) > 0 {
        tree.free(tree.child(code, 1));
    }
    Ok(())
}

/// EQ_SYM: compare two symbol *surface values* for equality.
///
/// C (process.c:548-554) reads `*(Symbol*)_t_surface()` on both children —
/// comparing the surface values interpreted as Symbols, NOT the node labels.
///
/// Maps from process.c:1090 (EQ_SYM_ID case).
pub(super) fn reduce_eq_sym(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) < 2 {
        return Err(ReductionError::TooFewParams);
    }
    let c1 = tree.child(code, 1);
    let c2 = tree.child(code, 2);
    let result = semeq(tree.surface(c1).as_symbol(), tree.surface(c2).as_symbol());

    tree.morph(code, BOOLEAN, Surface::Boolean(result));
    while tree.children(code) > 0 {
        tree.free(tree.child(code, 1));
    }
    Ok(())
}

/// CONCAT_STR: concatenate string children.
///
/// If child 1 is RESULT_SYMBOL, its surface value is used as the output
/// symbol and concatenation starts from child 2. Otherwise, child 1's
/// node symbol is used as the output symbol and all children are concatenated.
///
/// Maps from process.c:607 (CONCAT_STR_ID case).
pub(super) fn reduce_concat_str(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    let count = tree.children(code);
    if count == 0 {
        return Err(ReductionError::TooFewParams);
    }

    // Check if child 1 is RESULT_SYMBOL (C: process.c:631-633)
    let first = tree.child(code, 1);
    let (result_sym, start_idx) = if semeq(tree.symbol(first), RESULT_SYMBOL) {
        (tree.surface(first).as_symbol(), 2)
    } else {
        (tree.symbol(first), 1)
    };

    let mut result = String::new();
    for i in start_idx..=count {
        let child = tree.child(code, i);
        match tree.surface(child) {
            Surface::String(s) => result.push_str(s),
            Surface::Integer(n) => result.push_str(&n.to_string()),
            Surface::Char(c) => result.push(*c as char),
            _ => {}
        }
    }

    tree.morph(code, result_sym, Surface::String(result));
    while tree.children(code) > 0 {
        tree.free(tree.child(code, 1));
    }
    Ok(())
}

/// CONTRACT_STR: combine chars and strings into a single string.
///
/// (CONTRACT_STR (RESULT_SYMBOL:sym) str_or_char ...)
/// Maps from process.c:631.
pub(super) fn reduce_contract_str(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }

    let result_sym_node = tree.child(code, 1);
    let result_sym = tree.surface(result_sym_node).as_symbol();

    let count = tree.children(code);
    let mut result = String::new();
    for i in 2..=count {
        let child = tree.child(code, i);
        match tree.surface(child) {
            Surface::String(s) => result.push_str(s),
            Surface::Char(c) => result.push(*c as char),
            Surface::Integer(n) => result.push_str(&n.to_string()),
            _ => {}
        }
    }

    tree.morph(code, result_sym, Surface::String(result));
    while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
    Ok(())
}

/// EXPAND_STR: convert a string into an ASCII_CHARS tree.
///
/// (EXPAND_STR "hello") → (ASCII_CHARS (ASCII_CHAR:'h') (ASCII_CHAR:'e') ...)
/// Maps from process.c:692.
pub(super) fn reduce_expand_str(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) == 0 {
        return Err(ReductionError::TooFewParams);
    }

    let str_node = tree.child(code, 1);
    let s = match tree.surface(str_node) {
        Surface::String(s) => s.clone(),
        _ => return Err(ReductionError::IncompatibleType),
    };

    tree.morph(code, ASCII_CHARS, Surface::None);
    while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }

    for byte in s.bytes() {
        tree.new_char(code, ASCII_CHAR, byte);
    }

    Ok(())
}
