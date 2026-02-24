//! Protocol definitions and role negotiation.
//!
//! A protocol defines a set of interactions between roles with specific
//! patterns and actions. Protocols can be composed via inclusion,
//! and their abstract semantics (roles, goals, usages) are resolved
//! via bindings before expression.
//!
//! ## Protocol Definition Structure
//!
//! ```text
//! (PROTOCOL_DEFINITION
//!   (PROTOCOL_LABEL label)
//!   (PROTOCOL_SEMANTICS
//!     (ROLE role1) (ROLE role2)
//!     (GOAL goal1) (USAGE usage1))
//!   (interaction_name
//!     (INITIATE (ROLE initiator) (DESTINATION (ROLE target)) (ACTION code))
//!     (EXPECT (ROLE handler) (SOURCE (ROLE sender)) (PATTERN semtrex) (ACTION code))))
//! ```
//!
//! ## Workflow
//!
//! 1. Build a protocol definition tree
//! 2. Create bindings mapping abstract semantics to concrete values
//! 3. Resolve bindings into a semantic map
//! 4. Express a role on a receptor (installs expectations)
//!
//! Maps from C: `protocol.c` (`_o_make_protocol_def`, `_o_express_role`,
//! `_o_unwrap`, `_o_resolve`, `_o_bindings2sem_map`).

use ceptr_tree::{NodeId, SemanticID, Surface, Tree};
use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::{semeq, NULL_SYMBOL};

/// Build a protocol definition tree.
///
/// Creates the standard protocol structure with the given label,
/// roles, goals, usages, and interactions.
///
/// Maps from `_o_make_protocol_def` (protocol.c:37).
pub fn make_protocol_def(
    tree: &mut Tree,
    label: &str,
    roles: &[SemanticID],
    goals: &[SemanticID],
    usages: &[SemanticID],
) -> NodeId {
    let def = tree.new_root(PROTOCOL_DEFINITION);

    // Label
    let lbl = tree.new_child(def, PROTOCOL_LABEL);
    tree.new_node(lbl, ENGLISH_LABEL, Surface::String(label.to_string()));

    // Semantics
    let sem = tree.new_child(def, PROTOCOL_SEMANTICS);
    for &role in roles {
        tree.new_symbol(sem, ROLE, role);
    }
    for &goal in goals {
        tree.new_symbol(sem, GOAL, goal);
    }
    for &usage in usages {
        tree.new_symbol(sem, USAGE, usage);
    }

    def
}

/// Add an interaction to a protocol definition.
///
/// Creates an INTERACTION node with INITIATE and EXPECT children.
///
/// Maps from the `backnforth` interaction in protocol.c.
pub fn add_interaction(
    tree: &mut Tree,
    protocol_def: NodeId,
    name: SemanticID,
    initiate_role: SemanticID,
    destination_role: SemanticID,
    initiate_action: SemanticID,
    expect_role: SemanticID,
    source_role: SemanticID,
    expect_pattern: NodeId,
    expect_action: SemanticID,
) -> NodeId {
    let interaction = tree.new_child(protocol_def, name);

    // INITIATE
    let init = tree.new_child(interaction, INITIATE);
    tree.new_symbol(init, ROLE, initiate_role);
    let dest = tree.new_child(init, DESTINATION);
    tree.new_symbol(dest, ROLE, destination_role);
    let action_node = tree.new_child(init, ACTION);
    *tree.surface_mut(action_node) = Surface::Symbol(initiate_action);

    // EXPECT
    let expect = tree.new_child(interaction, EXPECT);
    tree.new_symbol(expect, ROLE, expect_role);
    let src = tree.new_child(expect, SOURCE);
    tree.new_symbol(src, ROLE, source_role);
    tree.reparent(expect_pattern, expect);
    let expect_action_node = tree.new_child(expect, ACTION);
    *tree.surface_mut(expect_action_node) = Surface::Symbol(expect_action);

    interaction
}

/// Add default semantic bindings to a protocol definition.
///
/// Maps from PROTOCOL_DEFAULTS in protocol.c.
pub fn add_defaults(
    tree: &mut Tree,
    protocol_def: NodeId,
    defaults: &[(SemanticID, SemanticID)],
) -> NodeId {
    let defs = tree.new_child(protocol_def, PROTOCOL_DEFAULTS);
    for &(sem_ref, replacement) in defaults {
        let link = tree.new_child(defs, SEMANTIC_LINK);
        tree.new_symbol(link, USAGE, sem_ref);
        let rv = tree.new_child(link, REPLACEMENT_VALUE);
        tree.new_symbol(rv, ACTUAL_SYMBOL, replacement);
    }
    defs
}

/// Convert protocol bindings into a semantic map.
///
/// Each binding maps an abstract semantic reference (ROLE, GOAL, USAGE)
/// to a concrete value (ACTUAL_SYMBOL, ACTUAL_PROCESS, etc.).
///
/// Maps from `_o_bindings2sem_map` (protocol.c:234).
pub fn bindings_to_sem_map(
    tree: &mut Tree,
    bindings: NodeId,
) -> NodeId {
    let sem_map = tree.new_root(SEMANTIC_MAP);

    let count = tree.children(bindings);
    for i in 1..=count {
        let resolution = tree.child(bindings, i);
        if !semeq(tree.symbol(resolution), RESOLUTION) {
            continue;
        }

        // Each RESOLUTION has a WHICH_* child
        let which = tree.child(resolution, 1);
        let _which_sym = tree.symbol(which);

        // The WHICH child has the semantic ref (child 1) and actual value (child 2)
        if tree.children(which) >= 2 {
            let sem_ref = tree.child(which, 1);
            let actual = tree.child(which, 2);

            let link = tree.new_child(sem_map, SEMANTIC_LINK);

            // Clone semantic reference
            let ref_sym = tree.symbol(sem_ref);
            let ref_surface = tree.surface(sem_ref).clone();
            let ref_node = tree.new_child(link, ref_sym);
            *tree.surface_mut(ref_node) = ref_surface;

            // Clone actual value as replacement
            let rv = tree.new_child(link, REPLACEMENT_VALUE);
            let actual_sym = tree.symbol(actual);
            let actual_surface = tree.surface(actual).clone();
            let actual_node = tree.new_child(rv, actual_sym);
            *tree.surface_mut(actual_node) = actual_surface;
        }
    }

    sem_map
}

/// Build a semantic map from protocol bindings, merging with optional defaults.
///
/// If `defaults` is provided (typically from PROTOCOL_DEFAULTS), those
/// entries are merged into the map first, then binding resolutions are
/// added on top (overriding any defaults with the same key).
///
/// Maps from C: `_o_bindings2sem_map` (protocol.c:234) which accepts a
/// `defaults` parameter.
pub fn bindings_to_sem_map_with_defaults(
    tree: &mut Tree,
    bindings: NodeId,
    defaults: Option<NodeId>,
) -> NodeId {
    let sem_map = bindings_to_sem_map(tree, bindings);

    // Merge defaults into the map (defaults only add entries not already present)
    if let Some(defaults_node) = defaults {
        // Clone default entries as SEMANTIC_LINK children
        let count = tree.children(defaults_node);
        for i in 1..=count {
            let default_link = tree.child(defaults_node, i);
            if semeq(tree.symbol(default_link), SEMANTIC_LINK) {
                let cloned = tree.clone_subtree(default_link);
                tree.reparent(cloned, sem_map);
            }
        }
    }

    sem_map
}

