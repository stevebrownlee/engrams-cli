//! Canonical relationship vocabulary and its algebraic properties.
//!
//! Unknown relationship names are preserved (free-form passthrough) and
//! treated as symmetric `relates_to`-equivalent edges by analytics.

use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symmetry {
    Directed,
    Symmetric,
}

#[derive(Debug)]
pub struct RelSpec {
    pub canonical: &'static str,
    pub symmetry: Symmetry,
    /// Reserved for future transitive-closure analytics (Step 5 seam).
    #[allow(dead_code)]
    pub transitive: bool,
    pub inverse: Option<&'static str>,
    /// Allowed source item types; empty = any.
    pub domain: &'static [&'static str],
    /// Allowed target item types; empty = any.
    pub range: &'static [&'static str],
    /// Source item type must equal target item type.
    pub same_type: bool,
    /// At most one incoming edge of this rel per target.
    pub functional_to: bool,
    /// Rels that must not coexist with this one on the same item pair.
    pub disjoint_with: &'static [&'static str],
}

const RELS: &[RelSpec] = &[
    RelSpec {
        canonical: "relates_to",
        symmetry: Symmetry::Symmetric,
        transitive: false,
        inverse: None,
        domain: &[],
        range: &[],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
    RelSpec {
        canonical: "depends_on",
        symmetry: Symmetry::Directed,
        transitive: true,
        inverse: Some("depended_on_by"),
        domain: &[],
        range: &[],
        same_type: false,
        functional_to: false,
        disjoint_with: &["conflicts_with"],
    },
    RelSpec {
        canonical: "part_of",
        symmetry: Symmetry::Directed,
        transitive: true,
        inverse: Some("contains"),
        domain: &[],
        range: &[],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
    RelSpec {
        canonical: "implements",
        symmetry: Symmetry::Directed,
        transitive: false,
        inverse: Some("implemented_by"),
        domain: &[],
        range: &[],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
    RelSpec {
        canonical: "refines",
        symmetry: Symmetry::Directed,
        transitive: true,
        inverse: Some("refined_by"),
        domain: &[],
        range: &[],
        same_type: true,
        functional_to: false,
        disjoint_with: &["supersedes"],
    },
    RelSpec {
        canonical: "supersedes",
        symmetry: Symmetry::Directed,
        transitive: true,
        inverse: Some("superseded_by"),
        domain: &[],
        range: &[],
        same_type: true,
        functional_to: true,
        disjoint_with: &["refines"],
    },
    RelSpec {
        canonical: "conflicts_with",
        symmetry: Symmetry::Symmetric,
        transitive: false,
        inverse: None,
        domain: &[],
        range: &[],
        same_type: true,
        functional_to: false,
        disjoint_with: &["depends_on"],
    },
    RelSpec {
        canonical: "co_changes",
        symmetry: Symmetry::Symmetric,
        transitive: false,
        inverse: None,
        domain: &[],
        range: &[],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
    RelSpec {
        canonical: "anchored_to",
        symmetry: Symmetry::Directed,
        transitive: false,
        inverse: Some("anchors"),
        domain: &[],
        range: &["code"],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
    RelSpec {
        canonical: "implemented_in",
        symmetry: Symmetry::Directed,
        transitive: false,
        inverse: None,
        domain: &[],
        range: &["pr", "commit"],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
    RelSpec {
        canonical: "causes",
        symmetry: Symmetry::Directed,
        transitive: true,
        inverse: Some("caused_by"),
        domain: &[],
        range: &[],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
    RelSpec {
        canonical: "derived_from",
        symmetry: Symmetry::Directed,
        transitive: false,
        inverse: Some("derives"),
        domain: &["system_pattern"],
        range: &["progress_entry"],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
    RelSpec {
        canonical: "member_of",
        symmetry: Symmetry::Directed,
        transitive: false,
        inverse: Some("has_member"),
        domain: &[
            "decision",
            "progress_entry",
            "system_pattern",
            "custom_data",
            "schema",
            "code",
        ],
        range: &["schema"],
        same_type: false,
        functional_to: false,
        disjoint_with: &[],
    },
];

/// Look up a canonical relationship spec by its canonical name.
pub fn lookup(name: &str) -> Option<&'static RelSpec> {
    RELS.iter().find(|r| r.canonical == name)
}

/// Look up a known derived-inverse relationship name as a static slice.
pub fn lookup_inverse(name: &str) -> Option<&'static str> {
    RELS.iter()
        .find_map(|r| r.inverse.filter(|&inv| inv == name))
}

fn lookup_static(name: &str) -> Option<(&'static str, bool)> {
    if let Some(spec) = lookup(name) {
        return Some((spec.canonical, false));
    }
    if let Some(spec) = RELS.iter().find(|r| r.inverse == Some(name)) {
        return Some((spec.canonical, true));
    }
    // Fold unambiguous relationship synonyms observed in production exports (Idea 8).
    match name {
        "related_to" | "related" | "links_to" => Some(("relates_to", false)),
        "caused" => Some(("causes", false)),
        "extends" | "elaborates" | "builds_on" => Some(("refines", false)),
        _ => None,
    }
}

/// Normalize a relationship name to `(canonical, swap)`.
///
/// - canonical or synonym name → `(Cow::Borrowed(canonical), false)`
/// - known inverse name → `(Cow::Borrowed(canonical), true)`; the caller must swap
///   source/target so the link is stored in the canonical direction
/// - unknown name → `(Cow::Borrowed(name), false)` when already lowercase/underscore,
///   or `(Cow::Owned(folded), false)` when folded from uppercase/hyphens/whitespace
pub fn normalize(name: &str) -> (Cow<'_, str>, bool) {
    if let Some((canonical, swap)) = lookup_static(name) {
        return (Cow::Borrowed(canonical), swap);
    }
    if !name
        .bytes()
        .any(|b| b.is_ascii_uppercase() || b == b'-' || b.is_ascii_whitespace())
    {
        return (Cow::Borrowed(name), false);
    }
    // Fold hyphenated and case variants (e.g. `relates-to`, `implemented-by`, `superseded-by`).
    let trimmed = name.trim();
    let mut folded = String::with_capacity(trimmed.len());
    for c in trimmed.chars() {
        if c == '-' {
            folded.push('_');
        } else {
            folded.push(c.to_ascii_lowercase());
        }
    }
    if let Some((canonical, swap)) = lookup_static(&folded) {
        return (Cow::Borrowed(canonical), swap);
    }
    (Cow::Owned(folded), false)
}

/// Unknown rels are treated as symmetric for analytics.
pub fn is_symmetric(name: &str) -> bool {
    match lookup(name) {
        Some(spec) => spec.symmetry == Symmetry::Symmetric,
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_canonical_passthrough() {
        let (rel, swap) = normalize("depends_on");
        assert!(matches!(rel, Cow::Borrowed("depends_on")));
        assert!(!swap);
    }

    #[test]
    fn normalize_inverse_swaps() {
        assert!(matches!(
            normalize("contains"),
            (Cow::Borrowed("part_of"), true)
        ));
        assert!(matches!(
            normalize("anchors"),
            (Cow::Borrowed("anchored_to"), true)
        ));
    }

    #[test]
    fn normalize_unknown_passthrough() {
        assert!(matches!(
            normalize("whatever"),
            (Cow::Borrowed("whatever"), false)
        ));
        let (folded_unknown, swap) = normalize("Custom-Rel");
        assert!(matches!(folded_unknown, Cow::Owned(_)));
        assert_eq!(folded_unknown, "custom_rel");
        assert!(!swap);
    }

    #[test]
    fn normalize_folded_known_still_borrows_static() {
        assert!(matches!(
            normalize("related-to"),
            (Cow::Borrowed("relates_to"), false)
        ));
        assert!(matches!(
            normalize("implemented-by"),
            (Cow::Borrowed("implements"), true)
        ));
        assert!(matches!(
            normalize("DEPENDS_ON"),
            (Cow::Borrowed("depends_on"), false)
        ));
    }

    #[test]
    fn symmetry_defaults() {
        assert!(is_symmetric("relates_to"));
        assert!(!is_symmetric("depends_on"));
        assert!(is_symmetric("unknown_rel"));
    }

    #[test]
    fn same_type_constraints() {
        for name in ["supersedes", "refines", "conflicts_with"] {
            assert!(
                lookup(name).unwrap().same_type,
                "{name} should be same_type"
            );
        }
        assert!(!lookup("depends_on").unwrap().same_type);
    }

    #[test]
    fn range_constraints() {
        assert_eq!(lookup("implemented_in").unwrap().range, ["pr", "commit"]);
        assert_eq!(lookup("anchored_to").unwrap().range, ["code"]);
        assert!(lookup("depends_on").unwrap().range.is_empty());
    }

    #[test]
    fn functional_to_constraints() {
        assert!(lookup("supersedes").unwrap().functional_to);
        assert!(!lookup("refines").unwrap().functional_to);
    }

    #[test]
    fn disjoint_pairs_are_mutual() {
        assert_eq!(
            lookup("depends_on").unwrap().disjoint_with,
            ["conflicts_with"]
        );
        assert_eq!(
            lookup("conflicts_with").unwrap().disjoint_with,
            ["depends_on"]
        );
        assert_eq!(lookup("supersedes").unwrap().disjoint_with, ["refines"]);
        assert_eq!(lookup("refines").unwrap().disjoint_with, ["supersedes"]);
        for spec in RELS {
            for partner in spec.disjoint_with {
                let partner_spec =
                    lookup(partner).unwrap_or_else(|| panic!("{partner} not canonical"));
                assert!(
                    partner_spec.disjoint_with.contains(&spec.canonical),
                    "{} disjoint with {} but not vice versa",
                    spec.canonical,
                    partner
                );
            }
        }
    }

    #[test]
    fn unrestricted_rels_have_empty_domain_range() {
        for name in [
            "relates_to",
            "depends_on",
            "part_of",
            "implements",
            "co_changes",
        ] {
            let spec = lookup(name).unwrap();
            assert!(spec.domain.is_empty(), "{name} domain should be empty");
            assert!(spec.range.is_empty(), "{name} range should be empty");
        }
    }

    #[test]
    fn causes_spec_and_normalization() {
        let causes = lookup("causes").unwrap();
        assert!(causes.transitive);
        assert!(!causes.same_type);
        assert!(!causes.functional_to);
        assert!(causes.domain.is_empty() && causes.range.is_empty());
        assert_eq!(causes.inverse, Some("caused_by"));
        assert_eq!(normalize("caused_by"), (Cow::Borrowed("causes"), true));
        assert_eq!(normalize("causes"), (Cow::Borrowed("causes"), false));
    }

    #[test]
    fn derived_from_domain_range() {
        let spec = lookup("derived_from").unwrap();
        assert!(!spec.transitive);
        assert_eq!(spec.domain, ["system_pattern"]);
        assert_eq!(spec.range, ["progress_entry"]);
        assert_eq!(spec.inverse, Some("derives"));
        assert_eq!(normalize("derives"), (Cow::Borrowed("derived_from"), true));
    }

    #[test]
    fn member_of_spec_and_normalization() {
        let spec = lookup("member_of").unwrap();
        assert!(!spec.transitive);
        assert!(!spec.same_type);
        assert!(!spec.functional_to);
        assert_eq!(
            spec.domain,
            [
                "decision",
                "progress_entry",
                "system_pattern",
                "custom_data",
                "schema",
                "code"
            ]
        );
        assert_eq!(spec.range, ["schema"]);
        assert_eq!(spec.inverse, Some("has_member"));
        assert_eq!(normalize("has_member"), (Cow::Borrowed("member_of"), true));
        assert_eq!(normalize("member_of"), (Cow::Borrowed("member_of"), false));
    }
}
