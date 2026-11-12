//! Shared gate thresholds, identity metrics, and territory claims (spec 0002/0003/0005).

use anyhow::Result;
use rusqlite::Connection;

/// Launch-default gate thresholds (spec 0002 Architecture step 4). Sweep
/// constants owned by the phase-8 dogfood gate; the reward floor of zero
/// exists because `retrieval_surfaces` ships empty and any higher floor
/// would block all formation until telemetry exists.
pub(crate) const DENSITY_GATE: f64 = 0.5;
pub(crate) const STABILITY_GATE: i64 = 3;
pub(crate) const REWARD_GATE: i64 = 0;
/// Jaccard threshold above which a cluster and a staged row share identity.
pub(crate) const JACCARD_IDENTITY: f64 = 0.7;

#[inline]
pub(crate) fn gates_pass(density: f64, stability: i64, reward: i64) -> bool {
    density >= DENSITY_GATE && stability >= STABILITY_GATE && reward >= REWARD_GATE
}

pub(crate) fn failed_gates(density: f64, stability: i64, reward: i64) -> Vec<&'static str> {
    let mut failed = Vec::with_capacity(3);
    if density < DENSITY_GATE {
        failed.push("density");
    }
    if stability < STABILITY_GATE {
        failed.push("stability");
    }
    if reward < REWARD_GATE {
        failed.push("reward");
    }
    failed
}

/// Single-pass `O(A + B)` sorted-set merge returning
/// `(inter_len, a_subset_of_b, b_subset_of_a)`.
#[inline]
pub(crate) fn sorted_merge_stats<A: AsRef<str>, B: AsRef<str>>(
    a: &[A],
    b: &[B],
) -> (usize, bool, bool) {
    let (mut i, mut j, mut inter) = (0usize, 0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].as_ref().cmp(b[j].as_ref()) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
        }
    }
    (inter, inter == a.len(), inter == b.len())
}

/// Jaccard similarity of two ascending-sorted member sets (merge
/// intersection). Sortedness is a precondition enforced by every caller —
/// staging sorts member strings, stored members round-trip that order, and
/// `BTreeSet` iteration is ordered.
#[inline]
pub fn jaccard<A: AsRef<str>, B: AsRef<str>>(a: &[A], b: &[B]) -> f64 {
    let (inter, _, _) = sorted_merge_stats(a, b);
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

/// Evaluate territory claims against a preloaded [`super::confirm::Confirmed`]
/// slice using a single `O(A + B)` sorted merge pass per schema.
pub(crate) fn claimed_territory_in<'a>(
    confirmed: &'a [super::confirm::Confirmed],
    knowledge_members: &[String],
) -> Option<(i64, &'a str)> {
    for s in confirmed {
        let (inter_len, a_subset_of_b, b_subset_of_a) =
            sorted_merge_stats(knowledge_members, &s.knowledge_members);
        let union = knowledge_members.len() + s.knowledge_members.len() - inter_len;
        let j_knowledge = if union == 0 {
            0.0
        } else {
            inter_len as f64 / union as f64
        };
        if a_subset_of_b
            || (!s.knowledge_members.is_empty() && b_subset_of_a)
            || j_knowledge >= JACCARD_IDENTITY
            || (s.members.len() != s.knowledge_members.len()
                && jaccard(knowledge_members, &s.members) >= JACCARD_IDENTITY)
        {
            return Some((s.id, s.name.as_str()));
        }
    }
    None
}

