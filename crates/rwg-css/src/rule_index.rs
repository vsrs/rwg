//! Which rules of a stylesheet can possibly match an element - a lookup by
//! the element's id, classes, tag and attribute presence instead of every rule
//! (ADR-0078).
//!
//! Each selector is filed under one key of its **subject** (rightmost)
//! compound: its id if it has one, else its first class, else its tag, else
//! an attribute name, else the "any element" list (`*`, `:hover`, ...). Every simple
//! selector of a compound must match, so an element lacking that key can't
//! match the selector - the index only ever skips rules that would fail.

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::parser::StyleRule;
use crate::selector::{ElementRef, IndexKey, SimpleSelector};

/// Rule positions in [`crate::parser::Stylesheet::rules`], by subject key.
#[derive(Clone, Debug, Default)]
pub(crate) struct RuleIndex {
    by_id: FxHashMap<Box<str>, SmallVec<[u32; 2]>>,
    by_class: FxHashMap<Box<str>, SmallVec<[u32; 2]>>,
    /// lowercase: tag names match ASCII-case-insensitively
    by_tag: FxHashMap<Box<str>, SmallVec<[u32; 4]>>,
    /// Attribute-only subjects are common for optional controls. Test presence
    /// through ElementRef without copying values (ADR-0289).
    by_attr: FxHashMap<Box<str>, SmallVec<[u32; 2]>>,
    any: Vec<u32>,
    /// the rules with a pseudo-element selector (`::before`, ADR-0180), in
    /// sheet order: matched against the element that owns it, not indexed
    pub(crate) pseudo: Vec<u32>,
}

/// Push `rule` unless it's already the last entry (a rule whose selectors
/// share a key, `a.x, b.x`, is filed once).
fn file<A: smallvec::Array<Item = u32>>(list: &mut SmallVec<A>, rule: u32) {
    if list.last() != Some(&rule) {
        list.push(rule);
    }
}

impl RuleIndex {
    pub(crate) fn build(rules: &[StyleRule]) -> Self {
        let mut ix = RuleIndex::default();
        for (i, rule) in rules.iter().enumerate() {
            let i = i as u32;
            for sel in &rule.selectors.0 {
                // matched for the element's pseudo-elements only (ADR-0180)
                if sel.has_pseudo_element.is_some() {
                    if ix.pseudo.last() != Some(&i) {
                        ix.pseudo.push(i);
                    }
                    continue;
                }
                let Some((subject, _)) = sel.complex.parts.first() else {
                    continue;
                };
                let (mut id, mut class, mut tag, mut attr) = (None, None, None, None);
                for s in &subject.simples {
                    match s {
                        SimpleSelector::Id(v) if id.is_none() => id = Some(v),
                        SimpleSelector::Class(v) if class.is_none() => class = Some(v),
                        SimpleSelector::Type(v) if tag.is_none() => tag = Some(v),
                        SimpleSelector::Attr { name, .. } if attr.is_none() => attr = Some(name),
                        _ => {}
                    }
                }
                if let Some(v) = id {
                    file(ix.by_id.entry(v.as_str().into()).or_default(), i);
                } else if let Some(v) = class {
                    file(ix.by_class.entry(v.as_str().into()).or_default(), i);
                } else if let Some(v) = tag {
                    let key = v.to_ascii_lowercase().into_boxed_str();
                    file(ix.by_tag.entry(key).or_default(), i);
                } else if let Some(v) = attr {
                    file(ix.by_attr.entry(v.as_str().into()).or_default(), i);
                } else if ix.any.last() != Some(&i) {
                    ix.any.push(i);
                }
            }
        }
        ix
    }

    /// Append to `out` every rule that may match `el`, in no particular
    /// order and possibly twice (a rule filed under two of the element's
    /// classes). `false` if `el` can't list its keys
    /// ([`ElementRef::index_keys`]): then every rule is a candidate.
    pub(crate) fn candidates<E: ElementRef>(&self, el: E, out: &mut SmallVec<[u32; 32]>) -> bool {
        let listed = el.index_keys(&mut |key| match key {
            IndexKey::Id(v) => {
                if let Some(l) = self.by_id.get(v) {
                    out.extend_from_slice(l);
                }
            }
            IndexKey::Class(v) => {
                if let Some(l) = self.by_class.get(v) {
                    out.extend_from_slice(l);
                }
            }
            IndexKey::Tag(v) => {
                let l = if v.bytes().any(|b| b.is_ascii_uppercase()) {
                    self.by_tag.get(v.to_ascii_lowercase().as_str())
                } else {
                    self.by_tag.get(v)
                };
                if let Some(l) = l {
                    out.extend_from_slice(l);
                }
            }
        });
        if listed {
            for (name, rules) in &self.by_attr {
                if el.has_attr(name) {
                    out.extend_from_slice(rules);
                }
            }
            out.extend_from_slice(&self.any);
        }
        listed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Stylesheet;

    fn filed(css: &str) -> RuleIndex {
        RuleIndex::build(&Stylesheet::parse(css).rules)
    }

    #[test]
    fn selectors_are_filed_under_their_subjects_most_selective_key() {
        // (a rule without declarations isn't kept)
        let ix = filed(
            &"div.a#x {} .b .c {} DIV {} * {} :hover {} p.a, span.a {} \
              p::before {} .d > span {}"
                .replace("{}", "{ color: red }"),
        );
        assert_eq!(ix.by_id.get("x").map(|l| l.to_vec()), Some(vec![0]));
        // the subject of `.b .c` is `.c`; `.b` is an ancestor, not filed
        assert_eq!(ix.by_class.get("c").map(|l| l.to_vec()), Some(vec![1]));
        assert!(!ix.by_class.contains_key("b"));
        assert_eq!(ix.by_tag.get("div").map(|l| l.to_vec()), Some(vec![2]));
        assert_eq!(ix.any, vec![3, 4]);
        // two selectors of one rule under the same key: filed once
        assert_eq!(ix.by_class.get("a").map(|l| l.to_vec()), Some(vec![5]));
        // pseudo-element rules aren't the cascade's
        assert!(!ix.by_tag.contains_key("p"));
        assert_eq!(ix.by_tag.get("span").map(|l| l.to_vec()), Some(vec![7]));
    }
}
