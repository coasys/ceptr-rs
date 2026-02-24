//! Instance store process reductions: NEW, GET, DEL.

use ceptr_tree::{NodeId, Surface, Tree};
use ceptr_tree::base_defs::*;

use super::{ReductionContext, ReductionError};

/// Helper: extract an Xaddr from a WHICH_XADDR node.
/// The node has two children: child 1 = symbol (Symbol surface), child 2 = addr (Integer surface).
pub(super) fn extract_xaddr(tree: &Tree, node: NodeId) -> Option<crate::receptor::Xaddr> {
    if tree.children(node) < 2 { return None; }
    let sym_node = tree.child(node, 1);
    let addr_node = tree.child(node, 2);
    let symbol = match tree.surface(sym_node) {
        Surface::Symbol(s) => *s,
        _ => return None,
    };
    let addr = match tree.surface(addr_node) {
        Surface::Integer(n) => *n as usize,
        _ => return None,
    };
    Some(crate::receptor::Xaddr { symbol, addr })
}

/// Helper: build a WHICH_XADDR node encoding an Xaddr.
pub(super) fn build_xaddr_node(tree: &mut Tree, xa: &crate::receptor::Xaddr) -> NodeId {
    let node = tree.new_root(WHICH_XADDR);
    tree.new_symbol(node, NEW_TYPE, xa.symbol);
    tree.new_int(node, TEST_INT_SYMBOL, xa.addr as i32);
    node
}

/// GET: `(GET xaddr)` → clone of the instance at xaddr.
/// Maps from GET_ID case (process.c).
pub(super) fn reduce_get(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let xaddr_node = rctx.tree.child(code, 1);
    let xa = extract_xaddr(rctx.tree, xaddr_node)
        .ok_or(ReductionError::SignatureMismatch)?;

    let bucket = rctx.instances.get(&xa.symbol)
        .ok_or(ReductionError::TreeError("GET: unknown symbol".into()))?;
    let instance_nid = bucket.get(xa.addr - 1)
        .and_then(|opt| opt.as_ref())
        .ok_or(ReductionError::TreeError("GET: invalid xaddr".into()))?;

    // Clone the instance and replace the code node
    let cloned = rctx.tree.clone_subtree(*instance_nid);
    let sym = rctx.tree.symbol(cloned);
    let surface = rctx.tree.surface(cloned).clone();
    let children: Vec<NodeId> = (1..=rctx.tree.children(cloned))
        .map(|i| rctx.tree.clone_subtree(rctx.tree.child(cloned, i)))
        .collect();
    rctx.tree.free(cloned);
    rctx.tree.morph(code, sym, surface);
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    for c in children { rctx.tree.reparent(c, code); }
    Ok(())
}

/// DEL: `(DEL xaddr)` → clone of the instance, then delete it.
/// Maps from DEL_ID case (process.c).
pub(super) fn reduce_del(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let xaddr_node = rctx.tree.child(code, 1);
    let xa = extract_xaddr(rctx.tree, xaddr_node)
        .ok_or(ReductionError::SignatureMismatch)?;

    // Clone first, then delete
    let bucket = rctx.instances.get(&xa.symbol)
        .ok_or(ReductionError::TreeError("DEL: unknown symbol".into()))?;
    let instance_nid = bucket.get(xa.addr - 1)
        .and_then(|opt| opt.as_ref())
        .ok_or(ReductionError::TreeError("DEL: invalid xaddr".into()))?;
    let cloned = rctx.tree.clone_subtree(*instance_nid);

    // Delete the instance
    if let Some(bucket) = rctx.instances.get_mut(&xa.symbol) {
        if xa.addr >= 1 && xa.addr <= bucket.len() {
            bucket[xa.addr - 1] = None;
        }
    }

    // Replace code with the cloned instance
    let sym = rctx.tree.symbol(cloned);
    let surface = rctx.tree.surface(cloned).clone();
    let children: Vec<NodeId> = (1..=rctx.tree.children(cloned))
        .map(|i| rctx.tree.clone_subtree(rctx.tree.child(cloned, i)))
        .collect();
    rctx.tree.free(cloned);
    rctx.tree.morph(code, sym, surface);
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    for c in children { rctx.tree.reparent(c, code); }
    Ok(())
}

/// NEW: `(NEW symbol_type value)` → store value as instance, return WHICH_XADDR.
/// Maps from NEW_ID case (process.c).
pub(super) fn reduce_new(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 2 {
        return Err(ReductionError::TooFewParams);
    }
    let type_node = rctx.tree.child(code, 1);
    let symbol = match rctx.tree.surface(type_node) {
        Surface::Symbol(s) => *s,
        _ => return Err(ReductionError::SignatureMismatch),
    };

    // Clone the value and store it
    let value_node = rctx.tree.child(code, 2);
    let stored = rctx.tree.clone_subtree(value_node);
    // Relabel the clone with the requested symbol
    let surface = rctx.tree.surface(stored).clone();
    rctx.tree.morph(stored, symbol, surface);

    // Store in instance table
    let bucket = rctx.instances.entry(symbol).or_default();
    bucket.push(Some(stored));
    let addr = bucket.len();
    let xa = crate::receptor::Xaddr { symbol, addr };

    // Build WHICH_XADDR result
    let result = build_xaddr_node(rctx.tree, &xa);
    let result_sym = rctx.tree.symbol(result);
    let result_surface = rctx.tree.surface(result).clone();
    let result_children: Vec<NodeId> = (1..=rctx.tree.children(result))
        .map(|i| rctx.tree.clone_subtree(rctx.tree.child(result, i)))
        .collect();
    rctx.tree.free(result);
    rctx.tree.morph(code, result_sym, result_surface);
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    for c in result_children { rctx.tree.reparent(c, code); }
    Ok(())
}
