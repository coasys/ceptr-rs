//! Match-based tree replacement and embodiment.
//!
//! After a successful semtrex match, this module provides tools to:
//!
//! - [`get_matched_node`] — follow a [`MatchGroup`]'s path to find the
//!   corresponding node in the data tree.
//! - [`find_group`] — search a [`MatchResult`] for a group by symbol.
//! - [`embody_from_match`] — build a new tree by cloning matched regions
//!   from the data tree based on captured groups.
//! - [`stx_replace`] — repeatedly match a pattern and replace matched
//!   nodes in-place (walk-match-replace loop).
//!
//! Maps from C: `_stx_get_matched_node`, `__t_embody_from_match`,
//! `_stx_replace` (semtrex.c).

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::path;
use ceptr_tree::semantic::semeq;

use crate::matcher::{MatchGroup, MatchResult};

/// Follow a match group's path to find the matched node in the data tree.
///
/// Returns `Some(node)` if the path is valid, `None` otherwise.
/// An empty path returns `root` itself.
///
/// Maps from `_stx_get_matched_node` (semtrex.c:49).
pub fn get_matched_node(tree: &Tree, root: NodeId, group: &MatchGroup) -> Option<NodeId> {
    if group.path.is_empty() {
        Some(root)
    } else {
        path::get_by_path(tree, root, &group.path)
    }
}

/// Find a captured group by its symbol, searching recursively through
/// the match result's group tree.
pub fn find_group(result: &MatchResult, symbol: SemanticID) -> Option<&MatchGroup> {
    for g in &result.groups {
        if let Some(found) = find_group_in(g, symbol) {
            return Some(found);
        }
    }
    None
}

fn find_group_in(group: &MatchGroup, symbol: SemanticID) -> Option<&MatchGroup> {
    if semeq(group.symbol, symbol) {
        return Some(group);
    }
    for child in &group.children {
        if let Some(found) = find_group_in(child, symbol) {
            return Some(found);
        }
    }
    None
}

/// Build a new tree from match results by cloning matched subtrees.
///
/// For each match group, clones the matched region from `data_tree` into
/// `dest_tree`. Groups with `NULL_SYMBOL` are skipped. Compound groups
/// (those with child groups) create a parent node and recurse; leaf groups
/// clone the matched nodes directly.
///
/// Returns the root [`NodeId`] in `dest_tree`, or `None` if the group was null.
///
/// Maps from `__t_embody_from_match` (semtrex.c:79).
pub fn embody_from_match(
    data_tree: &Tree,
    data_root: NodeId,
    group: &MatchGroup,
    dest_tree: &mut Tree,
) -> Option<NodeId> {
    let null_sym = SemanticID { context: 0, semtype: 0, id: 0 };
    if semeq(group.symbol, null_sym) {
        return None;
    }

    if !group.children.is_empty() {
        // Compound: create parent node with symbol, recurse into child groups
        let node = dest_tree.new_root(group.symbol);
        for child_group in &group.children {
            if let Some(child_node) = embody_from_match(data_tree, data_root, child_group, dest_tree) {
                dest_tree.reparent(child_node, node);
            }
        }
        Some(node)
    } else {
        // Leaf group: clone matched nodes from data tree
        if let Some(start_node) = get_matched_node(data_tree, data_root, group) {
            // Clone the matched region
            let cloned = clone_matched_region(data_tree, start_node, group, dest_tree);
            // Morph the root to the group's symbol
            if let Some(root_id) = cloned {
                let surface = dest_tree.surface(root_id).clone();
                dest_tree.morph(root_id, group.symbol, surface);
            }
            cloned
        } else {
            None
        }
    }
}

/// Clone matched nodes from data tree into dest tree.
/// If sibling_count > 1, creates a container with the group symbol.
fn clone_matched_region(
    data_tree: &Tree,
    start_node: NodeId,
    group: &MatchGroup,
    dest_tree: &mut Tree,
) -> Option<NodeId> {
    if group.sibling_count <= 1 {
        // Single node: deep clone
        Some(clone_into(data_tree, start_node, dest_tree))
    } else {
        // Multiple siblings: clone each into a container
        let container = dest_tree.new_root(group.symbol);
        let parent = data_tree.parent(start_node)?;
        let start_idx = group.path.last().copied().unwrap_or(1);
        for i in 0..group.sibling_count {
            let idx = (start_idx + i) as usize;
            if idx >= 1 && idx <= data_tree.children(parent) {
                let sibling = data_tree.child(parent, idx);
                let cloned = clone_into(data_tree, sibling, dest_tree);
                dest_tree.reparent(cloned, container);
            }
        }
        Some(container)
    }
}

/// Deep clone a subtree from one tree into another tree (as a root).
fn clone_into(src: &Tree, src_node: NodeId, dest: &mut Tree) -> NodeId {
    let sym = src.symbol(src_node);
    let surface = src.surface(src_node).clone();
    let new_node = dest.new_root(sym);
    *dest.surface_mut(new_node) = surface;

    for i in 1..=src.children(src_node) {
        let child = src.child(src_node, i);
        let new_child = clone_into(src, child, dest);
        dest.reparent(new_child, new_node);
    }

    new_node
}