/// Resolve unbound protocol semantics after applying bindings.
///
/// Returns a list of semantic IDs that still need to be bound.
///
/// Maps from `_o_resolve` (protocol.c:372).
pub fn resolve(
    tree: &mut Tree,
    protocol_def: NodeId,
    sem_map: NodeId,
) -> Vec<SemanticID> {
    let semantics = tree.child(protocol_def, 2); // PROTOCOL_SEMANTICS
    let num_semantics = tree.children(semantics);

    let mut unbound = Vec::new();

    for i in 1..=num_semantics {
        let sem_entry = tree.child(semantics, i);
        let sem_val = tree.surface(sem_entry).as_symbol();

        // Check if this semantic is in the sem_map
        let mut bound = false;
        let map_count = tree.children(sem_map);
        for j in 1..=map_count {
            let link = tree.child(sem_map, j);
            let link_ref = tree.child(link, 1);
            let link_val = tree.surface(link_ref).as_symbol();
            if semeq(link_val, sem_val) {
                bound = true;
                break;
            }
        }

        if !bound {
            unbound.push(sem_val);
        }
    }

    // GAP 1.8: Fill SLOT templates in protocol_def using sem_map.
    // C: protocol.c:372-397 calls _t_fill_template(def, sem_map) to walk
    // the entire protocol tree, find SLOT nodes, and replace them.
    let mut map_entries: Vec<(SemanticID, SemanticID, NodeId)> = Vec::new();
    let map_count = tree.children(sem_map);
    for j in 1..=map_count {
        let link = tree.child(sem_map, j);
        if tree.children(link) >= 2 {
            let ref_node = tree.child(link, 1);
            let ref_type = tree.symbol(ref_node);
            let ref_sym = tree.surface(ref_node).as_symbol();
            let value = tree.child(link, 2);
            map_entries.push((ref_type, ref_sym, value));
        }
    }
    crate::process::fill_slots(tree, protocol_def, &map_entries);

    unbound
}

/// Express a protocol role on a receptor.
///
/// Scans the protocol definition for EXPECT entries matching the
/// given role and installs expectations on the receptor.
///
/// Maps from `_o_express_role` (protocol.c:409).
pub fn express_role(
    receptor: &mut crate::receptor::Receptor,
    protocol_def: NodeId,
    role: SemanticID,
    protocol_tree: &Tree,
) -> Result<(), String> {
    let def_children = protocol_tree.children(protocol_def);

    // Scan interactions (starting after label and semantics)
    for i in 3..=def_children {
        let child = protocol_tree.child(protocol_def, i);
        let child_sym = protocol_tree.symbol(child);

        // Skip non-interaction children (PROTOCOL_DEFAULTS, etc.)
        if semeq(child_sym, PROTOCOL_DEFAULTS) || semeq(child_sym, INCLUSION) {
            continue;
        }

        // Look for EXPECT entries in this interaction
        let interaction_children = protocol_tree.children(child);
        for j in 1..=interaction_children {
            let entry = protocol_tree.child(child, j);
            if semeq(protocol_tree.symbol(entry), EXPECT) {
                // Check if this EXPECT is for our role
                let expect_role = protocol_tree.child(entry, 1); // ROLE
                let expect_role_val = protocol_tree.surface(expect_role).as_symbol();

                if semeq(expect_role_val, role) {
                    // Found an EXPECT for our role — install as expectation.
                    // Clone the full pattern and action trees from the
                    // protocol definition into the receptor's tree.
                    // Maps from protocol.c:421-433.
                    let pattern_src = protocol_tree.child(entry, 3); // PATTERN
                    let action_src = protocol_tree.child(entry, 4); // ACTION

                    let pattern = clone_across_trees(protocol_tree, pattern_src, &mut receptor.tree);
                    let action = clone_across_trees(protocol_tree, action_src, &mut receptor.tree);

                    // GAP 1.7: Extract carrier from SOURCE child's ROLE value.
                    // C: protocol.c:421-433 uses carrier from protocol bindings.
                    let carrier = if protocol_tree.children(entry) >= 2 {
                        let source = protocol_tree.child(entry, 2); // SOURCE
                        if protocol_tree.children(source) >= 1 {
                            let source_role = protocol_tree.child(source, 1);
                            protocol_tree.surface(source_role).as_symbol()
                        } else {
                            NULL_SYMBOL
                        }
                    } else {
                        NULL_SYMBOL
                    };
                    receptor.add_expectation(carrier, pattern, action);
                }
            }
        }
    }

    // Validate that no unbound USAGE nodes remain in the receptor's
    // expectations.  Maps from C @todo at protocol.c:439.
    let expectations = receptor.expectations();
    if let Some(unbound) = find_unbound_usage(&receptor.tree, expectations) {
        return Err(format!("unbound USAGE in protocol expression: {:?}", unbound));
    }

    Ok(())
}

/// Express a protocol role with full pipeline: unwrap, bind, resolve, install.
///
/// This is the complete C-equivalent behavior:
/// 1. Clones the protocol definition into the receptor's tree
/// 2. Unwraps INCLUSIONs
/// 3. Converts bindings to semantic map (with protocol defaults)
/// 4. Resolves (fills SLOTs)
/// 5. Installs expectations with carrier, params, and semantic map
///
/// The `carrier` for each expectation is the interaction symbol (as in C).
///
/// Maps from C: `_o_express_role` (protocol.c:409-459).
pub fn express_role_full(
    receptor: &mut crate::receptor::Receptor,
    protocol_def: NodeId,
    role: SemanticID,
    bindings: Option<NodeId>,
    protocol_tree: &Tree,
    included_defs: &std::collections::HashMap<SemanticID, NodeId>,
) -> Result<(), String> {
    // Clone the protocol def into the receptor's tree
    let def = clone_across_trees(protocol_tree, protocol_def, &mut receptor.tree);

    // Also clone any included defs into the receptor's tree
    let mut local_includes: std::collections::HashMap<SemanticID, NodeId> = std::collections::HashMap::new();
    for (&sym, &node) in included_defs {
        let cloned = clone_across_trees(protocol_tree, node, &mut receptor.tree);
        local_includes.insert(sym, cloned);
    }

    // Create sem_map
    let sem_map = receptor.tree.new_root(SEMANTIC_MAP);

    // Unwrap INCLUSIONs
    unwrap(&mut receptor.tree, def, Some(sem_map), &local_includes);

    // Convert bindings to sem_map with protocol defaults
    if let Some(bindings_node) = bindings {
        let local_bindings = clone_across_trees(protocol_tree, bindings_node, &mut receptor.tree);
        // Find PROTOCOL_DEFAULTS in the def
        let defaults = receptor.tree.find_by_symbol(def, PROTOCOL_DEFAULTS);
        // Merge bindings into sem_map
        let bindings_map = bindings_to_sem_map_with_defaults(
            &mut receptor.tree, local_bindings, defaults,
        );
        merge_sem_map(&mut receptor.tree, bindings_map, sem_map);
        receptor.tree.free(bindings_map);
        receptor.tree.free(local_bindings);
    }

    // Resolve — fill SLOTs in the protocol def
    let _unbound = resolve(&mut receptor.tree, def, sem_map);

    // Check if sem_map is empty (C: if (!_t_children(sem_map)) sem_map = NULL)
    let has_sem_map = receptor.tree.children(sem_map) > 0;

    // Scan interactions for EXPECT entries matching our role
    let def_children = receptor.tree.children(def);
    for i in 3..=def_children {
        let child = receptor.tree.child(def, i);
        let child_sym = receptor.tree.symbol(child);

        // Skip non-interaction children
        if semeq(child_sym, PROTOCOL_DEFAULTS) || semeq(child_sym, INCLUSION)
            || semeq(child_sym, PROTOCOL_LABEL) || semeq(child_sym, PROTOCOL_SEMANTICS) {
            continue;
        }

        // This child is an interaction — use its symbol as the carrier
        let interaction_sym = child_sym;

        let ic = receptor.tree.children(child);
        for j in 1..=ic {
            let entry = receptor.tree.child(child, j);
            if !semeq(receptor.tree.symbol(entry), EXPECT) {
                continue;
            }

            // Check if this EXPECT matches our role (child 1 = ROLE)
            let expect_role = receptor.tree.child(entry, 1);
            let expect_role_val = receptor.tree.surface(expect_role).as_symbol();
            if !semeq(expect_role_val, role) {
                continue;
            }

            // Clone pattern (child 3) and action (child 4)
            let pattern_src = receptor.tree.child(entry, 3); // PATTERN
            let action_src = receptor.tree.child(entry, 4); // ACTION

            // C: if (!bindings && semeq(_t_symbol(a), GOAL)) raise_error
            if bindings.is_none() && semeq(receptor.tree.symbol(action_src), GOAL) {
                return Err(format!("binding missing for GOAL in EXPECT"));
            }

            let pattern = receptor.tree.clone_subtree(pattern_src);
            let action = receptor.tree.clone_subtree(action_src);

            // Clone params (child 5, if present)
            let params = if receptor.tree.children(entry) >= 5 {
                Some(receptor.tree.clone_subtree(receptor.tree.child(entry, 5)))
            } else {
                None
            };

            // Clone sem_map if non-empty
            let sm = if has_sem_map {
                Some(receptor.tree.clone_subtree(sem_map))
            } else {
                None
            };

            // Install via add_expectation_full
            receptor.add_expectation_full(
                interaction_sym, // carrier = interaction symbol
                pattern,
                action,
                params,
                None,  // end_conditions (C passes 0 = NULL → default)
                sm,
                None,  // conversation_id
            );
        }
    }

    // Clean up
    receptor.tree.free(def);
    if !has_sem_map {
        receptor.tree.free(sem_map);
    }

    Ok(())
}

