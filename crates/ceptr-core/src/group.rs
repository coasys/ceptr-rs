//! Group: group communication receptor.
//!
//! A group receptor manages membership and message routing for a
//! group of participants. It is installed in the VMHost, activated,
//! and expresses the GROUP protocol role by installing enrollment
//! and converse expectations.
//!
//! ## Protocol Structure (group1)
//!
//! ```text
//! (PROTOCOL_DEFINITION
//!   (PROTOCOL_LABEL "group1")
//!   (PROTOCOL_SEMANTICS (ROLE:GROUP) (ROLE:MEMBER) (GOAL:HANDLER))
//!   (enrollment
//!     (EXPECT (ROLE:GROUP) (ROLE:MEMBER)
//!       (PATTERN (SEMTREX_SYMBOL_ANY))
//!       (ACTION:enroll)))
//!   (converse
//!     (EXPECT (ROLE:GROUP) (ROLE:MEMBER)
//!       (PATTERN (SEMTREX_SYMBOL_LITERAL (SEMTREX_SYMBOL:MESSAGE_TEXT)))
//!       (ACTION:group_listen))))
//! ```
//!
//! Maps from C: `group.c` (`makeGroup`).

use ceptr_tree::base_defs::*;
use ceptr_tree::semantic::SEM_TYPE_RECEPTOR;
use ceptr_tree::{SemanticID, Surface, Tree};

use crate::protocol;
use crate::vmhost::VMHost;

/// Create a group receptor and install it in the VMHost.
///
/// The group receptor is:
/// 1. Defined as a new receptor symbol in the VMHost's semtable
/// 2. Created and added to the VMHost's receptor list
/// 3. Activated for processing
/// 4. Expresses the GROUP role from the group1 protocol, installing
///    enrollment and converse expectations
///
/// Returns the index of the new group receptor in the VMHost.
///
/// Maps from C: `makeGroup` (group.c:138).
pub fn make_group(vm: &mut VMHost, label: &str) -> usize {
    // Define a group receptor symbol using a unique context
    // In C this goes through _d_define_receptor + DEV_COMPOSITORY_CONTEXT
    let group_sym = SemanticID::new(
        100, // group context
        SEM_TYPE_RECEPTOR,
        hash_label(label),
    );

    let idx = vm.new_receptor(group_sym);
    vm.activate(idx);

    // Build the group1 protocol definition and express the GROUP role.
    // Maps from group.c:145: `_o_express_role(r, group1, GROUP, DEFAULT_ASPECT, NULL)`
    let (proto_tree, proto_root) = build_group1_protocol();
    let r = vm.receptor_mut(idx).unwrap();
    let _ = protocol::express_role(r, proto_root, GROUP, &proto_tree);

    idx
}

/// Build the group1 protocol definition tree.
///
/// Constructs the same protocol tree that C generates from the
/// `group1_def` Data declaration in base_defs. The tree structure:
///
/// ```text
/// (PROTOCOL_DEFINITION
///   (PROTOCOL_LABEL "group1")
///   (PROTOCOL_SEMANTICS (ROLE:GROUP) (ROLE:MEMBER) (GOAL:HANDLER))
///   (enrollment
///     (EXPECT (ROLE:GROUP) (ROLE:MEMBER)
///       (PATTERN (SEMTREX_SYMBOL_ANY))
///       (ACTION:enroll))
///     (INITIATE (ROLE:MEMBER) (ROLE:GROUP) (ACTION:request_membership)))
///   (converse
///     (EXPECT (ROLE:GROUP) (ROLE:MEMBER)
///       (PATTERN (SEMTREX_SYMBOL_LITERAL (SEMTREX_SYMBOL:MESSAGE_TEXT)))
///       (ACTION:group_listen))))
/// ```
///
/// Maps from C: base_defs `Data: group1_def`.
fn build_group1_protocol() -> (Tree, ceptr_tree::NodeId) {
    let mut t = Tree::new();

    let def = t.new_root(PROTOCOL_DEFINITION);

    // Label
    let label = t.new_child(def, PROTOCOL_LABEL);
    *t.surface_mut(label) = Surface::String("group1".into());

    // Semantics
    let sem = t.new_child(def, PROTOCOL_SEMANTICS);
    t.new_symbol(sem, ROLE, GROUP);
    t.new_symbol(sem, ROLE, MEMBER);
    t.new_symbol(sem, GOAL, HANDLER);

    // Enrollment interaction
    let enroll_int = t.new_child(def, enrollment);

    // EXPECT: GROUP expects from MEMBER, pattern=ANY, action=enroll
    let expect1 = t.new_child(enroll_int, EXPECT);
    t.new_symbol(expect1, ROLE, GROUP);
    t.new_symbol(expect1, ROLE, MEMBER);
    let pattern1 = t.new_child(expect1, PATTERN);
    t.new_child(pattern1, SEMTREX_SYMBOL_ANY);
    t.new_symbol(expect1, ACTION, enroll);

    // INITIATE: MEMBER initiates to GROUP, action=request_membership
    let initiate1 = t.new_child(enroll_int, INITIATE);
    t.new_symbol(initiate1, ROLE, MEMBER);
    t.new_symbol(initiate1, ROLE, GROUP);
    t.new_symbol(initiate1, ACTION, request_membership);

    // Converse interaction
    let conv_int = t.new_child(def, converse);

    // EXPECT: GROUP expects from MEMBER, pattern=MESSAGE_TEXT, action=group_listen
    let expect2 = t.new_child(conv_int, EXPECT);
    t.new_symbol(expect2, ROLE, GROUP);
    t.new_symbol(expect2, ROLE, MEMBER);
    let pattern2 = t.new_child(expect2, PATTERN);
    let lit = t.new_child(pattern2, SEMTREX_SYMBOL_LITERAL);
    t.new_symbol(lit, SEMTREX_SYMBOL, MESSAGE_TEXT);
    t.new_symbol(expect2, ACTION, group_listen);

    (t, def)
}

