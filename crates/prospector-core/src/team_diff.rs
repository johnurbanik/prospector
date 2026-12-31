//! `"Grill Us"` Multi-Perspective Team Graph Diffing & `SOKA` Blind-Spot Alignment.
//!
//! Turns independent teammate / peer proposals submitted over an ephemeral
//! `prospector share` tunnel into structured neuro-symbolic alignment:
//! 1. `diff_perspectives`: separates **Shared Bedrock** (consensus choices)
//!    from **Normative Value / Priority Clashes** (opposing choices framed as
//!    minimal tension clouds) and **Empirical Belief Cruxes** (deferred spikes
//!    or conflicting numeric estimates paired with a discriminating test).
//! 2. `soka_alignment`: computes Spearman rank correlation (`rho`) and
//!    per-criterion blind spots between self-stated priorities and blinded
//!    close-other (`SOKA`) rankings.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::elicitation::GuestProposal;
use crate::models::{DecisionStatus, ProspectGraph};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsensusItem {
    pub target_id: String,
    pub agreed_choice: String,
    pub supporters: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriorityClash {
    pub target_id: String,
    pub choice_a: String,
    pub proposers_a: Vec<String>,
    pub choice_b: String,
    pub proposers_b: Vec<String>,
    pub tension_prompt: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmpiricalCrux {
    pub target_id: String,
    pub competing_claims: Vec<String>,
    pub proposers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub numeric_spread: Vec<f64>,
    pub discriminating_test: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeamAlignmentReport {
    pub workspace_id: String,
    pub total_proposals: usize,
    pub distinct_proposers: usize,
    pub shared_bedrock: Vec<ConsensusItem>,
    pub value_clashes: Vec<PriorityClash>,
    pub empirical_cruxes: Vec<EmpiricalCrux>,
}

fn proposer_label(p: &GuestProposal, idx: usize) -> String {
    p.proposer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("guest-{}", idx + 1))
}

fn target_key(p: &GuestProposal) -> String {
    p.decision_id
        .as_deref()
        .or(p.probe_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            p.choice
                .as_deref()
                .and_then(|c| c.split_once('=').map(|(dim, _)| dim.trim().to_string()))
        })
        .unwrap_or_else(|| "general".into())
}

fn normalized_choice(p: &GuestProposal) -> String {
    if let Some(c) = p.choice.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return c.to_ascii_lowercase();
    }
    let ans = p.answer.trim();
    if ans.len() <= 48 && !ans.is_empty() {
        ans.to_ascii_lowercase()
    } else {
        ans.chars().take(48).collect::<String>().to_ascii_lowercase()
    }
}

fn extract_numbers(text: &str) -> Vec<f64> {
    let mut nums = Vec::new();
    for raw in text.split_whitespace() {
        let tok = raw.trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '(' | ')' | '[' | ']' | '"' | '\''));
        // Strip common trailing unit suffixes like `W`, `kW`, `ms`, `%` only when token starts with a digit or `-`+digit,
        // so alphanumeric identifiers like `IP67`, `R2`, `CRC32`, `S3` are NEVER misparsed as measurements.
        let b = tok.as_bytes();
        let starts_num = b.first().is_some_and(u8::is_ascii_digit)
            || (b.first() == Some(&b'-') && b.get(1).is_some_and(u8::is_ascii_digit));
        if !starts_num {
            continue;
        }
        let num_end = tok
            .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
            .unwrap_or(tok.len());
        let num_part = tok[..num_end].trim_end_matches('.');
        if let Ok(v) = num_part.parse::<f64>()
            && v.is_finite()
        {
            if (1990.0..=2099.0).contains(&v) && v.fract() == 0.0 {
                continue;
            }
            nums.push(v);
        }
    }
    nums
}