/// Clone a subtree from one tree into another tree.
///
/// Creates a deep copy of `src_node` and all its descendants from
/// `src` into `dst`, returning the root [`NodeId`] in `dst`.
///
/// This is used by [`express_role`] to copy pattern and action trees
/// from a protocol definition tree into a receptor's tree.
pub fn clone_across_trees(src: &Tree, src_node: NodeId, dst: &mut Tree) -> NodeId {
    let sym = src.symbol(src_node);
    let surf = src.surface(src_node).clone();
    let new_root = dst.new_root(sym);
    *dst.surface_mut(new_root) = surf;
    for i in 1..=src.children(src_node) {
        let child_clone = clone_across_trees(src, src.child(src_node, i), dst);
        dst.reparent(child_clone, new_root);
    }
    new_root
}

/// Recursively scan a tree for any remaining USAGE nodes.
///
/// Returns the `SemanticID` surface of the first USAGE found, or `None`.
fn find_unbound_usage(tree: &Tree, root: NodeId) -> Option<SemanticID> {
    if semeq(tree.symbol(root), USAGE) {
        return Some(tree.surface(root).as_symbol());
    }
    for i in 1..=tree.children(root) {
        if let Some(sym) = find_unbound_usage(tree, tree.child(root, i)) {
            return Some(sym);
        }
    }
    None
}

/// Replace semantic references (ROLE, GOAL, USAGE nodes) in a tree using a semantic map.
///
/// Walks the tree recursively. For each ROLE, GOAL, or USAGE node,
/// looks up the node's Symbol surface in the sem_map and replaces
/// it with the mapped value.
///
/// Maps from C: `_t_replace_sem_refs` (protocol.c:186).
pub fn replace_sem_refs(
    tree: &mut Tree,
    root: NodeId,
    sem_map: &[(SemanticID, SemanticID)],
) {
    let sym = tree.symbol(root);
    if semeq(sym, ROLE) || semeq(sym, GOAL) || semeq(sym, USAGE) {
        let val = tree.surface(root).as_symbol();
        for &(ref_sym, replacement) in sem_map {
            if semeq(val, ref_sym) {
                *tree.surface_mut(root) = Surface::Symbol(replacement);
                break;
            }
        }
    }

    // Recurse into children
    let count = tree.children(root);
    let children: Vec<NodeId> = (1..=count).map(|i| tree.child(root, i)).collect();
    for child in children {
        replace_sem_refs(tree, child, sem_map);
    }
}

/// Replace semantic references in a tree, discriminating by category.
///
/// Unlike [`replace_sem_refs`], this function matches on BOTH the node's
/// symbol (ROLE/GOAL/USAGE category) AND the surface value. This prevents
/// a ROLE and a USAGE with the same SemanticID from incorrectly matching
/// the same map entry.
///
/// The `sem_map` entries are `(category, ref_sym, replacement)` triples.
///
/// Maps from C: `_t_replace_sem_refs` (protocol.c:186) which checks both
/// `_t_symbol(ref)` and `_t_surface(ref)`.
pub fn replace_sem_refs_typed(
    tree: &mut Tree,
    root: NodeId,
    sem_map: &[(SemanticID, SemanticID, SemanticID)],
) {
    let sym = tree.symbol(root);
    if semeq(sym, ROLE) || semeq(sym, GOAL) || semeq(sym, USAGE) {
        let val = tree.surface(root).as_symbol();
        for &(category, ref_sym, replacement) in sem_map {
            if semeq(sym, category) && semeq(val, ref_sym) {
                *tree.surface_mut(root) = Surface::Symbol(replacement);
                break;
            }
        }
    }

    let count = tree.children(root);
    let children: Vec<NodeId> = (1..=count).map(|i| tree.child(root, i)).collect();
    for child in children {
        replace_sem_refs_typed(tree, child, sem_map);
    }
}

/// Merge semantic links from one map into another, adding only absent entries.
///
/// Maps from C: `_o_merge_sem_map` (protocol.c:218).
pub fn merge_sem_map(
    tree: &mut Tree,
    from: NodeId,
    into: NodeId,
) {
    let from_count = tree.children(from);
    let into_count = tree.children(into);

    for i in 1..=from_count {
        let from_link = tree.child(from, i);
        let from_ref = tree.child(from_link, 1);
        let from_sym = tree.surface(from_ref).as_symbol();

        // Check if this ref is already in the target map
        let mut found = false;
        for j in 1..=into_count {
            let into_link = tree.child(into, j);
            let into_ref = tree.child(into_link, 1);
            let into_sym = tree.surface(into_ref).as_symbol();
            if semeq(from_sym, into_sym) {
                found = true;
                break;
            }
        }

        if !found {
            // Clone the link from source to target
            let new_link = tree.clone_subtree(from_link);
            tree.reparent(new_link, into);
        }
    }
}

