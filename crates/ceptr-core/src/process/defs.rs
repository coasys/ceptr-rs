//! Definition and introspection process reductions:
//! DEF_SYMBOL, DEF_STRUCTURE, DEF_PROCESS, DEF_RECEPTOR, DEF_PROTOCOL,
//! SELF_ADDR, GET_LABEL.

use ceptr_tree::{NodeId, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::NULL_SYMBOL;

use super::{ReductionContext, ReductionError};

/// SELF_ADDR: get the receptor's own address.
///
/// `(SELF_ADDR (RESULT_SYMBOL:sym))` → `(sym surface=receptor_addr)`
///
/// Maps from process.c:1223.
pub(super) fn reduce_self_addr(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let result_sym = rctx.tree.surface(rctx.tree.child(code, 1)).as_symbol();
    rctx.tree.morph(code, result_sym, Surface::Symbol(rctx.receptor_addr));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}

/// GET_LABEL: get a symbol's human-readable label.
///
/// `(GET_LABEL (LABEL_SYMBOL:sym) (LABEL_TYPE:type) ?(RESULT_SYMBOL:out_sym))`
///
/// Maps from process.c:1232.
pub(super) fn reduce_get_label(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let label_sym = tree.surface(tree.child(code, 1)).as_symbol();

    // Look up in base_defs
    let label = ceptr_tree::base_defs::base_def_name(label_sym)
        .unwrap_or("unknown");

    let result_sym = if tree.children(code) >= 3 {
        tree.surface(tree.child(code, 3)).as_symbol()
    } else {
        LABEL
    };

    tree.morph(code, result_sym, Surface::String(label.to_string()));
    while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
    Ok(())
}

/// DEF_SYMBOL: define a new symbol at runtime.
///
/// Maps from process.c:427 (DEF_SYMBOL_ID case).
pub(super) fn reduce_def_symbol(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let def = rctx.tree.detach(code, 1);
    let label = rctx.tree.surface(rctx.tree.child(def, 1)).as_str().to_string();
    let structure = rctx.tree.surface(rctx.tree.child(def, 2)).as_symbol();
    rctx.tree.free(def);

    let result_sym = if let Some(sem) = rctx.sem_table.as_mut() {
        sem.define_symbol(rctx.tree, rctx.receptor_context, &label, structure)
    } else {
        NULL_SYMBOL
    };

    rctx.tree.morph(code, RESULT_SYMBOL, Surface::Symbol(result_sym));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}

/// DEF_STRUCTURE: define a new structure at runtime.
///
/// Maps from process.c:435 (DEF_STRUCTURE_ID case).
pub(super) fn reduce_def_structure(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let def = rctx.tree.detach(code, 1);
    let label = rctx.tree.surface(rctx.tree.child(def, 1)).as_str().to_string();
    rctx.tree.free(def);

    let result_struc = if let Some(sem) = rctx.sem_table.as_mut() {
        sem.define_structure(rctx.tree, rctx.receptor_context, &label)
    } else {
        NULL_SYMBOL
    };

    rctx.tree.morph(code, RESULT_STRUCTURE, Surface::Symbol(result_struc));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}

/// DEF_PROCESS: define a new process at runtime.
///
/// Maps from process.c:443 (DEF_PROCESS_ID case).
pub(super) fn reduce_def_process(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let def = rctx.tree.detach(code, 1);
    let label = rctx.tree.surface(rctx.tree.child(def, 1)).as_str().to_string();
    rctx.tree.free(def);

    let result_proc = if let Some(sem) = rctx.sem_table.as_mut() {
        sem.define_process(rctx.tree, rctx.receptor_context, &label)
    } else {
        NULL_SYMBOL
    };

    rctx.tree.morph(code, RESULT_PROCESS, Surface::Symbol(result_proc));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}

/// DEF_RECEPTOR: define a new receptor type at runtime.
///
/// Maps from process.c:451 (DEF_RECEPTOR_ID case).
pub(super) fn reduce_def_receptor(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let def = rctx.tree.detach(code, 1);
    let label = rctx.tree.surface(rctx.tree.child(def, 1)).as_str().to_string();
    rctx.tree.free(def);

    let result_rec = if let Some(sem) = rctx.sem_table.as_mut() {
        let (rec_sym, _ctx) = sem.define_receptor(rctx.tree, rctx.receptor_context, &label);
        rec_sym
    } else {
        NULL_SYMBOL
    };

    rctx.tree.morph(code, RESULT_RECEPTOR, Surface::Symbol(result_rec));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}

/// DEF_PROTOCOL: define a new protocol at runtime.
///
/// Maps from process.c:459 (DEF_PROTOCOL_ID case).
pub(super) fn reduce_def_protocol(rctx: &mut ReductionContext, code: NodeId) -> Result<(), ReductionError> {
    if rctx.tree.children(code) < 1 {
        return Err(ReductionError::TooFewParams);
    }
    let def = rctx.tree.detach(code, 1);
    let label = rctx.tree.surface(rctx.tree.child(def, 1)).as_str().to_string();
    rctx.tree.free(def);

    let result_prot = if let Some(sem) = rctx.sem_table.as_mut() {
        sem.define_protocol(rctx.tree, rctx.receptor_context, &label)
    } else {
        NULL_SYMBOL
    };

    rctx.tree.morph(code, RESULT_PROTOCOL, Surface::Symbol(result_prot));
    while rctx.tree.children(code) > 0 { rctx.tree.free(rctx.tree.child(code, 1)); }
    Ok(())
}