pub fn diff_perspectives(
    host_graph: &ProspectGraph,
    proposals: &[GuestProposal],
) -> TeamAlignmentReport {
    let active: Vec<&GuestProposal> = proposals
        .iter()
        .filter(|p| p.status != "rejected")
        .collect();

    let mut distinct_proposers_set = BTreeSet::new();
    let mut by_target: BTreeMap<String, Vec<(String, &GuestProposal)>> = BTreeMap::new();

    for (idx, p) in active.iter().enumerate() {
        let who = proposer_label(p, idx);
        distinct_proposers_set.insert(who.clone());
        by_target.entry(target_key(p)).or_default().push((who, *p));
    }

    // Map host locked decisions/morphology commitments as `"host"` votes!
    let mut host_choices: BTreeMap<String, String> = BTreeMap::new();
    for (dim, opt) in &host_graph.morphology_commitments.locked {
        host_choices.insert(dim.clone(), format!("{}={}", dim.to_ascii_lowercase(), opt.to_ascii_lowercase()));
    }
    for m in &host_graph.modules {
        for d in &m.decisions {
            if d.status == DecisionStatus::Locked
                && let Some(ref sel) = d.selected
            {
                host_choices.insert(d.id.clone(), sel.trim().to_ascii_lowercase());
            }
        }
    }

    let mut shared_bedrock = Vec::new();
    let mut value_clashes = Vec::new();
    let mut empirical_cruxes = Vec::new();

    for (target, entries) in by_target {
        let mut choice_voters: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut is_empirical_defer = false;
        let mut all_nums = Vec::new();
        let mut raw_claims = Vec::new();
        let mut all_voters = Vec::new();

        if let Some(hc) = host_choices.get(&target) {
            choice_voters.entry(hc.clone()).or_default().push("host".into());
            all_voters.push("host".into());
        }

        for (who, p) in &entries {
            if !all_voters.contains(who) {
                all_voters.push(who.clone());
            }
            let ch = normalized_choice(p);
            if ch.contains("defer_to_spike")
                || ch.contains("depends_on")
                || p.answer.to_ascii_lowercase().contains("measure")
                || p.answer.to_ascii_lowercase().contains("benchmark")
                || p.answer.to_ascii_lowercase().contains("not sure")
            {
                is_empirical_defer = true;
            }
            for n in extract_numbers(&p.answer) {
                if !all_nums.iter().any(|&x: &f64| (x - n).abs() <= 1e-9) {
                    all_nums.push(n);
                }
            }
            if !p.answer.trim().is_empty() {
                raw_claims.push(format!("{who}: {}", p.answer.trim()));
            }
            if !ch.is_empty() {
                let list = choice_voters.entry(ch).or_default();
                if !list.contains(who) {
                    list.push(who.clone());
                }
            }
        }

        let has_explicit_normative_clash = entries.iter().all(|(_, p)| {
            p.choice
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
        }) && choice_voters.len() >= 2;
        all_nums.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let has_numeric_disagreement = !has_explicit_normative_clash
            && all_nums.len() >= 2
            && all_nums.first().zip(all_nums.last()).is_some_and(|(lo, hi)| (hi - lo).abs() > 1e-6);

        if is_empirical_defer || has_numeric_disagreement {
            let test = if has_numeric_disagreement {
                format!(
                    "Run a bounded benchmark/measurement on `{target}` comparing {:.2} vs {:.2} before locking a team commitment.",
                    all_nums[0],
                    *all_nums.last().unwrap()
                )
            } else {
                format!(
                    "Run a time-boxed spike on `{target}` to settle the open empirical condition raised by {}.",
                    all_voters.join(", ")
                )
            };
            empirical_cruxes.push(EmpiricalCrux {
                target_id: target.clone(),
                competing_claims: raw_claims,
                proposers: all_voters,
                numeric_spread: all_nums,
                discriminating_test: test,
            });
            continue;
        }

        let mut ranked_choices: Vec<(String, Vec<String>)> = choice_voters.into_iter().collect();
        ranked_choices.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));

        if ranked_choices.len() == 1 && ranked_choices[0].1.len() >= 2 {
            shared_bedrock.push(ConsensusItem {
                target_id: target,
                agreed_choice: ranked_choices[0].0.clone(),
                supporters: ranked_choices[0].1.clone(),
            });
        } else if ranked_choices.len() >= 2 {
            let (ca, va) = &ranked_choices[0];
            let (cb, vb) = &ranked_choices[1];
            value_clashes.push(PriorityClash {
                target_id: target.clone(),
                choice_a: ca.clone(),
                proposers_a: va.clone(),
                choice_b: cb.clone(),
                proposers_b: vb.clone(),
                tension_prompt: format!(
                    "On `{target}`, [{}] favor `{ca}` while [{}] favor `{cb}` — identify which underlying priority or veto boundary takes precedence.",
                    va.join(", "),
                    vb.join(", ")
                ),
            });
        }
    }

    TeamAlignmentReport {
        workspace_id: host_graph.id.clone(),
        total_proposals: active.len(),
        distinct_proposers: distinct_proposers_set.len(),
        shared_bedrock,
        value_clashes,
        empirical_cruxes,
    }
}