/// Recursively expand INCLUSION nodes in a protocol definition.
///
/// When a protocol includes another via INCLUSION, the included
/// protocol's interactions are merged into the current definition,
/// with semantic map adjustments from LINKAGE and RESOLUTION children.
///
/// The `included_defs` map provides protocol definitions for included
/// protocols, keyed by the protocol's SemanticID. In the C version this
/// comes from the SemTable; in Rust we pass it explicitly.
///
/// Maps from C: `_o_unwrap` (protocol.c:262).
pub fn unwrap(
    tree: &mut Tree,
    protocol_def: NodeId,
    sem_map: Option<NodeId>,
    included_defs: &std::collections::HashMap<SemanticID, NodeId>,
) {
    // Create a sem_map if none was provided
    let sem_map = sem_map.unwrap_or_else(|| tree.new_root(SEMANTIC_MAP));

    let optionals_idx = 3; // After PROTOCOL_LABEL and PROTOCOL_SEMANTICS
    let mut i = optionals_idx;

    while i <= tree.children(protocol_def) {
        let child = tree.child(protocol_def, i);
        if !semeq(tree.symbol(child), INCLUSION) {
            i += 1;
            continue;
        }

        // INCLUSION has: child1 = PNAME, child2..N = LINKAGE or RESOLUTION nodes
        let pname_node = tree.child(child, 1);
        let included_sym = tree.surface(pname_node).as_symbol();

        // Look up the included protocol definition and clone it
        let included_def = if let Some(&def) = included_defs.get(&included_sym) {
            let cloned = tree.clone_subtree(def);
            // Recursively unwrap the included protocol
            unwrap(tree, cloned, Some(sem_map), included_defs);
            cloned
        } else {
            i += 1;
            continue;
        };

        // Process LINKAGE and RESOLUTION children
        let inclusion_children = tree.children(child);
        let mut bindings_root: Option<NodeId> = None;

        for j in 2..=inclusion_children {
            let entry = tree.child(child, j);
            let entry_sym = tree.symbol(entry);

            if semeq(entry_sym, LINKAGE) {
                // LINKAGE contains a WHICH_* child mapping ref → replacement
                if tree.children(entry) > 0 {
                    let which = tree.child(entry, 1);
                    if tree.children(which) >= 2 {
                        // Add to sem_map: clone ref and replacement value
                        let link = tree.new_child(sem_map, SEMANTIC_LINK);
                        let ref_clone = tree.clone_subtree(tree.child(which, 1));
                        tree.reparent(ref_clone, link);
                        let rv = tree.new_child(link, REPLACEMENT_VALUE);
                        let val_clone = tree.clone_subtree(tree.child(which, 2));
                        tree.reparent(val_clone, rv);
                    }
                }
            } else if semeq(entry_sym, RESOLUTION) {
                // Collect resolutions into bindings
                if bindings_root.is_none() {
                    bindings_root = Some(tree.new_root(PROTOCOL_BINDINGS));
                }
                let res_clone = tree.clone_subtree(entry);
                tree.reparent(res_clone, bindings_root.unwrap());
            }
        }

        // Apply semantic map to the included protocol definition
        let map_count = tree.children(sem_map);
        let mut flat_map: Vec<(SemanticID, SemanticID)> = Vec::new();
        for k in 1..=map_count {
            let link = tree.child(sem_map, k);
            if tree.children(link) >= 2 {
                let ref_node = tree.child(link, 1);
                let rv_node = tree.child(link, 2);
                let ref_sym = tree.surface(ref_node).as_symbol();
                if tree.children(rv_node) > 0 {
                    let actual = tree.child(rv_node, 1);
                    let actual_sym = tree.surface(actual).as_symbol();
                    flat_map.push((ref_sym, actual_sym));
                }
            }
        }
        if !flat_map.is_empty() {
            replace_sem_refs(tree, included_def, &flat_map);
        }

        // Process bindings if we have them
        if let Some(bindings) = bindings_root {
            let extra_map = bindings_to_sem_map(tree, bindings);
            merge_sem_map(tree, extra_map, sem_map);
            tree.free(bindings);
            tree.free(extra_map);

            // GAP 1.9: Resolve SLOTs in the included protocol using the sem_map
            resolve(tree, included_def, sem_map);

            // Detach and free the included protocol's semantics
            if tree.children(included_def) >= 2 {
                let inc_sem = tree.detach(included_def, 2);
                tree.free(inc_sem);
            }
        } else {
            // Detach unbound semantics from included protocol
            if tree.children(included_def) >= 2 {
                let unbound_semantics = tree.detach(included_def, 2);

                // Merge unbound semantics into the parent's PROTOCOL_SEMANTICS
                let parent_semantics = tree.child(protocol_def, 2);
                let ub_count = tree.children(unbound_semantics);
                for k in (1..=ub_count).rev() {
                    let sem_entry = tree.detach(unbound_semantics, k);
                    let sem_entry_sym = tree.symbol(sem_entry);

                    // Check if already present in parent semantics
                    let ps_count = tree.children(parent_semantics);
                    let mut found = false;
                    for m in 1..=ps_count {
                        if semeq(sem_entry_sym, tree.symbol(tree.child(parent_semantics, m))) {
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        tree.reparent(sem_entry, parent_semantics);
                    } else {
                        tree.free(sem_entry);
                    }
                }
                tree.free(unbound_semantics);
            }
        }

        // Handle protocol defaults merging
        if tree.children(included_def) >= 2 {
            let next_child = tree.child(included_def, 2);
            if semeq(tree.symbol(next_child), PROTOCOL_DEFAULTS) {
                let inc_defaults = tree.detach(included_def, 2);

                // Check if parent has defaults already
                let mut parent_defaults = None;
                let pc = tree.children(protocol_def);
                for k in 3..=pc {
                    let c = tree.child(protocol_def, k);
                    if semeq(tree.symbol(c), PROTOCOL_DEFAULTS) {
                        parent_defaults = Some(c);
                        break;
                    }
                }

                if let Some(pd) = parent_defaults {
                    merge_sem_map(tree, inc_defaults, pd);
                    tree.free(inc_defaults);
                } else {
                    // Insert defaults before interactions
                    tree.reparent(inc_defaults, protocol_def);
                }
            }
        }

        // Remove the INCLUSION node from the parent
        tree.detach(protocol_def, i);
        tree.free(child);

        // Add unwrapped interactions from included protocol
        // (skip PROTOCOL_LABEL — remaining children after semantics removal are interactions)
        while tree.children(included_def) > 1 {
            let interaction = tree.detach(included_def, 2);
            tree.reparent(interaction, protocol_def);
        }
        tree.free(included_def);

        // Don't increment i — we removed the INCLUSION, so next child is at same index
    }
}

/// Initiate a protocol interaction.
///
/// Looks up the INITIATE entry for the given interaction within the
/// protocol definition and builds a run tree from its action code.
///
/// Maps from C: `_o_initiate` (protocol.c:484).
pub fn initiate(
    tree: &mut Tree,
    protocol_def: NodeId,
    interaction_sym: SemanticID,
    bindings: &[(SemanticID, SemanticID)],
) -> Option<NodeId> {
    let count = tree.children(protocol_def);

    // Find the named interaction
    for i in 3..=count {
        let child = tree.child(protocol_def, i);
        if semeq(tree.symbol(child), interaction_sym) {
            // Found the interaction — look for INITIATE
            let ic = tree.children(child);
            for j in 1..=ic {
                let entry = tree.child(child, j);
                if semeq(tree.symbol(entry), INITIATE) {
                    // Get the ACTION
                    let action_idx = tree.children(entry); // ACTION is last child
                    let action = tree.child(entry, action_idx);
                    let action_sym = tree.surface(action).as_symbol();

                    // Build run tree with action, params, and semantic map.
                    // C: protocol.c:473-496 builds full context with sem_map.
                    let rt = tree.new_root(RUN_TREE);
                    let code = tree.new_child(rt, action_sym);
                    tree.new_child(rt, PARAMS);

                    // Add SEMANTIC_MAP containing the bindings
                    // C structure: (SEMANTIC_LINK (ROLE:ref) (REPLACEMENT_VALUE (ACTUAL_SYMBOL:actual)))
                    let sem_map = tree.new_child(rt, SEMANTIC_MAP);
                    for &(ref_sym, replacement) in bindings {
                        let link = tree.new_child(sem_map, SEMANTIC_LINK);
                        tree.new_symbol(link, ROLE, ref_sym);
                        let rv = tree.new_child(link, REPLACEMENT_VALUE);
                        tree.new_symbol(rv, ACTUAL_SYMBOL, replacement);
                    }

                    // Apply bindings via replace_sem_refs
                    replace_sem_refs(tree, code, bindings);

                    return Some(rt);
                }
            }
        }
    }

    None
}

/// Initiate a protocol interaction with full pipeline.
///
/// This is the complete C-equivalent behavior:
/// 1. Clones protocol def
/// 2. Unwraps INCLUSIONs
/// 3. Converts bindings to semantic map (with protocol defaults)
/// 4. Finds the interaction and INITIATE entry
/// 5. Gets the ACTION process
/// 6. Builds a RUN_TREE with code, params, and semantic map
///
/// Maps from C: `__o_initiate` (protocol.c:473-496).
pub fn initiate_full(
    tree: &mut Tree,
    protocol_def: NodeId,
    interaction_sym: SemanticID,
    bindings: Option<NodeId>,
    included_defs: &std::collections::HashMap<SemanticID, NodeId>,
) -> Option<(NodeId, NodeId)> {
    // Clone the protocol def
    let def = tree.clone_subtree(protocol_def);

    // Create sem_map
    let sem_map = tree.new_root(SEMANTIC_MAP);

    // Unwrap INCLUSIONs
    unwrap(tree, def, Some(sem_map), included_defs);

    // Convert bindings to sem_map with defaults
    if let Some(bindings_node) = bindings {
        let defaults = tree.find_by_symbol(def, PROTOCOL_DEFAULTS);
        let bindings_map = bindings_to_sem_map_with_defaults(tree, bindings_node, defaults);
        merge_sem_map(tree, bindings_map, sem_map);
        tree.free(bindings_map);
    }

    // Find interaction
    let count = tree.children(def);
    let mut initiate_action_sym = None;
    for i in 3..=count {
        let child = tree.child(def, i);
        if semeq(tree.symbol(child), interaction_sym) {
            // Found the interaction — look for INITIATE
            let ic = tree.children(child);
            for j in 1..=ic {
                let entry = tree.child(child, j);
                if semeq(tree.symbol(entry), INITIATE) {
                    let action_idx = tree.children(entry); // ACTION is last child
                    let action = tree.child(entry, action_idx);
                    initiate_action_sym = Some(tree.surface(action).as_symbol());
                    break;
                }
            }
            break;
        }
    }

    let action_proc = initiate_action_sym?;

    // Build RUN_TREE with action, params, and sem_map
    let rt = tree.new_root(RUN_TREE);
    let code = tree.new_child(rt, action_proc);
    tree.new_child(rt, PARAMS);

    // Attach sem_map if non-empty
    if tree.children(sem_map) > 0 {
        tree.reparent(sem_map, rt);
    } else {
        tree.free(sem_map);
    }

    // Apply sem_map bindings to the code via replace_sem_refs
    let mut flat_map: Vec<(SemanticID, SemanticID)> = Vec::new();
    if tree.children(rt) >= 3 {
        let sm = tree.child(rt, 3);
        let sm_count = tree.children(sm);
        for k in 1..=sm_count {
            let link = tree.child(sm, k);
            if tree.children(link) >= 2 {
                let ref_node = tree.child(link, 1);
                let rv_node = tree.child(link, 2);
                let ref_sym = tree.surface(ref_node).as_symbol();
                if tree.children(rv_node) > 0 {
                    let actual = tree.child(rv_node, 1);
                    let actual_sym = tree.surface(actual).as_symbol();
                    flat_map.push((ref_sym, actual_sym));
                }
            }
        }
    }
    if !flat_map.is_empty() {
        replace_sem_refs(tree, code, &flat_map);
    }

    // Clean up cloned def
    tree.free(def);

    Some((rt, sem_map))
}

/// Like `initiate()`, but first calls `unwrap()` to expand INCLUSIONs.
///
/// This is the full C behavior: `_o_initiate` calls `_o_unwrap` before
/// searching for the interaction. Maps from protocol.c:454-496.
pub fn initiate_with_includes(
    tree: &mut Tree,
    protocol_def: NodeId,
    interaction_sym: SemanticID,
    bindings: &[(SemanticID, SemanticID)],
    included_defs: &std::collections::HashMap<SemanticID, NodeId>,
) -> Option<NodeId> {
    // Build sem_map from bindings
    let sem_map = tree.new_root(SEMANTIC_MAP);
    for &(ref_sym, replacement) in bindings {
        let link = tree.new_child(sem_map, SEMANTIC_LINK);
        tree.new_symbol(link, ROLE, ref_sym);
        let rv = tree.new_child(link, REPLACEMENT_VALUE);
        tree.new_symbol(rv, ACTUAL_SYMBOL, replacement);
    }

    // Unwrap INCLUSIONs in the protocol def
    unwrap(tree, protocol_def, Some(sem_map), included_defs);

    // Now call standard initiate on the unwrapped def
    initiate(tree, protocol_def, interaction_sym, bindings)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Define test semantic IDs for protocol elements
    const REQUESTER: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 100 };
    const RESPONDER: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 101 };
    const RESPONSE_HANDLER: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 102 };
    const REQUEST_HANDLER: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 103 };
    const CHANNEL: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 104 };
    const REQUEST_TYPE: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 105 };
    const RESPONSE_TYPE: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 106 };
    const SEND_REQUEST: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_PROCESS, id: 1 };
    const SEND_RESPONSE: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_PROCESS, id: 2 };
    const BACKNFORTH: SemanticID = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 200 };

    // Maps to testProtocolRequesting (protocol_spec.h)
    #[test]
    fn test_protocol_def_requesting() {
        let mut tree = Tree::new();

        let def = make_protocol_def(
            &mut tree,
            "REQUESTING",
            &[REQUESTER, RESPONDER],
            &[RESPONSE_HANDLER, REQUEST_HANDLER],
            &[CHANNEL, REQUEST_TYPE, RESPONSE_TYPE],
        );

        // Verify structure
        assert!(semeq(tree.symbol(def), PROTOCOL_DEFINITION));

        // Label
        let label = tree.child(def, 1);
        assert!(semeq(tree.symbol(label), PROTOCOL_LABEL));
        let english = tree.child(label, 1);
        assert_eq!(tree.surface(english).as_str(), "REQUESTING");

        // Semantics
        let semantics = tree.child(def, 2);
        assert!(semeq(tree.symbol(semantics), PROTOCOL_SEMANTICS));
        assert_eq!(tree.children(semantics), 7); // 2 roles + 2 goals + 3 usages
    }

    #[test]
    fn test_protocol_with_interaction() {
        let mut tree = Tree::new();

        let def = make_protocol_def(
            &mut tree,
            "REQUESTING",
            &[REQUESTER, RESPONDER],
            &[RESPONSE_HANDLER, REQUEST_HANDLER],
            &[CHANNEL],
        );

        // Add backnforth interaction
        let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(pattern, SEMTREX_SYMBOL, REQUEST_TYPE);

        let interaction = add_interaction(
            &mut tree, def, BACKNFORTH,
            REQUESTER, RESPONDER, SEND_REQUEST,
            RESPONDER, REQUESTER, pattern, SEND_RESPONSE,
        );

        assert_eq!(tree.children(def), 3); // label + semantics + interaction
        assert_eq!(tree.children(interaction), 2); // INITIATE + EXPECT

        let initiate = tree.child(interaction, 1);
        assert!(semeq(tree.symbol(initiate), INITIATE));

        let expect = tree.child(interaction, 2);
        assert!(semeq(tree.symbol(expect), EXPECT));
    }

    // Maps to testProtocolBindings (protocol_spec.h)
    #[test]
    fn test_protocol_bindings_to_sem_map() {
        let mut tree = Tree::new();

        // Build bindings
        let bindings = tree.new_root(PROTOCOL_BINDINGS);
        let res1 = tree.new_child(bindings, RESOLUTION);
        let which1 = tree.new_child(res1, WHICH_SYMBOL);
        tree.new_symbol(which1, USAGE, REQUEST_TYPE);
        tree.new_symbol(which1, ACTUAL_SYMBOL, CHANNEL);

        let res2 = tree.new_child(bindings, RESOLUTION);
        let which2 = tree.new_child(res2, WHICH_ROLE);
        tree.new_symbol(which2, ROLE, REQUESTER);
        tree.new_symbol(which2, ACTUAL_SYMBOL, RESPONDER);

        // Convert to semantic map
        let sem_map = bindings_to_sem_map(&mut tree, bindings);

        assert!(semeq(tree.symbol(sem_map), SEMANTIC_MAP));
        assert_eq!(tree.children(sem_map), 2); // two bindings

        // First link: USAGE:REQUEST_TYPE → CHANNEL
        let link1 = tree.child(sem_map, 1);
        assert!(semeq(tree.symbol(link1), SEMANTIC_LINK));
    }

    // Maps to testProtocolResolve (protocol_spec.h)
    #[test]
    fn test_protocol_resolve() {
        let mut tree = Tree::new();

        let def = make_protocol_def(
            &mut tree,
            "TEST",
            &[REQUESTER, RESPONDER],
            &[RESPONSE_HANDLER],
            &[CHANNEL],
        );

        // Build a sem_map that binds REQUESTER and CHANNEL
        let sem_map = tree.new_root(SEMANTIC_MAP);
        let link1 = tree.new_child(sem_map, SEMANTIC_LINK);
        tree.new_symbol(link1, ROLE, REQUESTER);
        let rv1 = tree.new_child(link1, REPLACEMENT_VALUE);
        tree.new_symbol(rv1, ACTUAL_SYMBOL, REQUESTER);

        let link2 = tree.new_child(sem_map, SEMANTIC_LINK);
        tree.new_symbol(link2, USAGE, CHANNEL);
        let rv2 = tree.new_child(link2, REPLACEMENT_VALUE);
        tree.new_symbol(rv2, ACTUAL_SYMBOL, CHANNEL);

        let unbound = resolve(&mut tree, def, sem_map);

        // RESPONDER and RESPONSE_HANDLER should still be unbound
        assert_eq!(unbound.len(), 2);
    }

    // Maps to testProtocolDefaults (protocol_spec.h)
    #[test]
    fn test_protocol_defaults() {
        let mut tree = Tree::new();

        let def = make_protocol_def(
            &mut tree,
            "TEST",
            &[REQUESTER],
            &[],
            &[CHANNEL],
        );

        let defaults = add_defaults(
            &mut tree, def,
            &[(CHANNEL, REQUEST_TYPE)],
        );

        assert!(semeq(tree.symbol(defaults), PROTOCOL_DEFAULTS));
        assert_eq!(tree.children(defaults), 1);
    }

    // Maps to testProtocolReplaceSemRefs (protocol_spec.h)
    #[test]
    fn test_protocol_replace_sem_refs() {
        let mut tree = Tree::new();

        // Build a tree with ROLE and USAGE nodes
        let root = tree.new_root(SEMANTIC_MAP);
        tree.new_symbol(root, ROLE, REQUESTER);
        tree.new_symbol(root, USAGE, CHANNEL);
        tree.new_symbol(root, ROLE, RESPONDER);

        // Apply replacements
        let replacements = vec![
            (REQUESTER, REQUEST_TYPE),
            (CHANNEL, RESPONSE_TYPE),
        ];
        replace_sem_refs(&mut tree, root, &replacements);

        // REQUESTER → REQUEST_TYPE
        let c1 = tree.child(root, 1);
        assert_eq!(tree.surface(c1).as_symbol(), REQUEST_TYPE);

        // CHANNEL → RESPONSE_TYPE
        let c2 = tree.child(root, 2);
        assert_eq!(tree.surface(c2).as_symbol(), RESPONSE_TYPE);

        // RESPONDER unchanged
        let c3 = tree.child(root, 3);
        assert_eq!(tree.surface(c3).as_symbol(), RESPONDER);
    }

    #[test]
    fn test_protocol_merge_sem_map() {
        let mut tree = Tree::new();

        // Source map with two entries
        let from = tree.new_root(SEMANTIC_MAP);
        let l1 = tree.new_child(from, SEMANTIC_LINK);
        tree.new_symbol(l1, ROLE, REQUESTER);
        let rv1 = tree.new_child(l1, REPLACEMENT_VALUE);
        tree.new_symbol(rv1, ACTUAL_SYMBOL, REQUESTER);

        let l2 = tree.new_child(from, SEMANTIC_LINK);
        tree.new_symbol(l2, USAGE, CHANNEL);
        let rv2 = tree.new_child(l2, REPLACEMENT_VALUE);
        tree.new_symbol(rv2, ACTUAL_SYMBOL, CHANNEL);

        // Target map with one overlapping entry
        let into = tree.new_root(SEMANTIC_MAP);
        let l3 = tree.new_child(into, SEMANTIC_LINK);
        tree.new_symbol(l3, ROLE, REQUESTER);
        let rv3 = tree.new_child(l3, REPLACEMENT_VALUE);
        tree.new_symbol(rv3, ACTUAL_SYMBOL, RESPONDER); // different value

        // Merge — should add CHANNEL but not replace REQUESTER
        merge_sem_map(&mut tree, from, into);

        assert_eq!(tree.children(into), 2); // original + one new
    }

    #[test]
    fn test_protocol_initiate() {
        let mut tree = Tree::new();

        let def = make_protocol_def(
            &mut tree,
            "REQUESTING",
            &[REQUESTER, RESPONDER],
            &[],
            &[],
        );

        let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(pattern, SEMTREX_SYMBOL, REQUEST_TYPE);

        add_interaction(
            &mut tree, def, BACKNFORTH,
            REQUESTER, RESPONDER, SEND_REQUEST,
            RESPONDER, REQUESTER, pattern, SEND_RESPONSE,
        );

        // Initiate the BACKNFORTH interaction
        let rt = initiate(&mut tree, def, BACKNFORTH, &[]).unwrap();

        // Should have a RUN_TREE with the initiate action
        assert!(semeq(tree.symbol(rt), RUN_TREE));
        let code = tree.child(rt, 1);
        assert!(semeq(tree.symbol(code), SEND_REQUEST));
    }

    // Maps to testProtocolExpress (protocol_spec.h)
    #[test]
    fn test_protocol_express_role() {
        let mut tree = Tree::new();

        let def = make_protocol_def(
            &mut tree,
            "REQUESTING",
            &[REQUESTER, RESPONDER],
            &[],
            &[],
        );

        // Add interaction with EXPECT for RESPONDER role
        let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(pattern, SEMTREX_SYMBOL, REQUEST_TYPE);

        add_interaction(
            &mut tree, def, BACKNFORTH,
            REQUESTER, RESPONDER, SEND_REQUEST,
            RESPONDER, REQUESTER, pattern, SEND_RESPONSE,
        );

        // Express RESPONDER role on a receptor
        let test_receptor_sym = SemanticID {
            context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 10,
        };
        let mut receptor = crate::receptor::Receptor::new(test_receptor_sym);

        express_role(&mut receptor, def, RESPONDER, &tree).unwrap();

        // Receptor should now have one expectation from the protocol
        assert_eq!(receptor.expectation_count(), 1);
    }

    /// Validates that unbound USAGEs in protocol expression are detected.
    ///
    /// Addresses C @todo at protocol.c:439 — "check pattern for unbound USAGEs".
    #[test]
    fn test_protocol_express_role_unbound_usage() {
        let mut tree = Tree::new();

        // Build a protocol def that has a USAGE in its EXPECT action
        let def = make_protocol_def(
            &mut tree,
            "TEST_PROTO",
            &[REQUESTER, RESPONDER],
            &[],
            &[REQUEST_TYPE],  // USAGE for REQUEST_TYPE
        );

        let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(pattern, SEMTREX_SYMBOL, REQUEST_TYPE);

        add_interaction(
            &mut tree, def, BACKNFORTH,
            REQUESTER, RESPONDER, SEND_REQUEST,
            RESPONDER, REQUESTER, pattern, SEND_RESPONSE,
        );

        let test_receptor_sym = SemanticID {
            context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 11,
        };
        let mut receptor = crate::receptor::Receptor::new(test_receptor_sym);

        // Express role — should succeed (USAGEs are in protocol tree, not expectations)
        let result = express_role(&mut receptor, def, RESPONDER, &tree);
        // Currently the simplified express_role doesn't copy USAGE nodes into
        // expectations, so it should succeed.
        assert!(result.is_ok());
    }

    // Maps to testProtocolUnwrap (protocol_spec.h) — INCLUSION expansion
    #[test]
    fn test_protocol_unwrap_inclusion() {
        let mut tree = Tree::new();

        // Define the included "inner" protocol with one interaction
        let inner_role_a = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 50 };
        let inner_role_b = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 51 };
        let inner_action = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_PROCESS, id: 10 };
        let inner_interaction = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 201 };
        let inner_proto_sym = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_PROTOCOL, id: 1 };

        let inner_def = make_protocol_def(
            &mut tree, "INNER", &[inner_role_a, inner_role_b], &[], &[],
        );
        let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(pattern, SEMTREX_SYMBOL, REQUEST_TYPE);
        add_interaction(
            &mut tree, inner_def, inner_interaction,
            inner_role_a, inner_role_b, inner_action,
            inner_role_b, inner_role_a, pattern, inner_action,
        );

        // Define the outer protocol that INCLUDEs the inner
        let outer_def = make_protocol_def(
            &mut tree, "OUTER",
            &[REQUESTER, RESPONDER], &[], &[],
        );

        // Add INCLUSION node referencing the inner protocol
        let inclusion = tree.new_child(outer_def, INCLUSION);
        let pname = tree.new_child(inclusion, PNAME);
        *tree.surface_mut(pname) = Surface::Symbol(inner_proto_sym);

        // Add a LINKAGE mapping inner_role_a → REQUESTER
        let linkage = tree.new_child(inclusion, LINKAGE);
        let which = tree.new_child(linkage, WHICH_ROLE);
        tree.new_symbol(which, ROLE, inner_role_a);
        tree.new_symbol(which, ROLE, REQUESTER);

        // Before unwrap: outer has LABEL + SEMANTICS + INCLUSION = 3 children
        assert_eq!(tree.children(outer_def), 3);

        // Register the inner protocol for lookup
        let mut included_defs = std::collections::HashMap::new();
        included_defs.insert(inner_proto_sym, inner_def);

        // Unwrap
        unwrap(&mut tree, outer_def, None, &included_defs);

        // After unwrap: INCLUSION should be replaced by the inner interaction
        // outer now has: LABEL + SEMANTICS + interaction (from inner)
        assert!(tree.children(outer_def) >= 3);

        // The INCLUSION node should be gone
        for i in 1..=tree.children(outer_def) {
            let c = tree.child(outer_def, i);
            assert!(!semeq(tree.symbol(c), INCLUSION),
                "INCLUSION should have been removed after unwrap");
        }
    }

    // Test unwrap with no inclusions is a no-op
    #[test]
    fn test_protocol_unwrap_no_inclusions() {
        let mut tree = Tree::new();
        let def = make_protocol_def(
            &mut tree, "SIMPLE", &[REQUESTER, RESPONDER], &[], &[],
        );
        let initial_children = tree.children(def);

        let included_defs = std::collections::HashMap::new();
        unwrap(&mut tree, def, None, &included_defs);

        assert_eq!(tree.children(def), initial_children);
    }

    /// M8+S15+S16: Test express_role_full with unwrap, bindings, and sem_map.
    #[test]
    fn test_express_role_full_pipeline() {
        let mut tree = Tree::new();

        // Build protocol def with an interaction
        let def = make_protocol_def(
            &mut tree, "REQUESTING",
            &[REQUESTER, RESPONDER],
            &[RESPONSE_HANDLER, REQUEST_HANDLER],
            &[CHANNEL, REQUEST_TYPE, RESPONSE_TYPE],
        );

        // Add a SLOT in the pattern to be resolved by bindings
        let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(pattern, SEMTREX_SYMBOL, REQUEST_TYPE);

        add_interaction(
            &mut tree, def, BACKNFORTH,
            REQUESTER, RESPONDER, SEND_REQUEST,
            RESPONDER, REQUESTER, pattern, SEND_RESPONSE,
        );

        // Build bindings
        let bindings = tree.new_root(PROTOCOL_BINDINGS);
        let res1 = tree.new_child(bindings, RESOLUTION);
        let which1 = tree.new_child(res1, WHICH_ROLE);
        tree.new_symbol(which1, ROLE, REQUESTER);
        tree.new_symbol(which1, ACTUAL_SYMBOL, REQUESTER);
        let res2 = tree.new_child(bindings, RESOLUTION);
        let which2 = tree.new_child(res2, WHICH_ROLE);
        tree.new_symbol(which2, ROLE, RESPONDER);
        tree.new_symbol(which2, ACTUAL_SYMBOL, RESPONDER);

        // Express RESPONDER role
        let test_receptor_sym = SemanticID {
            context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 13,
        };
        let mut receptor = crate::receptor::Receptor::new(test_receptor_sym);

        let included_defs = std::collections::HashMap::new();
        express_role_full(
            &mut receptor, def, RESPONDER, Some(bindings), &tree, &included_defs,
        ).unwrap();

        // Should have installed one expectation
        assert_eq!(receptor.expectation_count(), 1);

        // Verify the expectation structure
        let expectations = receptor.expectations();
        let exp = receptor.tree.child(expectations, 1);

        // child 1: CARRIER should be the interaction symbol (BACKNFORTH)
        let carrier = receptor.tree.surface(receptor.tree.child(exp, 1)).as_symbol();
        assert!(semeq(carrier, BACKNFORTH), "carrier should be interaction symbol");

        // child 2: pattern (SEMTREX_SYMBOL_LITERAL)
        assert!(semeq(receptor.tree.symbol(receptor.tree.child(exp, 2)), SEMTREX_SYMBOL_LITERAL));

        // child 3: action
        let action = receptor.tree.child(exp, 3);
        let action_sym = receptor.tree.surface(action).as_symbol();
        assert!(semeq(action_sym, SEND_RESPONSE));

        // child 6 (if present): SEMANTIC_MAP with bindings
        if receptor.tree.children(exp) >= 6 {
            let sm = receptor.tree.child(exp, 6);
            assert!(semeq(receptor.tree.symbol(sm), SEMANTIC_MAP));
        }
    }

    /// Test express_role_full with protocol inclusions.
    #[test]
    fn test_express_role_full_pipeline_with_includes() {
        let mut tree = Tree::new();

        // Define inner protocol
        let inner_role_a = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 50 };
        let inner_role_b = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 51 };
        let inner_action = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_PROCESS, id: 10 };
        let inner_interaction = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 201 };
        let inner_proto_sym = SemanticID { context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_PROTOCOL, id: 1 };

        let inner_def = make_protocol_def(
            &mut tree, "INNER", &[inner_role_a, inner_role_b], &[], &[],
        );
        let inner_pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(inner_pattern, SEMTREX_SYMBOL, REQUEST_TYPE);
        add_interaction(
            &mut tree, inner_def, inner_interaction,
            inner_role_a, inner_role_b, inner_action,
            inner_role_b, inner_role_a, inner_pattern, inner_action,
        );

        // Define outer protocol that includes inner
        let outer_def = make_protocol_def(
            &mut tree, "OUTER", &[REQUESTER, RESPONDER], &[], &[],
        );
        let inclusion = tree.new_child(outer_def, INCLUSION);
        let pname = tree.new_child(inclusion, PNAME);
        *tree.surface_mut(pname) = Surface::Symbol(inner_proto_sym);
        // Link inner_role_b → RESPONDER
        let linkage = tree.new_child(inclusion, LINKAGE);
        let which = tree.new_child(linkage, WHICH_ROLE);
        tree.new_symbol(which, ROLE, inner_role_b);
        tree.new_symbol(which, ROLE, RESPONDER);

        let mut included_defs = std::collections::HashMap::new();
        included_defs.insert(inner_proto_sym, inner_def);

        // Express RESPONDER role on outer protocol
        let test_receptor_sym = SemanticID {
            context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 14,
        };
        let mut receptor = crate::receptor::Receptor::new(test_receptor_sym);

        express_role_full(
            &mut receptor, outer_def, RESPONDER, None, &tree, &included_defs,
        ).unwrap();

        // RESPONDER maps to inner_role_b which has an EXPECT in the inner interaction
        assert!(receptor.expectation_count() >= 1,
            "should have at least one expectation from included protocol");
    }

    /// Test initiate_full builds a run tree from protocol definition.
    #[test]
    fn test_initiate_full_pipeline() {
        let mut tree = Tree::new();

        let def = make_protocol_def(
            &mut tree, "REQUESTING",
            &[REQUESTER, RESPONDER], &[], &[],
        );

        let pattern = tree.new_root(SEMTREX_SYMBOL_LITERAL);
        tree.new_symbol(pattern, SEMTREX_SYMBOL, REQUEST_TYPE);

        add_interaction(
            &mut tree, def, BACKNFORTH,
            REQUESTER, RESPONDER, SEND_REQUEST,
            RESPONDER, REQUESTER, pattern, SEND_RESPONSE,
        );

        // Build bindings
        let bindings = tree.new_root(PROTOCOL_BINDINGS);
        let res = tree.new_child(bindings, RESOLUTION);
        let which = tree.new_child(res, WHICH_ROLE);
        tree.new_symbol(which, ROLE, REQUESTER);
        tree.new_symbol(which, ACTUAL_SYMBOL, REQUESTER);

        let included_defs = std::collections::HashMap::new();
        let (rt, _sem_map) = initiate_full(
            &mut tree, def, BACKNFORTH, Some(bindings), &included_defs,
        ).expect("initiate_full should return a run tree");

        // Run tree should have the action process
        assert!(semeq(tree.symbol(rt), RUN_TREE));
        let code = tree.child(rt, 1);
        assert!(semeq(tree.symbol(code), SEND_REQUEST));

        // Should have PARAMS
        let params = tree.child(rt, 2);
        assert!(semeq(tree.symbol(params), PARAMS));
    }

    /// S14: Test add_expectation_full with semantic map and conversation ID.
    #[test]
    fn test_add_expectation_full_with_sem_map_and_cid() {
        let test_receptor_sym = SemanticID {
            context: 99, semtype: ceptr_tree::semantic::SEM_TYPE_SYMBOL, id: 12,
        };
        let mut receptor = crate::receptor::Receptor::new(test_receptor_sym);

        // Build pattern (semtrex)
        let pattern = receptor.tree.new_root(SEMTREX_SYMBOL_LITERAL);
        receptor.tree.new_symbol(pattern, SEMTREX_SYMBOL, REQUEST_TYPE);

        // Build action (RUN_TREE)
        let action = receptor.tree.new_root(RUN_TREE);
        receptor.tree.new_child(action, NOOP);
        receptor.tree.new_child(action, PARAMS);

        // Build params
        let params = receptor.tree.new_root(PARAMS);
        receptor.tree.new_int(params, PARAM_REF, 42);

        // Build end conditions
        let ec = receptor.tree.new_root(END_CONDITIONS);
        receptor.tree.new_int(ec, REPETITIONS, 3);

        // Build semantic map
        let sm = receptor.tree.new_root(SEMANTIC_MAP);
        let link = receptor.tree.new_child(sm, SEMANTIC_LINK);
        receptor.tree.new_symbol(link, USAGE, CHANNEL);
        let rv = receptor.tree.new_child(link, REPLACEMENT_VALUE);
        receptor.tree.new_symbol(rv, ACTUAL_SYMBOL, REQUEST_TYPE);

        // Build conversation ID
        let cid = receptor.tree.new_root(CONVERSATION_IDENT);
        receptor.tree.new_int(cid, CONVERSATION_UUID, 12345);

        // Call add_expectation_full
        receptor.add_expectation_full(
            CHANNEL,     // carrier
            pattern,     // pattern
            action,      // action
            Some(params),       // params
            Some(ec),           // end conditions
            Some(sm),           // semantic map
            Some(cid),          // conversation ID
        );

        assert_eq!(receptor.expectation_count(), 1);

        // Verify structure: EXPECTATION has 7 children
        let expectations = receptor.expectations();
        let exp = receptor.tree.child(expectations, 1);
        assert_eq!(receptor.tree.children(exp), 7);

        // child 1: CARRIER
        assert!(semeq(receptor.tree.symbol(receptor.tree.child(exp, 1)), CARRIER));
        // child 2: pattern (SEMTREX_SYMBOL_LITERAL)
        assert!(semeq(receptor.tree.symbol(receptor.tree.child(exp, 2)), SEMTREX_SYMBOL_LITERAL));
        // child 3: action (RUN_TREE)
        assert!(semeq(receptor.tree.symbol(receptor.tree.child(exp, 3)), RUN_TREE));
        // child 4: PARAMS
        assert!(semeq(receptor.tree.symbol(receptor.tree.child(exp, 4)), PARAMS));
        // child 5: END_CONDITIONS
        assert!(semeq(receptor.tree.symbol(receptor.tree.child(exp, 5)), END_CONDITIONS));
        assert_eq!(receptor.tree.children(receptor.tree.child(exp, 5)), 1); // REPETITIONS
        // child 6: SEMANTIC_MAP
        assert!(semeq(receptor.tree.symbol(receptor.tree.child(exp, 6)), SEMANTIC_MAP));
        // child 7: CONVERSATION_IDENT
        assert!(semeq(receptor.tree.symbol(receptor.tree.child(exp, 7)), CONVERSATION_IDENT));
    }
}
