//! Pattern matching process reductions: MATCH, FILL, FILL_FROM_MATCH.

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::semeq;

use super::{ReductionError, reduce_to_child};

/// MATCH: test a semtrex pattern against a tree.
///
/// `(MATCH pattern tree ?return_match)` → BOOLEAN (or match results).
///
/// If 3 children: returns BOOLEAN of whether pattern matched.
/// If `return_match` is present and truthy: returns match results.
///
/// Maps from process.c:904.
pub(super) fn reduce_match(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) < 2 {
        return Err(ReductionError::TooFewParams);
    }

    let pattern = tree.child(code, 1);
    let target = tree.child(code, 2);

    // Check for 3-child form: (MATCH pattern target return_results_flag)
    // C accepts any non-zero integer as truthy, not just Boolean(true).
    let return_results = if tree.children(code) >= 3 {
        match tree.surface(tree.child(code, 3)) {
            Surface::Boolean(b) => *b,
            Surface::Integer(n) => *n != 0,
            _ => false,
        }
    } else {
        false
    };

    if return_results {
        // 3-child form with truthy flag: return match results tree
        let match_result = ceptr_semtrex::t_matchr(tree, pattern, tree, target);
        while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
        if let Some(result) = match_result {
            // Build full match results tree with paths and counts.
            // C structure: (SEMTREX_MATCH
            //   (SEMTREX_MATCH_SYMBOL:sym
            //     (SEMTREX_MATCH_PATH:path)
            //     (SEMTREX_MATCH_SIBLINGS_COUNT:count)))
            tree.morph(code, SEMTREX_MATCH, Surface::None);
            build_match_results(tree, code, &result.groups);
        } else {
            tree.morph(code, BOOLEAN, Surface::Boolean(false));
        }
    } else {
        // 2-child form: return BOOLEAN
        let matched = ceptr_semtrex::t_match(tree, pattern, tree, target);
        tree.morph(code, BOOLEAN, Surface::Boolean(matched));
        while tree.children(code) > 0 { tree.free(tree.child(code, 1)); }
    }
    Ok(())
}

/// Build match result children recursively from MatchGroups.
///
/// Each group becomes: (SEMTREX_MATCH_SYMBOL:sym
///   (SEMTREX_MATCH_PATH:path)
///   (SEMTREX_MATCH_SIBLINGS_COUNT:count)
///   ...nested groups...)
fn build_match_results(tree: &mut Tree, parent: NodeId, groups: &[ceptr_semtrex::MatchGroup]) {
    for group in groups {
        let entry = tree.new_child(parent, SEMTREX_MATCH_SYMBOL);
        *tree.surface_mut(entry) = Surface::Symbol(group.symbol);

        let path_node = tree.new_child(entry, SEMTREX_MATCH_PATH);
        *tree.surface_mut(path_node) = Surface::TreePath(group.path.clone());

        let count_node = tree.new_child(entry, SEMTREX_MATCH_SIBLINGS_COUNT);
        *tree.surface_mut(count_node) = Surface::Integer(group.sibling_count);

        // Recurse for nested groups
        if !group.children.is_empty() {
            build_match_results(tree, entry, &group.children);
        }
    }
}

/// FILL: fill a template tree from a semantic map.
///
/// `(FILL template semantic_map)` → filled template.
///
/// Walks the template looking for SLOT nodes and replaces them with
/// corresponding values from the semantic map.
///
/// Maps from process.c:933.
pub(super) fn reduce_fill(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) < 2 {
        return Err(ReductionError::TooFewParams);
    }

    let template = tree.child(code, 1);
    let sem_map = tree.child(code, 2);

    // Build a lookup from semantic references to their mapped values.
    let mut map_entries: Vec<(SemanticID, SemanticID, NodeId)> = Vec::new();
    for i in 1..=tree.children(sem_map) {
        let link = tree.child(sem_map, i);
        if tree.children(link) >= 2 {
            let ref_node = tree.child(link, 1);
            let ref_type = tree.symbol(ref_node);      // ROLE, GOAL, or USAGE
            let ref_sym = tree.surface(ref_node).as_symbol(); // the specific role/goal/usage symbol
            let value = tree.child(link, 2);
            map_entries.push((ref_type, ref_sym, value));
        }
    }

    // Walk the template tree looking for SLOT nodes and replace them
    fill_slots(tree, template, &map_entries);

    // Reduce to the (now-filled) template
    reduce_to_child(tree, code, 1)
}