// ---------------------------------------------------------------------------
// SOKA Stated-vs-Peer Blind-Spot Alignment
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SokaBlindSpot {
    pub item: String,
    pub self_rank: usize,
    pub peer_mean_rank: f64,
    /// Positive means peers rank this higher (closer to 1) than self; negative means self ranks higher than peers.
    pub rank_gap: f64,
    pub direction: String,
    pub reflection_prompt: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SokaAlignmentReport {
    pub item_count: usize,
    pub peer_count: usize,
    pub spearman_rho: f64,
    pub blind_spots: Vec<SokaBlindSpot>,
}

/// Compute Spearman rank correlation (`rho`) and major evaluative blind spots
/// (`|self_rank - peer_mean_rank| >= 1.5`) between `self_ranking` (1-indexed
/// most-important-first) and one or more blinded `peer_rankings`.
pub fn soka_alignment(
    self_ranking: &[String],
    peer_rankings: &[Vec<String>],
) -> Result<SokaAlignmentReport, String> {
    if self_ranking.len() < 2 {
        return Err("Supply at least 2 ranked items in self_ranking.".into());
    }
    if peer_rankings.is_empty() {
        return Err("Supply at least 1 peer ranking.".into());
    }
    let n = self_ranking.len();
    let mut peer_means = Vec::with_capacity(n);

    for item in self_ranking {
        let mut sum = 0.0;
        let mut cnt = 0usize;
        for pr in peer_rankings {
            if let Some(pos) = pr.iter().position(|x| x.eq_ignore_ascii_case(item)) {
                sum += (pos + 1) as f64;
                cnt += 1;
            }
        }
        if cnt == 0 {
            return Err(format!("Item '{item}' was missing from all peer rankings."));
        }
        peer_means.push(sum / cnt as f64);
    }

    // Rank the peer means (average tie ranks) for exact Spearman rho.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        peer_means[a]
            .partial_cmp(&peer_means[b])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut peer_ranks = vec![0.0; n];
    let mut i = 0;
    while i < n {
        let mut j = i + 1;
        while j < n && (peer_means[order[j]] - peer_means[order[i]]).abs() <= 1e-9 {
            j += 1;
        }
        let avg_rank = (i + 1 + j) as f64 / 2.0;
        for &idx in &order[i..j] {
            peer_ranks[idx] = avg_rank;
        }
        i = j;
    }

    let mean_r = (n as f64 + 1.0) / 2.0;
    let mut num = 0.0;
    let mut den_s = 0.0;
    let mut den_p = 0.0;
    for (idx, &pr) in peer_ranks.iter().enumerate() {
        let ds = (idx + 1) as f64 - mean_r;
        let dp = pr - mean_r;
        num += ds * dp;
        den_s += ds * ds;
        den_p += dp * dp;
    }
    let denom = (den_s * den_p).sqrt();
    let rho = if denom <= 1e-12 {
        0.0
    } else {
        ((num / denom).clamp(-1.0, 1.0) * 1e4).round() / 1e4
    };

    let mut blind_spots = Vec::new();
    for (idx, item) in self_ranking.iter().enumerate() {
        let s_rank = idx + 1;
        let p_mean = (peer_means[idx] * 100.0).round() / 100.0;
        let gap = ((s_rank as f64 - p_mean) * 100.0).round() / 100.0;
        if gap.abs() >= 1.5 {
            let direction = if gap > 0.0 {
                "underweighted_by_self"
            } else {
                "overweighted_by_self"
            };
            let prompt = if gap > 0.0 {
                format!(
                    "Close others rank '{item}' higher (#{p_mean:.1}) than your self-ranking (#{s_rank}) — check whether revealed habits depend on '{item}' more than stated."
                )
            } else {
                format!(
                    "You rank '{item}' at #{s_rank} while close others observe #{p_mean:.1} — check whether '{item}' is an aspirational goal rather than an active constraint."
                )
            };
            blind_spots.push(SokaBlindSpot {
                item: item.clone(),
                self_rank: s_rank,
                peer_mean_rank: p_mean,
                rank_gap: gap,
                direction: direction.into(),
                reflection_prompt: prompt,
            });
        }
    }

    Ok(SokaAlignmentReport {
        item_count: n,
        peer_count: peer_rankings.len(),
        spearman_rho: rho,
        blind_spots,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ProspectGraph, WorkspacePhase};

    fn empty_graph() -> ProspectGraph {
        ProspectGraph {
            id: "team-1".into(),
            title: "Team".into(),
            domain_id: "hardware-design".into(),
            vision_statement: String::new(),
            non_goals: vec![],
            phase: WorkspacePhase::PossibilitySpace,
            resource_borders: vec![],
            modules: vec![],
            seams: vec![],
            morphology: None,
            morphology_commitments: Default::default(),
            temporal_links: vec![],
            scenarios: vec![],
            probe_history: vec![],
            ordered_checks: vec![],
            declined_border_ids: Default::default(),
            board_nodes: vec![],
            board_edges: vec![],
            board_initialized: false,
            board_synced_sources: Default::default(),
            board_synced_states: Default::default(),
            board_messages: vec![],
        }
    }

    #[test]
    fn partitions_team_proposals_into_bedrock_clashes_and_empirical_cruxes() {
        let mut g = empty_graph();
        g.morphology_commitments
            .locked
            .insert("radio".into(), "lora_915".into());
        let proposals = vec![
            GuestProposal {
                id: "p1".into(),
                probe_id: None,
                decision_id: Some("radio".into()),
                answer: "Agree on LoRa".into(),
                choice: Some("radio=lora_915".into()),
                proposer: Some("alice".into()),
                status: "pending".into(),
                submitted_at_revision: 1,
            },
            GuestProposal {
                id: "p2".into(),
                probe_id: None,
                decision_id: Some("enclosure".into()),
                answer: "Use rugged IP67".into(),
                choice: Some("prefer_a".into()),
                proposer: Some("alice".into()),
                status: "pending".into(),
                submitted_at_revision: 1,
            },
            GuestProposal {
                id: "p3".into(),
                probe_id: None,
                decision_id: Some("enclosure".into()),
                answer: "Use light IP65".into(),
                choice: Some("prefer_b".into()),
                proposer: Some("bob".into()),
                status: "pending".into(),
                submitted_at_revision: 1,
            },
            GuestProposal {
                id: "p4".into(),
                probe_id: None,
                decision_id: Some("battery_cold".into()),
                answer: "Peak capacity is 64 W at -15C".into(),
                choice: None,
                proposer: Some("alice".into()),
                status: "pending".into(),
                submitted_at_revision: 1,
            },
            GuestProposal {
                id: "p5".into(),
                probe_id: None,
                decision_id: Some("battery_cold".into()),
                answer: "Datasheet says 80 W continuous".into(),
                choice: None,
                proposer: Some("bob".into()),
                status: "pending".into(),
                submitted_at_revision: 1,
            },
        ];

        let rep = diff_perspectives(&g, &proposals);
        assert_eq!(rep.shared_bedrock.len(), 1);
        assert_eq!(rep.shared_bedrock[0].target_id, "radio");
        assert_eq!(rep.value_clashes.len(), 1);
        assert_eq!(rep.value_clashes[0].target_id, "enclosure");
        assert_eq!(rep.empirical_cruxes.len(), 1);
        assert_eq!(rep.empirical_cruxes[0].target_id, "battery_cold");
    }

    #[test]
    fn computes_soka_spearman_rho_and_blind_spots() {
        let self_r = vec![
            "autonomy".into(),
            "novelty".into(),
            "stability".into(),
            "recognition".into(),
        ];
        let peers = vec![
            vec![
                "stability".into(),
                "autonomy".into(),
                "recognition".into(),
                "novelty".into(),
            ],
            vec![
                "stability".into(),
                "autonomy".into(),
                "novelty".into(),
                "recognition".into(),
            ],
        ];
        let rep = soka_alignment(&self_r, &peers).unwrap();
        assert!(rep.spearman_rho > -1.0 && rep.spearman_rho < 1.0);
        assert!(rep.blind_spots.iter().any(|b| b.item == "stability" && b.direction == "underweighted_by_self"));
    }
}
