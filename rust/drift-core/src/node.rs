//! A read-only handle on a parsed JSON value, with the forgiving accessors
//! of Qt's `QJsonValue`.
//!
//! The C++ original reads every field through `QJsonValue::toString()`,
//! `toDouble()`, `toObject()` and `toArray()`, which never fail: the wrong type
//! reads as empty, zero or nothing. [`text_of`], [`number_of`], [`member`]
//! and [`element`] do the same on `Option<N>`, so a parser body reads like
//! the C++ it replaces.
//!
//! [`JsonNode`] is a small `Copy` handle so that one parser body runs on two
//! very different layouts: serde_json's tree of boxed values
//! (`&serde_json::Value`), and simd-json's *tape* ([`TapeNode`]), one flat
//! array of nodes where a value is an index range, so reading a response
//! allocates no tree at all.

use simd_json::{Node, StaticNode};

/// A JSON value as the parsers see it.
pub trait JsonNode<'a>: Copy {
    /// The member `key` of an object, or `None` for any other value. With
    /// duplicate keys the last one wins, as in Qt.
    fn get(self, key: &str) -> Option<Self>;
    /// The string, if this is one.
    fn as_str(self) -> Option<&'a str>;
    /// The number as a double, if this is one.
    fn as_f64(self) -> Option<f64>;
    /// True for an array.
    fn is_array(self) -> bool;
    /// The elements of an array in order; nothing for any other value.
    fn elements(self) -> impl Iterator<Item = Self>;
    /// The member values of an object in Qt's order: by key, by code point,
    /// one per key (the last). Empty for anything but an object.
    fn members(self) -> impl Iterator<Item = Self>;
}

/// `value.toString()`: the string, or "" for anything else.
///
/// ```
/// use drift_core::node::{JsonNode, text_of};
/// let v = serde_json::json!({"a": "x", "b": 5});
/// assert_eq!(text_of((&v).get("a")), "x");
/// assert_eq!(text_of((&v).get("b")), "");
/// ```
pub fn text_of<'a, N: JsonNode<'a>>(value: Option<N>) -> &'a str {
    value.and_then(JsonNode::as_str).unwrap_or("")
}

/// `value.toDouble()`: the number, or 0 for anything else. Qt reads `-0.0`
/// as `+0`, so zero is always positive.
///
/// ```
/// use drift_core::node::{JsonNode, number_of};
/// let v: serde_json::Value = serde_json::from_str(r#"{"a": -0.0, "b": "5"}"#).unwrap();
/// assert_eq!(number_of((&v).get("a")).to_bits(), 0);
/// assert_eq!(number_of((&v).get("b")), 0.0);
/// ```
pub fn number_of<'a, N: JsonNode<'a>>(value: Option<N>) -> f64 {
    match value.and_then(JsonNode::as_f64) {
        Some(n) if n != 0.0 => n,
        _ => 0.0,
    }
}

/// `value.toObject().value(key)`: the member of an object, or nothing.
pub fn member<'a, N: JsonNode<'a>>(value: Option<N>, key: &str) -> Option<N> {
    value.and_then(|v| v.get(key))
}

/// `value.toArray().at(i)`: an element of an array, or nothing.
pub fn element<'a, N: JsonNode<'a>>(value: Option<N>, i: usize) -> Option<N> {
    value.and_then(|v| v.elements().nth(i))
}

impl<'a> JsonNode<'a> for &'a serde_json::Value {
    fn get(self, key: &str) -> Option<Self> {
        self.as_object().and_then(|o| o.get(key))
    }

    fn as_str(self) -> Option<&'a str> {
        serde_json::Value::as_str(self)
    }

    fn as_f64(self) -> Option<f64> {
        serde_json::Value::as_f64(self)
    }

    fn is_array(self) -> bool {
        serde_json::Value::is_array(self)
    }

    fn elements(self) -> impl Iterator<Item = Self> {
        self.as_array().into_iter().flatten()
    }

    fn members(self) -> impl Iterator<Item = Self> {
        // serde_json's Map is a BTreeMap (a test checks preserve_order stays
        // off): sorted by code point, a repeated key overwritten.
        self.as_object().into_iter().flat_map(|o| o.values())
    }
}

/// One value on a simd-json tape: the slice starting at its node.
#[derive(Clone, Copy, Debug)]
pub struct TapeNode<'a>(&'a [Node<'a>]);

/// Tape slots a value takes: its node and, for a container, all below it.
fn span(node: &Node<'_>) -> usize {
    match node {
        Node::Object { count, .. } | Node::Array { count, .. } => count + 1,
        _ => 1,
    }
}

impl<'a> TapeNode<'a> {
    /// The document's root value.
    pub fn root(tape: &'a simd_json::Tape<'a>) -> Self {
        Self(&tape.0)
    }

    /// The value starting at slot `at`, up to the end of its own span.
    fn at(self, at: usize) -> Self {
        let end = self.0.get(at).map_or(at, |n| at + span(n));
        Self(self.0.get(at..end).unwrap_or_default())
    }

    /// `(key, slot)` of each member in document order.
    fn pairs(self) -> impl Iterator<Item = (&'a str, usize)> {
        let len = match self.0.first() {
            Some(Node::Object { len, .. }) => *len,
            _ => 0,
        };
        let nodes = self.0;
        let mut slot = 1;
        (0..len).map_while(move |_| {
            let key = match nodes.get(slot)? {
                Node::String(key) => *key,
                _ => return None,
            };
            let value = slot + 1;
            slot = value + nodes.get(value).map_or(1, span);
            Some((key, value))
        })
    }
}

/// Members in Qt's order: as they are when the keys already ascend (the
/// common case, no allocation), else sorted with the last of a repeat kept.
enum Members<'a, I> {
    InOrder(I, TapeNode<'a>),
    Sorted(std::vec::IntoIter<usize>, TapeNode<'a>),
}

impl<'a, I: Iterator<Item = (&'a str, usize)>> Iterator for Members<'a, I> {
    type Item = TapeNode<'a>;

    fn next(&mut self) -> Option<TapeNode<'a>> {
        match self {
            Members::InOrder(pairs, node) => pairs.next().map(|(_, slot)| node.at(slot)),
            Members::Sorted(slots, node) => slots.next().map(|slot| node.at(slot)),
        }
    }
}