/// Recursively walk a tree and replace SLOT nodes with values from the semantic map.
///
/// Maps from C: `__t_fill_template()` (tree.c:1049-1196).
/// Handles SLOT, SLOT_IS_VALUE_OF, SLOT_CHILDREN, and unmatched SLOT deletion.
pub(crate) fn fill_slots(tree: &mut Tree, node: NodeId, map: &[(SemanticID, SemanticID, NodeId)]) {
    let mut i = 1;
    while i <= tree.children(node) {
        let child = tree.child(node, i);
        if semeq(tree.symbol(child), SLOT) {
            // Found a SLOT — look up its semantic reference
            if tree.children(child) >= 1 {
                let ref_node = tree.child(child, 1);
                let ref_type = tree.symbol(ref_node);
                let ref_sym = tree.surface(ref_node).as_symbol();

                // Check for SLOT_IS_VALUE_OF (optional second child)
                let mut value_of = None;
                let mut has_slot_children = false;
                for ci in 2..=tree.children(child) {
                    let sc = tree.child(child, ci);
                    if semeq(tree.symbol(sc), SLOT_IS_VALUE_OF) {
                        value_of = Some(tree.surface(sc).as_symbol());
                    } else if semeq(tree.symbol(sc), SLOT_CHILDREN) {
                        has_slot_children = true;
                    }
                }

                // Find matching entry in the map
                if let Some((_, _, value_node)) = map.iter().find(|(rt, rs, _)| {
                    semeq(*rt, ref_type) && semeq(*rs, ref_sym)
                }) {
                    if let Some(target_sym) = value_of {
                        // SLOT_IS_VALUE_OF: copy surface value into node with target symbol
                        let val_surface = tree.surface(*value_node).clone();
                        tree.morph(child, target_sym, val_surface);
                        while tree.children(child) > 0 {
                            tree.free(tree.child(child, 1));
                        }
                        i += 1;
                    } else if has_slot_children {
                        // SLOT_CHILDREN: replace SLOT with mapped value,
                        // then move the SLOT_CHILDREN's children into the replacement
                        // (after recursively filling them).
                        // Maps from C: tree.c:1066-1071 + 1124-1137.
                        let cloned = tree.clone_subtree(*value_node);

                        // Find and process SLOT_CHILDREN
                        for ci in 2..=tree.children(child) {
                            let sc = tree.child(child, ci);
                            if semeq(tree.symbol(sc), SLOT_CHILDREN) {
                                // Recursively fill slots within SLOT_CHILDREN first
                                fill_slots(tree, sc, map);
                                // Move children from SLOT_CHILDREN to the replacement node
                                while tree.children(sc) > 0 {
                                    let grandchild = tree.detach(sc, 1);
                                    tree.reparent(grandchild, cloned);
                                }
                                break;
                            }
                        }

                        tree.replace(node, i, cloned);
                        i += 1;
                    } else {
                        // Standard SLOT: replace with clone of mapped value
                        let cloned = tree.clone_subtree(*value_node);
                        tree.replace(node, i, cloned);
                        i += 1;
                    }
                } else {
                    // No matching map entry — delete the SLOT node.
                    // C (tree.c:1174-1180): unmatched SLOT nodes are removed.
                    let detached = tree.detach(node, i);
                    tree.free(detached);
                    // Don't increment i — next child shifts into this position
                }
            } else {
                i += 1;
            }
        } else {
            // Recurse into non-SLOT children
            fill_slots(tree, child, map);
            i += 1;
        }
    }
}

/// FILL_FROM_MATCH: `(FILL_FROM_MATCH template match_results match_tree)` → filled template.
/// Maps from FILL_FROM_MATCH_ID case (process.c).
pub(super) fn reduce_fill_from_match(tree: &mut Tree, code: NodeId) -> Result<(), ReductionError> {
    if tree.children(code) < 3 {
        return Err(ReductionError::TooFewParams);
    }

    let _template = tree.child(code, 1);
    let stx_pattern = tree.child(code, 2);
    let data = tree.child(code, 3);

    // Match the pattern against data to get match results
    let matched = ceptr_semtrex::t_matchr(tree, stx_pattern, tree, data);

    if let Some(match_result) = matched {
        // Convert match results into a SEMANTIC_MAP, then use fill_slots
        let mut map_entries: Vec<(SemanticID, SemanticID, NodeId)> = Vec::new();
        collect_match_map(tree, data, &match_result.groups, &mut map_entries);

        let template = tree.child(code, 1);
        fill_slots(tree, template, &map_entries);
    }

    reduce_to_child(tree, code, 1)
}

/// Convert match groups into semantic map entries for FILL_FROM_MATCH.
fn collect_match_map(
    tree: &Tree,
    data_root: NodeId,
    groups: &[ceptr_semtrex::MatchGroup],
    entries: &mut Vec<(SemanticID, SemanticID, NodeId)>,
) {
    for group in groups {
        // Each group with a non-null symbol contributes a mapping
        let null_sym = SemanticID::new(0, 0, 0);
        if !semeq(group.symbol, null_sym) {
            if let Some(matched_node) = ceptr_semtrex::get_matched_node(tree, data_root, group) {
                entries.push((SEMTREX_MATCH_SYMBOL, group.symbol, matched_node));
            }
        }
        // Recurse into child groups
        collect_match_map(tree, data_root, &group.children, entries);
    }
}
