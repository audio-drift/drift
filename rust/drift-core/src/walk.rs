//! Finding renderers anywhere in a YouTube Music response.
//!
//! YouTube Music wraps its lists in many layers of tabs, sections and shelves
//! that change between responses, so, like the C++ `collectRenderers`, the
//! parsers don't follow a path: they collect every object of one renderer
//! type wherever it is.

use crate::node::JsonNode;

/// Every `{type: renderer}` member under `value`, in Qt's traversal order:
/// arrays in order, objects by key. The search doesn't descend into a found
/// renderer. Returns borrows, nothing is copied.
///
/// ```
/// use drift_core::walk::collect_renderers;
/// let v = serde_json::json!({"b": [{"x": {"id": 2}}], "a": {"x": {"id": 1, "x": {"id": 3}}}});
/// let ids: Vec<_> = collect_renderers(Some(&v), "x").iter().map(|r| r["id"].as_i64()).collect();
/// assert_eq!(ids, [Some(1), Some(2)]);
/// ```
pub fn collect_renderers<'a, N: JsonNode<'a>>(value: Option<N>, renderer: &str) -> Vec<N> {
    let mut found = Vec::new();
    if let Some(value) = value {
        visit(value, renderer, &mut found);
    }
    found
}

fn visit<'a, N: JsonNode<'a>>(value: N, renderer: &str, found: &mut Vec<N>) {
    if value.is_array() {
        for item in value.elements() {
            visit(item, renderer, found);
        }
    } else if let Some(hit) = value.get(renderer) {
        // A renderer that isn't an object reads as an empty one in Qt; every
        // accessor on a non-object here reads as empty too.
        found.push(hit);
    } else {
        for child in value.members() {
            visit(child, renderer, found);
        }
    }
}