impl<'a> JsonNode<'a> for TapeNode<'a> {
    fn get(self, key: &str) -> Option<Self> {
        self.pairs().filter(|(k, _)| *k == key).last().map(|(_, slot)| self.at(slot))
    }

    fn as_str(self) -> Option<&'a str> {
        match self.0.first()? {
            Node::String(s) => Some(s),
            _ => None,
        }
    }

    fn as_f64(self) -> Option<f64> {
        match self.0.first()? {
            Node::Static(StaticNode::F64(n)) => Some(*n),
            Node::Static(StaticNode::I64(n)) => Some(*n as f64),
            Node::Static(StaticNode::U64(n)) => Some(*n as f64),
            _ => None,
        }
    }

    fn is_array(self) -> bool {
        matches!(self.0.first(), Some(Node::Array { .. }))
    }

    fn elements(self) -> impl Iterator<Item = Self> {
        let len = match self.0.first() {
            Some(Node::Array { len, .. }) => *len,
            _ => 0,
        };
        let mut slot = 1;
        (0..len).map(move |_| {
            let element = self.at(slot);
            slot += element.0.len().max(1);
            element
        })
    }

    fn members(self) -> impl Iterator<Item = Self> {
        let ascending = self.pairs().zip(self.pairs().skip(1)).all(|((a, _), (b, _))| a < b);
        if ascending {
            return Members::InOrder(self.pairs(), self);
        }
        let mut pairs: Vec<(&str, usize)> = self.pairs().collect();
        pairs.sort_by(|a, b| a.0.cmp(b.0)); // stable: a repeat keeps document order
        let slots: Vec<usize> = (0..pairs.len())
            .filter(|&i| pairs.get(i + 1).is_none_or(|next| next.0 != pairs[i].0))
            .map(|i| pairs[i].1)
            .collect();
        Members::Sorted(slots.into_iter(), self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUPLICATES: &str = r#"{"b":1,"a":2,"\uffff":3,"\ud83d\ude00":4,"a":5}"#;

    fn numbers<'a, N: JsonNode<'a>>(n: N) -> Vec<f64> {
        n.members().filter_map(JsonNode::as_f64).collect()
    }

    #[test]
    fn serde_map_is_sorted_and_last_wins() {
        let v: serde_json::Value = serde_json::from_str(DUPLICATES).unwrap();
        assert_eq!(numbers(&v), [5.0, 1.0, 3.0, 4.0]);
        assert_eq!(number_of(v.get("a")), 5.0);
    }

    #[test]
    fn tape_object_matches_qt_order() {
        let mut raw = DUPLICATES.as_bytes().to_vec();
        let tape = simd_json::to_tape(&mut raw).unwrap();
        let v = TapeNode::root(&tape);
        assert_eq!(numbers(v), [5.0, 1.0, 3.0, 4.0]);
        assert_eq!(number_of(v.get("a")), 5.0);
        assert!(v.get("zz").is_none());
    }

    #[test]
    fn tape_navigation_skips_nested_values() {
        let mut raw = br#"{"a":{"x":[1,{"y":2}],"z":"s"},"b":[[],[3,4],5],"c":null}"#.to_vec();
        let tape = simd_json::to_tape(&mut raw).unwrap();
        let root = TapeNode::root(&tape);
        assert_eq!(text_of(member(root.get("a"), "z")), "s");
        assert_eq!(number_of(member(element(member(root.get("a"), "x"), 1), "y")), 2.0);
        let b: Vec<usize> = root.get("b").unwrap().elements().map(|e| e.elements().count()).collect();
        assert_eq!(b, [0, 2, 0]);
        assert_eq!(number_of(element(root.get("b"), 2)), 5.0);
        assert!(element(root.get("b"), 3).is_none());
        assert_eq!(root.members().count(), 3);
        assert!(root.get("c").is_some_and(|c| c.as_f64().is_none() && !c.is_array()));
    }

    #[test]
    fn tape_scalars() {
        let mut raw = br#"{"i":-3,"u":18446744073709551615,"f":0.5,"s":"x","a":[1]}"#.to_vec();
        let tape = simd_json::to_tape(&mut raw).unwrap();
        let v = TapeNode::root(&tape);
        assert_eq!(number_of(v.get("i")), -3.0);
        assert_eq!(number_of(v.get("u")), 18446744073709551615.0);
        assert_eq!(number_of(v.get("f")), 0.5);
        assert_eq!(text_of(v.get("s")), "x");
        assert_eq!(text_of(v.get("i")), "");
        assert!(v.get("a").is_some_and(JsonNode::is_array));
        assert!(v.get("s").unwrap().get("x").is_none());
        assert_eq!(v.get("a").unwrap().members().count(), 0);
        assert_eq!(v.get("s").unwrap().elements().count(), 0);
    }
}