/// Territory checks: a candidate whose members sit inside — or fully
/// cover — an existing schema's knowledge members IS that schema,
/// not a new concept; both orientations dilute or tighten past the
/// J >= 0.7 identity rule, so they are pinned explicitly here.
/// Drifted/partial shapes (some overlap, some not) stay with Jaccard.
/// Claimed territory frees only via prune/archive — the v0.14
/// adaptation owns the retire path (decision 76); nothing in the
/// confirm covenant un-claims it.
/// NOTE: Strict subset rejection (Item 3) is intentionally active in v0.13.0
/// to prevent duplicate promotion; hierarchical sub-schemas (permitting
/// child concepts inside parent territories) remain pending for v0.14.0.
///
/// Returns `Some((schema_id, schema_name))` if `knowledge_members` (the
/// candidate's members with `schema:` refs filtered out) is a subset of a
/// confirmed schema's knowledge members, a superset of them, or matches at
/// [`JACCARD_IDENTITY`] — the Jaccard itself runs over the candidate's
/// knowledge members against the confirmed schema's full member set,
/// exactly as confirm has always scored it.
pub(crate) fn claimed_territory(
    conn: &Connection,
    knowledge_members: &[String],
) -> Result<Option<(i64, String)>> {
    let confirmed = super::confirm::confirmed_schemas(conn)?;
    Ok(
        claimed_territory_in(&confirmed, knowledge_members)
            .map(|(id, name)| (id, name.to_string())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::schemas::confirm::Confirmed;

    fn mk_confirmed(id: i64, name: &str, members: &[&str]) -> Confirmed {
        let mut sorted: Vec<String> = members.iter().map(|s| (*s).to_string()).collect();
        sorted.sort();
        let knowledge_members = sorted
            .iter()
            .filter(|m| !m.starts_with("schema:") && !m.starts_with("code:"))
            .cloned()
            .collect();
        Confirmed {
            id,
            name: name.to_string(),
            members: sorted,
            knowledge_members,
        }
    }

    #[test]
    fn test_gates_pass_evaluation() {
        assert!(gates_pass(0.5, 3, 0));
        assert!(gates_pass(0.8, 5, 2));
        assert!(!gates_pass(0.49, 3, 0));
        assert!(!gates_pass(0.5, 2, 0));
        assert!(!gates_pass(0.5, 3, -1));

        let failed = failed_gates(0.4, 2, 0);
        assert_eq!(failed, vec!["density", "stability"]);
    }

    #[test]
    fn jaccard_matches_sorted_merge_semantics_across_string_and_str_slices() {
        assert!((jaccard(&["a", "b"], &["b", "c"]) - 1.0 / 3.0).abs() < 1e-9);
        assert!((jaccard(&["a"], &["a"]) - 1.0).abs() < 1e-9);
        // Existing identity rule: two empty sets score 0, not 1.
        assert_eq!(jaccard::<&str, &str>(&[], &[]), 0.0);

        let owned_a = vec!["decision:1".to_string(), "decision:3".to_string()];
        let owned_b = vec!["decision:2".to_string(), "decision:3".to_string()];
        assert!((jaccard(&owned_a, &owned_b) - 1.0 / 3.0).abs() < 1e-9);
        assert!((jaccard(&owned_a, &["decision:1", "decision:3"]) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn claimed_territory_single_pass_handles_disjoint_subset_superset_and_partial_overlap() {
        let confirmed = vec![
            mk_confirmed(
                10,
                "core-pack",
                &[
                    "code:99",
                    "decision:1",
                    "decision:2",
                    "decision:3",
                    "decision:4",
                ],
            ),
            mk_confirmed(20, "code-only", &["code:1", "code:2"]),
        ];

        // Disjoint -> None (also verifies code-only schema with empty knowledge_members does not claim).
        let disjoint = vec![
            "decision:7".to_string(),
            "decision:8".to_string(),
            "decision:9".to_string(),
        ];
        assert_eq!(claimed_territory_in(&confirmed, &disjoint), None);

        // Strict subset (2 of 4 knowledge members, Jaccard 0.5 < 0.7) -> claimed.
        let subset = vec!["decision:1".to_string(), "decision:3".to_string()];
        assert_eq!(
            claimed_territory_in(&confirmed, &subset),
            Some((10, "core-pack"))
        );

        // Strict superset (6 notes covering all 4 knowledge members, Jaccard 4/6 = 0.66 < 0.7) -> claimed.
        let superset = vec![
            "decision:1".to_string(),
            "decision:2".to_string(),
            "decision:3".to_string(),
            "decision:4".to_string(),
            "decision:5".to_string(),
            "decision:6".to_string(),
        ];
        assert_eq!(
            claimed_territory_in(&confirmed, &superset),
            Some((10, "core-pack"))
        );

        // Partial overlap below 0.7 (3 shared out of 5 union = 0.6) -> None.
        let partial_low = vec![
            "decision:1".to_string(),
            "decision:2".to_string(),
            "decision:3".to_string(),
            "decision:9".to_string(),
        ];
        assert_eq!(claimed_territory_in(&confirmed, &partial_low), None);

        // Partial overlap >= 0.7 (4 shared out of 5 union = 0.8, neither subset nor superset).
        let five_schema = vec![mk_confirmed(
            30,
            "five-pack",
            &[
                "decision:1",
                "decision:2",
                "decision:3",
                "decision:4",
                "decision:5",
            ],
        )];
        let partial_high = vec![
            "decision:1".to_string(),
            "decision:2".to_string(),
            "decision:3".to_string(),
            "decision:4".to_string(),
            "decision:6".to_string(),
        ];
        // 4 shared / 6 union = 0.666 -> None; 4 shared / 5 union is subset, so test 8/10 = 0.727:
        assert_eq!(claimed_territory_in(&five_schema, &partial_high), None);

        let eight_schema = vec![mk_confirmed(
            31,
            "eight-pack",
            &["d:1", "d:2", "d:3", "d:4", "d:5", "d:6", "d:7", "d:8"],
        )];
        let partial_j_pass: Vec<String> = ["d:1", "d:2", "d:3", "d:4", "d:5", "d:6", "d:7", "d:9"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        // 7 shared / 9 union = 0.777 >= 0.7, neither subset nor superset -> claimed!
        assert_eq!(
            claimed_territory_in(&eight_schema, &partial_j_pass),
            Some((31, "eight-pack"))
        );
    }
}