/// Walk-match-replace: repeatedly match a pattern and replace matched nodes.
///
/// Finds all matches of the semtrex pattern in `tree` where the captured
/// group with `group_symbol` matches, and replaces each matched node's
/// symbol and surface. Children of replaced nodes are removed.
///
/// The loop continues until no more matches are found.
///
/// Maps from `_stx_replace` (semtrex.c:141).
pub fn stx_replace(
    semtrex: &Tree,
    stx_root: NodeId,
    tree: &mut Tree,
    tree_root: NodeId,
    group_symbol: SemanticID,
    replacement_sym: SemanticID,
    replacement_surface: Surface,
) {
    loop {
        let result = crate::matcher::t_matchr(semtrex, stx_root, tree, tree_root);
        let Some(result) = result else { break };

        let Some(group) = find_group(&result, group_symbol) else { break };

        let Some(matched_node) = get_matched_node(tree, tree_root, group) else { break };

        // Replace the matched node's symbol and surface
        tree.morph(matched_node, replacement_sym, replacement_surface.clone());

        // Remove children of the matched node (replace_node behavior)
        while tree.children(matched_node) > 0 {
            tree.free(tree.child(matched_node, 1));
        }
    }
}

/// Walk-match-replace with a full subtree replacement.
///
/// Like [`stx_replace`], but replaces each matched node with a deep clone
/// of the `replacement` subtree (including its children), not just a
/// symbol+surface leaf.
///
/// C (semtrex.c:829-839) uses `_t_replace_node(x, _t_clone(replace))` which
/// replaces the node in-place with a full deep clone of the replacement tree.
///
/// Maps from `_stx_replace` (semtrex.c:829).
pub fn stx_replace_subtree(
    semtrex: &Tree,
    stx_root: NodeId,
    tree: &mut Tree,
    tree_root: NodeId,
    group_symbol: SemanticID,
    replacement: NodeId,
) {
    loop {
        let result = crate::matcher::t_matchr(semtrex, stx_root, tree, tree_root);
        let Some(result) = result else { break };

        let Some(group) = find_group(&result, group_symbol) else { break };

        let Some(matched_node) = get_matched_node(tree, tree_root, group) else { break };

        // Deep clone the replacement subtree
        let cloned = tree.clone_subtree(replacement);

        // Replace matched node with clone: adopt clone's symbol, surface, children
        let clone_sym = tree.symbol(cloned);
        let clone_surface = tree.surface(cloned).clone();
        tree.morph(matched_node, clone_sym, clone_surface);

        // Remove old children
        while tree.children(matched_node) > 0 {
            tree.free(tree.child(matched_node, 1));
        }
        // Reparent clone's children to matched_node
        while tree.children(cloned) > 0 {
            let child = tree.detach(cloned, 1);
            tree.reparent(child, matched_node);
        }
        tree.free(cloned);
    }
}

/// Convert match results into a `SEMANTIC_MAP` tree for use in template filling.
///
/// For each captured group in `result`, creates a `SEMANTIC_LINK` containing
/// a `USAGE` (the group's symbol) and a `REPLACEMENT_VALUE` (a clone of the
/// matched node from `match_tree`).
///
/// Structure:
/// ```text
/// (SEMANTIC_MAP
///   (SEMANTIC_LINK (USAGE:sym1) (REPLACEMENT_VALUE cloned_node1))
///   (SEMANTIC_LINK (USAGE:sym2) (REPLACEMENT_VALUE cloned_node2))
///   ...)
/// ```
///
/// Maps from `_stx_results2sem_map` (semtrex.c:2029).
pub fn results_to_sem_map(
    match_tree: &mut Tree,
    match_root: NodeId,
    result: &MatchResult,
) -> NodeId {
    let sem_map = match_tree.new_root(SEMANTIC_MAP);
    for group in &result.groups {
        r2fi_recursive(match_tree, match_root, group, sem_map);
    }
    sem_map
}

/// Recursive helper: convert one MatchGroup into SEMANTIC_LINK entries.
///
/// Maps from `__stx_r2fi` (semtrex.c:1976).
fn r2fi_recursive(
    tree: &mut Tree,
    match_root: NodeId,
    group: &MatchGroup,
    sem_map: NodeId,
) {
    let link = tree.new_child(sem_map, SEMANTIC_LINK);
    tree.new_symbol(link, USAGE, group.symbol);

    let repl = tree.new_child(link, REPLACEMENT_VALUE);

    // Clone the matched node from the match tree
    if let Some(matched_node) = get_matched_node(tree, match_root, group) {
        let cloned = tree.clone_subtree(matched_node);
        // Reparent the cloned node under REPLACEMENT_VALUE
        tree.reparent(cloned, repl);
    }

    // Recurse for child groups
    for child_group in &group.children {
        r2fi_recursive(tree, match_root, child_group, sem_map);
    }
}
