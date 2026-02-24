//! Tree path operations: addressing nodes by sequences of child indices.
//!
//! A tree path is a sequence of 1-based child indices that navigates from
//! a root to a specific node. For example, `[2, 1]` means "second child of
//! root, then first child of that". The empty path `[]` refers to the root
//! itself.
//!
//! This module also provides a depth-first tree walker via [`path_walk`].
//!
//! Maps from C: tree.c lines 1339-1599.

use crate::tree::{NodeId, Tree};

/// A tree path: a sequence of 1-based child indices from root to a node.
///
/// For example, `vec![2, 1]` means "second child of root, then first child
/// of that". The empty vec `[]` refers to the root itself.
pub type TreePath = Vec<i32>;

/// Check if two paths are equal. Maps from tree.c:1350
pub fn path_equal(p1: &[i32], p2: &[i32]) -> bool {
    p1 == p2
}

/// Get the depth of a path. Maps from tree.c:1365
pub fn path_depth(p: &[i32]) -> usize {
    p.len()
}

/// Copy a path. Maps from tree.c:1424
pub fn path_copy(src: &[i32]) -> TreePath {
    src.to_vec()
}

/// Format a path as a string like "/1/2/3". Maps from tree.c:1508
pub fn sprint_path(p: &[i32]) -> String {
    if p.is_empty() {
        return "/".to_string();
    }
    let mut s = String::new();
    for &idx in p {
        s.push('/');
        s.push_str(&idx.to_string());
    }
    s
}

/// Navigate to a node by path (sequence of 1-based child indices).
/// Maps from _t_get_at_path (tree.c:1441)
pub fn get_by_path(tree: &Tree, root: NodeId, path: &[i32]) -> Option<NodeId> {
    let mut current = root;
    for &idx in path {
        if idx < 1 || idx as usize > tree.children(current) {
            return None;
        }
        current = tree.child(current, idx as usize);
    }
    Some(current)
}

/// Get the path from root to a node. Maps from tree.c:1384
pub fn get_path(tree: &Tree, node: NodeId) -> TreePath {
    let mut path = Vec::new();
    let mut current = node;
    while let Some(_parent) = tree.parent(current) {
        let idx = tree.node_index(current);
        path.push(idx as i32);
        current = _parent;
    }
    path.reverse();
    path
}

/// Walk tree in depth-first order. Pass `cursor` as `None` to start.
/// Returns `Some(node)` for each visited node, `None` when walk is complete.
/// Maps from _t_path_walk (tree.c:1543)
pub fn path_walk(tree: &Tree, root: NodeId, cursor: &mut Option<TreePath>) -> Option<NodeId> {
    match cursor {
        None => {
            // Start: go to first child if any
            if tree.children(root) > 0 {
                *cursor = Some(vec![1]);
                let node = tree.child(root, 1);
                Some(node)
            } else {
                *cursor = Some(vec![]); // mark as exhausted
                None
            }
        }
        Some(path) => {
            if path.is_empty() {
                return None;
            }

            // Try to descend into first child of current node
            let current = get_by_path(tree, root, path)?;
            if tree.children(current) > 0 {
                path.push(1);
                let node = get_by_path(tree, root, path)?;
                return Some(node);
            }

            // Try next sibling, or ascend
            loop {
                if path.is_empty() {
                    return None;
                }

                let last = path.last_mut().unwrap();
                *last += 1;

                // Check if this sibling exists
                if let Some(node) = get_by_path(tree, root, path) {
                    return Some(node);
                }

                // No more siblings at this level, go up
                path.pop();
            }
        }
    }
}