/// Simple label → id hash for generating unique receptor IDs.
fn hash_label(label: &str) -> u16 {
    let mut h: u32 = 5381;
    for b in label.bytes() {
        h = h.wrapping_mul(33).wrapping_add(b as u32);
    }
    (h & 0xFFFF) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use ceptr_tree::semantic::semeq;

    // Maps to testGroup (group_spec.h)
    #[test]
    fn test_group_create() {
        let mut vm = VMHost::new();
        let initial_count = vm.receptor_count();

        let idx = make_group(&mut vm, "test-group");
        assert_eq!(vm.receptor_count(), initial_count + 1);
        assert!(vm.is_active(idx));

        let r = vm.receptor(idx).unwrap();
        assert_eq!(r.symbol.semtype, SEM_TYPE_RECEPTOR);
    }

    #[test]
    fn test_group_unique_labels() {
        let mut vm = VMHost::new();
        let idx1 = make_group(&mut vm, "group-alpha");
        let idx2 = make_group(&mut vm, "group-beta");

        assert_ne!(idx1, idx2);

        let r1 = vm.receptor(idx1).unwrap();
        let r2 = vm.receptor(idx2).unwrap();
        // Different labels should produce different symbols
        assert_ne!(r1.symbol.id, r2.symbol.id);
    }

    /// Verify that make_group installs protocol expectations.
    ///
    /// After creation, the group receptor should have at least 2
    /// expectations from the GROUP role:
    /// 1. Enrollment: SEMTREX_SYMBOL_ANY pattern
    /// 2. Converse: SEMTREX_SYMBOL_LITERAL(MESSAGE_TEXT) pattern
    ///
    /// Maps from group.c:145 `_o_express_role(r, group1, GROUP, ...)`.
    #[test]
    fn test_group_create_with_protocol() {
        let mut vm = VMHost::new();
        let idx = make_group(&mut vm, "proto-group");

        let r = vm.receptor(idx).unwrap();
        // GROUP role has 2 EXPECT entries → 2 expectations installed
        assert_eq!(
            r.expectation_count(), 2,
            "Group receptor should have 2 expectations (enrollment + converse)"
        );

        // Verify first expectation has SEMTREX_SYMBOL_ANY in its pattern
        let expectations = r.expectations();
        let exp1 = r.tree.child(expectations, 1);
        // EXPECTATION → CARRIER, PATTERN, ACTION
        let pattern1 = r.tree.child(exp1, 2); // PATTERN
        assert!(semeq(r.tree.symbol(pattern1), PATTERN));
        let pat1_child = r.tree.child(pattern1, 1);
        assert!(semeq(r.tree.symbol(pat1_child), SEMTREX_SYMBOL_ANY));

        // Verify second expectation has SEMTREX_SYMBOL_LITERAL in its pattern
        let exp2 = r.tree.child(expectations, 2);
        let pattern2 = r.tree.child(exp2, 2);
        let pat2_child = r.tree.child(pattern2, 1);
        assert!(semeq(r.tree.symbol(pat2_child), SEMTREX_SYMBOL_LITERAL));
        // Should have SEMTREX_SYMBOL:MESSAGE_TEXT as child
        let stx_sym = r.tree.child(pat2_child, 1);
        assert!(semeq(r.tree.symbol(stx_sym), SEMTREX_SYMBOL));
        assert_eq!(r.tree.surface(stx_sym).as_symbol(), MESSAGE_TEXT);
    }
}
