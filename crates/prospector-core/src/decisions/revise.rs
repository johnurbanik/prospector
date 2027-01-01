use super::*;
use crate::{
    elicitation::ElicitationSessionState as Session,
    joint::{JointRequest, JointStatus, preview_joint},
    menu::{self, MenuSpec},
    models::{ProspectGraph, ResourceBorder},
    workspace_solver::refresh_border_label,
};
use std::collections::BTreeSet;

/// Host-proposed changes. Omissions preserve the current record. Facts are
/// upserts. Only a named withdrawal can retract a fact.
#[derive(Clone, Default, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Patch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claims: Option<Vec<Claim>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advice_claims: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<OutcomeReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub objective: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commitment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_test: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owners: Option<Vec<OwnerChoice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<Check>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_check: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contingencies: Option<Vec<Contingency>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub menu: Option<MenuSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<JointRequest>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<Fact>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub withdraw: Vec<String>,
}

pub fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 96
        || matches!(id, "__proto__" | "constructor" | "prototype")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("Use a short ID with letters, numbers, dots, underscores or hyphens.".into());
    }
    Ok(())
}

fn unique<'a>(ids: impl IntoIterator<Item = &'a String>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for id in ids {
        validate_id(id)?;
        if !seen.insert(id) {
            return Err(format!("Duplicate ID '{id}'."));
        }
    }
    Ok(())
}

fn validate_as_of(date: &str) -> Result<(), String> {
    let bytes = date.as_bytes();
    let valid_prefix = bytes.len() >= 10
        && bytes.len() <= 32
        && bytes.iter().all(|b| b.is_ascii() && !b.is_ascii_control())
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
        && (bytes.len() == 10 || matches!(bytes[10], b'T' | b' '));
    if !valid_prefix {
        return Err("Use an ISO-8601 date for as_of (e.g. 2026-06-03).".into());
    }
    let month: u8 = date[5..7].parse().unwrap_or(0);
    let day: u8 = date[8..10].parse().unwrap_or(0);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err("Use a valid calendar date for as_of (YYYY-MM-DD).".into());
    }
    Ok(())
}

impl Fact {
    pub fn validate(&self) -> Result<(), String> {
        validate_id(&self.id)?;
        if self.withdrawn || self.revision != 0 {
            return Err(
                "Use withdraw to retract evidence. The workspace assigns revisions.".into(),
            );
        }
        if let Some(date) = &self.as_of {
            validate_as_of(date)?;
        }
        if let Some(target) = &self.supersedes {
            validate_id(target)?;
            if target == &self.id {
                return Err(format!("Evidence '{}' cannot supersede itself.", self.id));
            }
        }
        unique(&self.conflicts_with)?;
        if self.conflicts_with.iter().any(|peer| peer == &self.id) {
            return Err(format!(
                "Evidence '{}' cannot conflict with itself.",
                self.id
            ));
        }
        if self.text.trim().is_empty() {
            return Err(format!("Give '{}' a concise claim and source.", self.id));
        }
        if matches!(self.kind, Kind::Supplied | Kind::Observed)
            && (self.quote.trim().is_empty() || self.source.trim().is_empty())
        {
            return Err(format!(
                "Give '{}' a source and verbatim excerpt, or mark it as an assumption.",
                self.id
            ));
        }
        if !matches!(
            self.quality.as_str(),
            "" | "unknown"
                | "exact"
                | "hard_bound"
                | "estimate"
                | "point"
                | "sample"
                | "first_crossing"
                | "above_through"
        ) {
            return Err(format!("Unknown evidence quality for '{}'.", self.id));
        }
        if self
            .upper
            .is_some_and(|hi| !hi.is_finite() || self.value.is_none_or(|lo| hi < lo))
            || self
                .value
                .is_some_and(|lo| !lo.is_finite() || self.unit.trim().is_empty())
        {
            return Err(format!("Invalid range or missing unit for '{}'.", self.id));
        }
        Ok(())
    }
}

/// A partial provider patch inherits unmentioned checks. Validate its
/// branches against the merged set before accepting a proposal or replay.
pub fn validate_contingencies<'a>(
    branches: &[Contingency],
    checks: impl IntoIterator<Item = &'a str>,
) -> Result<(), &'static str> {
    if branches.is_empty() {
        return Ok(());
    }
    let ids: BTreeSet<_> = checks.into_iter().collect();
    if ids.is_empty() {
        return Err("Provide checks for conditional recommendations.");
    }
    for (i, branch) in branches.iter().enumerate() {
        if branch.when.len() != ids.len()
            || ids.iter().any(|id| !branch.when.contains_key(*id))
            || branches[..i].iter().any(|c| c.when == branch.when)
        {
            return Err(
                "Each contingency needs a distinct outcome map covering every existing and new check ID exactly once. If unsure, omit contingencies and give a recommendation and next_test.",
            );
        }
        for text in [&branch.recommendation, &branch.next_test] {
            if text.trim().is_empty() {
                return Err("Each outcome needs a nonempty recommendation and next test.");
            }
        }
    }
    Ok(())
}

impl Patch {
    /// A commitment is a distinct, explicit owner act. Preview adoption
    /// cannot smuggle a change to it into a factual edit.
    fn validate(&self, action: &str) -> Result<(), String> {
        if self.outcome.is_some()
            && (action != "decide"
                || *self
                    != Self {
                        outcome: self.outcome.clone(),
                        ..Default::default()
                    })
        {
            return Err("Record an actual outcome alone using decide on an existing claim.".into());
        }
        let valid = match action {
            "commit" => {
                self.commitment
                    .as_ref()
                    .is_some_and(|s| !s.trim().is_empty())
                    && *self
                        == Self {
                            commitment: self.commitment.clone(),
                            ..Default::default()
                        }
            }
            "prioritize" => {
                self.priority.is_some()
                    && *self
                        == Self {
                            priority: self.priority.clone(),
                            ..Default::default()
                        }
            }
            "correct" => {
                !self.facts.is_empty()
                    && *self
                        == Self {
                            facts: self.facts.clone(),
                            ..Default::default()
                        }
            }
            "withdraw" => {
                !self.withdraw.is_empty()
                    && *self
                        == Self {
                            withdraw: self.withdraw.clone(),
                            ..Default::default()
                        }
            }
            "decide" | "create" | "adopt" | "preview" => {
                self.commitment.is_none() && *self != Self::default()
            }
            _ => false,
        };
        if !valid {
            if action == "correct" && self.commitment.is_none() {
                return Err("Use correct with facts alone. Use decide to revise the facts and advice in one change.".into());
            }
            return Err(format!(
                "Invalid or empty patch for {action}. Only an explicit commit may replace a commitment."
            ));
        }
        unique(self.facts.iter().map(|f| &f.id).chain(&self.withdraw))?;
        for fact in &self.facts {
            fact.validate()?;
        }
        if self.joint.is_some() && self.menu.is_some() {
            return Err("Use one cost model per change.".into());
        }
        Ok(())
    }
}

impl Decision {
    /// The display scope for an imported graph follows its effective limits.
    /// A later owner-written scope remains independent of this projection.
    pub fn graph_scope(graph: &ProspectGraph) -> String {
        let mut constraints = graph
            .non_goals
            .iter()
            .map(|s| format!("Exclude {s}."))
            .collect::<Vec<_>>();
        for b in &graph.resource_borders {
            let kind = if b.provisional {
                "Provisional"
            } else if b.hard_limit {
                "Hard"
            } else {
                "Elastic"
            };
            let mut description =
                format!("{kind} limit on {} is {} {}.", b.label, b.ceiling, b.unit);
            if !b.hard_limit
                && let Some(limit) = b.stretch_ceiling
            {
                description.push_str(&format!(" Stretch limit is {limit} {}.", b.unit));
            }
            constraints.push(description);
        }
        constraints.join(" ")
    }

    fn update(&mut self, patch: &Patch) {
        macro_rules! replace {
            ($($name:ident),*)=>{$(if let Some(value)=&patch.$name {self.$name=value.clone()})*}
        }
        replace!(
            objective,
            priority,
            recommendation,
            rationale,
            scope,
            next_test,
            depends_on,
            sources,
            owners,
            reasoning,
            claims,
            advice_claims,
            checks,
            primary_check,
            contingencies
        );
        if patch.checks.is_some()
            && patch.primary_check.is_none()
            && !self.checks.iter().any(|c| c.id == self.primary_check)
        {
            self.primary_check.clear();
        }
        if let Some(menu) = &patch.menu {
            self.menu = Some(menu.clone());
            self.joint = None;
            self.witness = None;
        } else if let Some(joint) = &patch.joint {
            self.joint = Some(joint.clone());
            self.menu = None;
            self.comparison = None;
        }
        for id in patch
            .facts
            .iter()
            .map(|f| f.id.clone())
            .chain(
                self.claims
                    .iter()
                    .flat_map(|claim| claim.facts.iter().cloned()),
            )
            .chain(self.checks.iter().flat_map(|c| c.rule.references()))
        {
            if !self.sources.contains(&id) {
                self.sources.push(id)
            }
        }
    }

    /// Shared with portable validation so a replay cannot silently retain
    /// an owner commitment after its support or scope changes.
    pub fn invalidates(
        &self,
        prior: &Self,
        changed: &[String],
        graph_change: bool,
        history: &History,
    ) -> bool {
        let effective: Vec<String> = history
            .effective_changes(changed)
            .into_iter()
            .filter(|id| !history.is_purely_auxiliary(id, prior.revision))
            .collect();
        let non_aux_sources_changed = self
            .sources
            .iter()
            .filter(|id| !history.is_purely_auxiliary(id, prior.revision))
            .ne(prior
                .sources
                .iter()
                .filter(|id| !history.is_purely_auxiliary(id, prior.revision)));
        prior.advice_uses_changes(&effective)
            || self.advice_claims != prior.advice_claims
            || self.priority != prior.priority
            || self.depends_on != prior.depends_on
            || self.objective != prior.objective
            || self.scope != prior.scope
            || self.checks != prior.checks
            || prior.claims.iter().any(|c| !self.claims.contains(c))
            || non_aux_sources_changed
            || self.owners != prior.owners
            || self.menu != prior.menu
            || self.joint != prior.joint
            || graph_change
            // A correction made on a child can also change an ancestor.
            // Decision links refer to the whole parent, even when the
            // child's local prediction is outside the advice scope.
            || (!self.advice_claims.is_empty()
                && !effective.is_empty()
                && !self.depends_on.is_empty()
                && {
                    let reopened = history.reopened_from_changes(&effective, false);
                    self.depends_on.iter().any(|p| reopened.contains(p))
                })
    }

    fn outdated(&mut self) {
        if self.commitment.is_some() {
            self.status = Status::NeedsReview
        }
        // Preserve prior reasoning in its immutable revision. It must not leak
        // back into the latest answer, provider context or executable export.
        self.stale = true;
        self.active_condition = None;
        self.contingencies.clear();
        self.recommendation.clear();
        self.rationale.clear();
        self.next_test.clear();
        self.reasoning = ReasoningInput::default();
        self.selection = Selection::default();
        self.menu = None;
        self.joint = None;
        self.comparison = None;
        self.witness = None;
    }

    fn apply_contingencies(&mut self) -> Result<(), String> {
        let was_conditional = self.active_condition.take().is_some();
        validate_contingencies(
            &self.contingencies,
            self.results.iter().map(|r| r.id.as_str()),
        )?;
        for (i, branch) in self.contingencies.iter().enumerate() {
            if self
                .results
                .iter()
                .all(|r| branch.when[&r.id] == r.evaluation.status)
            {
                self.active_condition = Some(i);
                self.recommendation.clone_from(&branch.recommendation);
                self.next_test.clone_from(&branch.next_test);
                self.stale = false;
            }
        }
        if self.active_condition.is_none() && was_conditional {
            self.recommendation.clear();
            self.next_test.clear();
            self.stale = true;
        }
        Ok(())
    }

    /// Advice that is still provisional, rather than an earlier plan whose
    /// support was lost. Derived from saved versions so a portable replay
    /// reaches the same answer as the live edit. Cost models and graph
    /// comparisons keep their full evidence gate.
    fn is_open_proposal(&self, history: &History) -> bool {
        if self.stale
            || self.commitment.is_some()
            || self.menu.is_some()
            || self.joint.is_some()
            || self.recommendation.trim().is_empty()
            || self
                .open_advice_claim()
                .is_none_or(|r| r.status != ClaimStatus::Unresolved)
        {
            return false;
        }
        let mut earlier = history
            .decisions
            .get(&self.id)
            .into_iter()
            .flatten()
            .filter(|d| d.revision < self.revision)
            .peekable();
        // A branch selected after a correction is not newly written advice.
        if self.active_condition.is_some() {
            return earlier.peek().is_none();
        }
        // Once the same advice has stood without an open claim, losing that
        // support invalidates it.
        !earlier.any(|d| {
            d.recommendation == self.recommendation && d.open_advice_claim().is_none()
        })
    }

    pub fn evaluate(&mut self, history: &History, graph: &ProspectGraph) -> Result<(), String> {
        self.comparison = None;
        self.witness = None;
        self.results = self
            .checks
            .iter()
            .map(|c| {
                history
                    .reusable_check(&self.id, self.revision, c)
                    .cloned()
                    .unwrap_or_else(|| history.evaluate(c))
            })
            .collect();
        self.apply_contingencies()?;
        self.evaluate_claims(history)?;
        if let Some(result) = self.open_advice_claim() {
            let next_test = format!(
                "Review the evidence for ‘{}’ before relying on this prediction.",
                result.id
            );
            if self.is_open_proposal(history) {
                if self.next_test.trim().is_empty() {
                    self.next_test = next_test;
                }
            } else {
                let branches = std::mem::take(&mut self.contingencies);
                // Keep the request needed to replay a graph limit adoption.
                // Its witness stays hidden while the decision needs review.
                let joint = self.joint.take();
                let menu = self.menu.take();
                if let Some(spec) = &menu {
                    menu::compare(spec)?;
                }
                self.outdated();
                self.menu = menu;
                self.joint = joint;
                self.contingencies = branches;
                self.next_test = next_test;
            }
        }
        if self.stale && self.next_test.is_empty() {
            use crate::calculation::Status as Verdict;
            self.next_test = if let Some(c) = self
                .results
                .iter()
                .find(|c| c.evaluation.status == Verdict::Failed)
            {
                format!(
                    "Compare a revised alternative against ‘{}’ while holding every other constraint fixed.",
                    c.label
                )
            } else if let Some(c) = self
                .results
                .iter()
                .find(|c| c.evaluation.status != Verdict::Met)
            {
                format!(
                    "Resolve the missing support for ‘{}’ and rerun the check.",
                    c.label
                )
            } else if !self.depends_on.is_empty() {
                format!(
                    "Confirm that the plan still works with the revised {} decision.",
                    self.depends_on.join(", ")
                )
            } else {
                "Compare the earlier choice against the revised priority and available evidence."
                    .into()
            };
        }
        if !self.stale {
            self.comparison = self.menu.as_ref().map(menu::compare).transpose()?;
            self.witness = self.joint.as_ref().map(|j| preview_joint(graph, j));
        }
        self.select()
    }

    pub fn validate_links(&self, history: &History) -> Result<(), String> {
        if self.objective.trim().is_empty() {
            return Err("A new decision needs an objective.".into());
        }
        unique(&self.depends_on)?;
        unique(&self.sources)?;
        unique(self.checks.iter().map(|c| &c.id))?;
        self.validate_claims()?;
        if !self.primary_check.is_empty() && !self.checks.iter().any(|c| c.id == self.primary_check)
        {
            return Err("The primary check must identify a check on this decision.".into());
        }
        if self.checks.iter().any(|c| c.label.trim().is_empty()) {
            return Err("Name each check.".into());
        }
        for check in &self.checks {
            for fid in check.rule.references() {
                if history.fact(&fid).is_some_and(|f| f.auxiliary) {
                    return Err(format!(
                        "Auxiliary fact '{fid}' cannot be referenced by check '{}'. Set auxiliary=false if it gates a check.",
                        check.id
                    ));
                }
            }
        }
        let advice_support = self.advice_support();
        for claim in &self.claims {
            if advice_support.contains(claim.id.as_str()) {
                for fid in &claim.facts {
                    if history.fact(fid).is_some_and(|f| f.auxiliary) {
                        return Err(format!(
                            "Auxiliary fact '{fid}' cannot support advice claim '{}'. Set auxiliary=false or exclude the claim from advice_claims.",
                            claim.id
                        ));
                    }
                }
            }
        }
        for id in &self.sources {
            if !history.evidence.contains_key(id) {
                return Err(format!(
                    "No evidence named '{id}'. Record it as unresolved if needed."
                ));
            }
            if let Some(fact) = history.fact(id) {
                for peer in &fact.conflicts_with {
                    if !history.evidence.contains_key(peer) {
                        return Err(format!(
                            "Conflicting evidence '{peer}' referenced by '{id}' does not exist."
                        ));
                    }
                }
                if let Some(target) = &fact.supersedes
                    && !history.evidence.contains_key(target)
                {
                    return Err(format!(
                        "Superseded evidence '{target}' referenced by '{id}' does not exist."
                    ));
                }
            }
        }
        let mut stack = self.depends_on.iter().collect::<Vec<_>>();
        let mut visited = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if id == &self.id {
                return Err(format!("Decision '{}' would depend on itself.", self.id));
            }
            if visited.insert(id) {
                let d = history
                    .decision(id)
                    .ok_or_else(|| format!("No decision named '{id}'."))?;
                stack.extend(&d.depends_on);
            }
        }
        Ok(())
    }
}

impl History {
    /// True iff `id` is currently marked `auxiliary` AND was never non-auxiliary
    /// at or before `prior_revision`, preventing load-bearing facts from dodging
    /// invalidation by being flipped to `auxiliary: true`.
    pub(super) fn is_purely_auxiliary(&self, id: &str, prior_revision: u64) -> bool {
        let Some(versions) = self.evidence.get(id) else {
            return false;
        };
        let Some(latest) = versions.last() else {
            return false;
        };
        if !latest.auxiliary {
            return false;
        }
        versions
            .iter()
            .rfind(|v| v.revision <= prior_revision)
            .is_none_or(|prev| prev.auxiliary)
    }

    /// Only a saved predecessor can supply a result. Portable replay builds
    /// an anonymous history and inline sessions are provided by the caller.
    fn reusable_check(&self, id: &str, revision: u64, check: &Check) -> Option<&Checked> {
        if self.workspace_id.is_empty() || self.workspace_id == "temporary" {
            return None;
        }
        let prior = self.decision(id)?;
        if prior.revision >= revision {
            return None;
        }
        let index = prior.checks.iter().position(|old| old == check)?;
        let result = prior.results.get(index)?;
        // Include withdrawn versions. Retraction, restoration and correction
        // each consume a new revision even if the number stays the same.
        (result.id == check.id
            && check.rule.references().iter().all(|key| {
                self.evidence
                    .get(key)
                    .and_then(|v| v.last())
                    .map(|f| &f.revision)
                    == result.inputs.get(key)
            }))
        .then_some(result)
    }

    fn update_facts(&mut self, patch: &Patch, revision: u64) -> Result<Vec<String>, String> {
        let mut changed = Vec::new();
        for id in &patch.withdraw {
            let mut fact = self
                .fact(id)
                .ok_or_else(|| format!("No active evidence named '{id}'."))?
                .clone();
            fact.withdrawn = true;
            fact.revision = revision;
            self.evidence.entry(id.clone()).or_default().push(fact);
            changed.push(id.clone());
        }
        for value in &patch.facts {
            let mut fact = value.clone();
            if let Some(old) = self.fact(&fact.id) {
                fact.revision = old.revision;
                if &fact == old {
                    continue;
                }
                if let (Some(old_date), Some(new_date)) = (&old.as_of, &fact.as_of)
                    && new_date < old_date
                    && fact.supersedes.is_none()
                {
                    return Err(format!(
                        "Refusing to overwrite newer dated evidence '{}' (as_of {old_date}) with older source (as_of {new_date}). Record it as a conflicting fact with conflicts_with or set supersedes to reconcile.",
                        fact.id
                    ));
                }
            }
            fact.revision = revision;
            changed.push(fact.id.clone());
            self.evidence.entry(fact.id.clone()).or_default().push(fact);
        }
        Ok(changed)
    }

    fn effective_changes(&self, changed: &[String]) -> Vec<String> {
        let mut all: BTreeSet<String> = changed.iter().cloned().collect();
        for key in changed {
            if let Some(versions) = self.evidence.get(key)
                && let Some(latest) = versions.last()
            {
                for peer in &latest.conflicts_with {
                    all.insert(peer.clone());
                }
                if let Some(target) = &latest.supersedes {
                    all.insert(target.clone());
                }
            }
        }
        for fact in self.facts() {
            if !fact.withdrawn
                && (fact.conflicts_with.iter().any(|p| all.contains(p))
                    || fact
                        .supersedes
                        .as_ref()
                        .is_some_and(|t| all.contains(t)))
            {
                all.insert(fact.id.clone());
            }
        }
        all.into_iter().collect()
    }

    fn reopened_from_changes(&self, changed: &[String], graph_change: bool) -> BTreeSet<String> {
        let effective = self.effective_changes(changed);
        let mut queue: Vec<&str> = Vec::new();
        let mut edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for d in self.current() {
            if d.advice_uses_changes(&effective)
                || (graph_change
                    && (d.joint.is_some()
                        || self
                            .changes
                            .first()
                            .is_some_and(|c| c.kind == "import" && c.decision_id == d.id)))
            {
                queue.push(&d.id);
            }
            for parent in &d.depends_on {
                edges.entry(parent).or_default().push(&d.id);
            }
        }
        let mut result = BTreeSet::new();
        while let Some(current) = queue.pop() {
            if result.insert(current.to_owned())
                && let Some(children) = edges.get(current)
            {
                queue.extend(children);
            }
        }
        result
    }

    fn record(&mut self, mut change: Change) {
        change.previous_focus = std::mem::replace(&mut self.focus, change.decision_id.clone());
        self.changes.push(change);
    }

    pub fn undo_target(&self) -> Option<&Change> {
        let reversed: BTreeSet<_> = self.changes.iter().filter_map(|c| c.reverses).collect();
        self.changes.iter().rev().find(|c| {
            c.revision > 1
                && c.reverses.is_none()
                && !reversed.contains(&c.revision)
                && !c.affected.is_empty()
                && matches!(
                    c.kind.as_str(),
                    "decide" | "adopt" | "correct" | "withdraw" | "prioritize" | "commit"
                )
        })
    }

    fn restore(&mut self, graph: &mut ProspectGraph, revision: u64) -> Result<(), String> {
        let target = self
            .undo_target()
            .ok_or("No earlier decision edit to undo.")?
            .clone();
        if let Some(change) = &target.choice {
            change.restore(graph, &target.decision_id)?;
        }
        if let Some(old) = &target.border {
            let border = graph
                .resource_borders
                .iter_mut()
                .find(|b| b.id == old.id)
                .ok_or("Missing previous limit.")?;
            *border = old.clone();
        }
        for id in &target.facts {
            let versions = self
                .evidence
                .get_mut(id)
                .ok_or("Missing evidence history.")?;
            let mut prior =
                if let Some(v) = versions.iter().rev().find(|v| v.revision < target.revision) {
                    v.clone()
                } else {
                    let mut f = versions.last().ok_or("Missing evidence version.")?.clone();
                    f.withdrawn = true;
                    f
                };
            prior.revision = revision;
            versions.push(prior);
        }
        for id in &target.affected {
            let versions = self.decisions.get(id).ok_or("Missing decision history.")?;
            let mut prior =
                if let Some(v) = versions.iter().rev().find(|v| v.revision < target.revision) {
                    v.clone()
                } else {
                    let mut d = versions.last().ok_or("Missing decision version.")?.clone();
                    d.archived = true;
                    d
                };
            prior.revision = revision;
            prior.evaluate(self, graph)?;
            self.decisions.entry(id.clone()).or_default().push(prior);
        }
        let focus = if self.decision(&target.previous_focus).is_some() {
            target.previous_focus
        } else {
            target.decision_id
        };
        self.record(Change {
            revision,
            kind: "undo".into(),
            decision_id: focus,
            affected: target.affected,
            facts: target.facts,
            summary: format!("Undid revision {}. {}", target.revision, target.summary),
            reverses: Some(target.revision),
            ..Default::default()
        });
        Ok(())
    }

    /// A graph-backed default scope follows its source limits. A custom
    /// scope continues to be managed by its owner.
    pub fn imported_scope(&self, graph: &ProspectGraph) -> Option<String> {
        let import = self.changes.first().filter(|c| c.kind == "import")?;
        let root = self.decision(&import.decision_id)?;
        (root.scope == Decision::graph_scope(graph)).then(|| import.decision_id.clone())
    }

    /// Apply the same dependency closure on a live edit and a portable
    /// replay. The caller supplies one evaluated focus and the changed
    /// sources. All other versions are derived from the preceding state.
    pub fn propagate_revision(
        &mut self,
        graph: &ProspectGraph,
        decision: Decision,
        changed: &[String],
        graph_change: bool,
        automatic_scope: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let id = decision.id.clone();
        let revision = decision.revision;
        let effective = self.effective_changes(changed);
        // Changing only the leading check, recording an initial owner commitment
        // without changing plan/evidence, or modifying only an auxiliary fact or
        // non-advice claim on the focused decision must not cascade reopenings
        // to downstream dependent decisions.
        let focus_reopens = self.decision(&id).is_some_and(|prior| {
            let primary_only = !graph_change && changed.is_empty() && {
                let mut comparable = prior.clone();
                comparable.primary_check.clone_from(&decision.primary_check);
                comparable.revision = revision;
                comparable == decision
            };
            let became_stale = !prior.stale && decision.stale;
            let became_needs_review =
                prior.status != Status::NeedsReview && decision.status == Status::NeedsReview;
            let commitment_replaced =
                prior.commitment.is_some() && decision.commitment != prior.commitment;
            !primary_only
                && (decision.invalidates(prior, &effective, graph_change, self)
                    || became_stale
                    || became_needs_review
                    || commitment_replaced
                    || decision.recommendation != prior.recommendation
                    || decision.active_condition != prior.active_condition)
        });

        let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut reopened_seeds: Vec<String> = Vec::new();
        let mut refreshed: BTreeSet<String> = BTreeSet::new();
        if focus_reopens {
            reopened_seeds.push(id.clone());
        }
        for d in self.current() {
            for parent in &d.depends_on {
                edges.entry(parent.clone()).or_default().push(d.id.clone());
            }
            if d.id == id {
                continue;
            }
            let d_effective: Vec<String> = effective
                .iter()
                .filter(|fid| !self.is_purely_auxiliary(fid, d.revision))
                .cloned()
                .collect();
            if graph_change
                && (d.joint.is_some()
                    || self
                        .changes
                        .first()
                        .is_some_and(|c| c.kind == "import" && c.decision_id == d.id))
            {
                reopened_seeds.push(d.id.clone());
            } else if d.sources.iter().any(|item| d_effective.contains(item)) {
                if d.advice_uses_changes(&d_effective) {
                    reopened_seeds.push(d.id.clone());
                } else {
                    refreshed.insert(d.id.clone());
                }
            }
        }
        let mut reopened: BTreeSet<String> = BTreeSet::new();
        while let Some(current) = reopened_seeds.pop() {
            if reopened.insert(current.clone())
                && let Some(children) = edges.get(&current)
            {
                reopened_seeds.extend(children.iter().cloned());
            }
        }
        let mut impacted: BTreeSet<String> = BTreeSet::from([id.clone()]);
        impacted.extend(reopened.iter().cloned());
        impacted.extend(refreshed.iter().cloned());

        self.decisions.entry(id.clone()).or_default().push(decision);
        for key in &impacted {
            if key == &id {
                continue;
            }
            let mut d = self
                .decision(key)
                .ok_or("Missing affected decision.")?
                .clone();
            d.revision = revision;
            let should_reopen = reopened.contains(key);
            // A lock or limit changes the feasible set. Check dependent
            // joint comparisons again and retire the old explanation.
            let joint = if graph_change && changed.is_empty() && should_reopen {
                d.joint.take()
            } else {
                None
            };
            if should_reopen {
                d.outdated();
            }
            if joint.is_some() {
                d.joint = joint;
                d.stale = false;
            }
            if automatic_scope == Some(key.as_str()) {
                d.scope = Decision::graph_scope(graph);
            }
            d.evaluate(self, graph)?;
            self.decisions.entry(key.clone()).or_default().push(d);
        }
        Ok(impacted.into_iter().collect())
    }

    /// Apply changes to a scratch copy. Keep unaffected versions byte-for-byte.
    fn apply(
        &mut self,
        graph: &mut ProspectGraph,
        id: &str,
        revision: u64,
        action: &str,
        patch: &Patch,
        intent: Intent,
    ) -> Result<(), String> {
        validate_id(id)?;
        if action == "undo" {
            return self.restore(graph, revision);
        }
        if action == "focus" {
            let d = self.decision(id).ok_or("Unknown decision.")?;
            self.record(Change {
                revision,
                kind: action.into(),
                decision_id: id.into(),
                summary: d.objective.clone(),
                ..Default::default()
            });
            return Ok(());
        }
        patch.validate(action)?;
        let old = self.decision(id).cloned();
        if old.is_none()
            && (!matches!(action, "create" | "decide" | "preview" | "adopt")
                || self.decisions.contains_key(id))
        {
            return Err("Choose a live decision or give a new one a fresh ID.".into());
        }
        let mut decision = old.clone().unwrap_or_else(|| Decision {
            id: id.into(),
            ..Default::default()
        });
        let changed = self.update_facts(patch, revision)?;
        let automatic_scope = if patch.joint.is_some() && matches!(action, "adopt" | "preview") {
            self.imported_scope(graph)
        } else {
            None
        };
        let border = if matches!(action, "adopt" | "preview") {
            patch
                .joint
                .as_ref()
                .map(|j| apply_limit(graph, j))
                .transpose()?
        } else {
            None
        };
        let previous_priority = decision.priority.clone();
        if let Some(report) = &patch.outcome {
            decision.record_outcome(report, revision)?;
        }
        decision.update(patch);
        decision.validate_links(self)?;
        let invalidates = old
            .as_ref()
            .is_some_and(|prior| decision.invalidates(prior, &changed, border.is_some(), self));
        let explains = patch
            .recommendation
            .as_ref()
            .is_some_and(|x| !x.trim().is_empty())
            || patch.reasoning.is_some();
        let inputs_only = old.as_ref().is_some_and(|prior| {
            !changed.is_empty()
                && prior.priority == decision.priority
                && prior.objective == decision.objective
                && prior.scope == decision.scope
                && prior.owners == decision.owners
                && prior.sources == decision.sources
                && prior.depends_on == decision.depends_on
                && prior.checks == decision.checks
                && prior.claims == decision.claims
                && prior.advice_claims == decision.advice_claims
                && prior.menu.is_none()
                && prior.joint.is_none()
                && patch.menu.is_none()
                && patch.joint.is_none()
                && changed.iter().all(|key| {
                    prior
                        .checks
                        .iter()
                        .any(|c| c.rule.references().contains(key))
                })
        });
        if invalidates {
            decision.outdated();
            if inputs_only && let Some(prior) = &old {
                decision.contingencies.clone_from(&prior.contingencies);
            }
            decision.update(patch);
            // A literal menu cannot be rebound automatically to a changed source.
            if patch.menu.is_none() {
                decision.menu = None
            }
            if patch.joint.is_none() {
                decision.joint = None
            }
        }
        if patch.contingencies.is_none() && patch.recommendation.is_some() && !inputs_only {
            decision.contingencies.clear();
            decision.active_condition = None;
        }
        if explains || patch.joint.is_some() || patch.menu.is_some() {
            decision.stale = false;
        }
        let mut choice = None;
        if let Some(value) = &patch.commitment {
            choice = ChoiceChange::apply(graph, id, value.trim())?;
            if choice.is_some() {
                // A tentative graph selection may have been displayed as advice.
                // Do not present the earlier option alongside the new lock.
                decision.recommendation.clear();
                decision.rationale.clear();
                decision.contingencies.clear();
                decision.active_condition = None;
            }
            decision.commitment = Some(value.trim().into());
            decision.status = Status::Committed;
        }
        if automatic_scope.as_deref() == Some(id) && patch.scope.is_none() {
            decision.scope = Decision::graph_scope(graph);
        }
        decision.intent = intent;
        decision.revision = revision;
        decision.evaluate(self, graph)?;
        let summary = if let Some(limit) = &border {
            format!("Adopted the verified change to {}.", limit.label)
        } else if let Some(report) = &patch.outcome {
            format!(
                "Outcome for {} — {}. {}",
                report.claim_id,
                report.verdict.label(),
                report.text
            )
        } else if let Some(c) = &patch.commitment {
            format!("Owner committed to {}.", c.trim())
        } else if previous_priority != decision.priority {
            format!(
                "Priority changed from ‘{}’ to ‘{}’.",
                previous_priority, decision.priority
            )
        } else if !changed.is_empty() {
            let revise = changed
                .iter()
                .map(|key| {
                    let v = &self.evidence[key];
                    if v[v.len() - 1].withdrawn {
                        format!("Withdrew {key}")
                    } else if v.len() > 1 {
                        format!("Corrected {key}")
                    } else {
                        format!("Added {key}")
                    }
                })
                .collect::<Vec<_>>();
            revise.join(". ")
        } else {
            decision.objective.clone()
        };
        let summary = if action == "adopt" && border.is_none() {
            format!("Adopted this scenario as the current input. {summary}")
        } else {
            summary
        };
        let affected = self.propagate_revision(
            graph,
            decision,
            &changed,
            border.is_some() || choice.is_some(),
            automatic_scope.as_deref(),
        )?;
        self.record(Change {
            revision,
            kind: action.into(),
            decision_id: id.into(),
            affected,
            facts: changed,
            summary,
            border,
            choice,
            ..Default::default()
        });
        Ok(())
    }
}

pub fn apply_limit(
    graph: &mut ProspectGraph,
    request: &JointRequest,
) -> Result<ResourceBorder, String> {
    let check = preview_joint(graph, request);
    if check.status != JointStatus::Repaired {
        return Err("Only a verified sufficient repair can be adopted.".into());
    }
    let new = check.passing_ceiling.ok_or("Missing verified ceiling.")?;
    let border = graph
        .resource_borders
        .iter_mut()
        .find(|b| b.id == request.border_id)
        .ok_or("Limit is missing.")?;
    let before = border.clone();
    if !border.hard_limit && border.stretch_ceiling.is_some() {
        border.stretch_ceiling = Some(new)
    } else {
        border.label = refresh_border_label(&border.label, border.ceiling, new);
        border.ceiling = new;
    }
    if preview_joint(graph, request).status != JointStatus::AlreadyFeasible {
        return Err("Adoption did not reproduce the preview.".into());
    }
    Ok(before)
}

impl Session {
    /// Apply one decision step in place on a scratch session (used by atomic
    /// `batch` to avoid O(N^2) full-session cloning).
    pub fn project_in_place(
        &mut self,
        id: &str,
        action: &str,
        patch: &Patch,
        intent: Intent,
    ) -> Result<(), String> {
        let revision = self.revision.checked_add(1).ok_or("Revision overflow.")?;
        self.decisions
            .apply(&mut self.graph, id, revision, action, patch, intent)?;
        if let Some(first) = self.decisions.changes.first()
            && let Some(root) = self.decisions.decision(&first.decision_id)
        {
            self.goal.clone_from(&root.objective);
        }
        Ok(())
    }

    /// Pure projection. Callers publish the scratch session using the original
    /// revision as a compare-and-swap token, or simply drop it after preview.
    pub fn project(
        &self,
        id: &str,
        action: &str,
        patch: &Patch,
        intent: Intent,
    ) -> Result<Self, String> {
        let mut next = self.clone();
        next.project_in_place(id, action, patch, intent)?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reuse_matching_predicates_and_input_versions_on_local_edits() {
        let mut history = History {
            workspace_id: "local".into(),
            ..Default::default()
        };
        let check = Check {
            id: "tail".into(),
            label: "Tail latency".into(),
            rule: Rule::NearestRank {
                percentile: "p".into(),
                threshold: "limit".into(),
            },
        };
        for id in ["p", "limit", "other"] {
            history.evidence.insert(
                id.into(),
                vec![Fact {
                    id: id.into(),
                    revision: 1,
                    ..Default::default()
                }],
            );
        }
        let original = Decision {
            id: "d".into(),
            revision: 1,
            checks: vec![check.clone()],
            results: vec![history.evaluate(&check)],
            ..Default::default()
        };
        history.decisions.insert("d".into(), vec![original]);
        history.evidence.get_mut("other").unwrap()[0].revision = 2;
        assert!(history.reusable_check("d", 2, &check).is_some());
        let mut changed = check.clone();
        changed.rule = Rule::NearestRank {
            percentile: "p".into(),
            threshold: "other".into(),
        };
        assert!(history.reusable_check("d", 2, &changed).is_none());
        for workspace in ["", "temporary"] {
            history.workspace_id = workspace.into();
            assert!(history.reusable_check("d", 2, &check).is_none());
        }
        history.workspace_id = "local".into();
        history.evidence.get_mut("limit").unwrap().push(Fact {
            id: "limit".into(),
            withdrawn: true,
            revision: 2,
            ..Default::default()
        });
        assert!(history.reusable_check("d", 2, &check).is_none());
    }

    /// The captured rival_models turn. An estimated range leaves a claim open
    /// and the rejected experiment is over budget. No earlier plan exists.
    const RIVALS: &str = r#"
        objective = "Which experiment comes next?"
        recommendation = "Run the lock trace next."
        rationale = "Ash and Dune survive and the trace separates them."
        next_test = "Record lock waits during a spike."
        facts = [
            {id="cpu",text="CPU",value=27.0,unit="percent",quality="point",source="Brief",quote="27 percent"},
            {id="birch",text="Birch",value=60.0,upper=85.0,unit="percent",quality="estimate",source="Brief",quote="60 to 85 percent"},
            {id="budget",text="Budget",value=5.0,unit="hours",quality="hard_bound",source="Brief",quote="5 hours"},
            {id="trace",text="Trace",value=3.0,unit="hours",quality="exact",source="Brief",quote="3 hours"},
            {id="swap",text="Swap",value=9.0,unit="hours",quality="exact",source="Brief",quote="9 hours"},
        ]
        checks = [
            {id="birch-excluded",label="Below Birch",rule={kind="compare",left={fact="cpu"},op="lt",right={fact="birch"}}},
            {id="trace-fits",label="Trace fits",rule={kind="compare",left={fact="trace"},op="le",right={fact="budget"}}},
            {id="swap-fits",label="Swap fits",rule={kind="compare",left={fact="swap"},op="le",right={fact="budget"}}},
        ]
        claims = [
            {id="birch-out",text="Birch does not fit.",checks=["birch-excluded"]},
            {id="affordable",text="The trace fits.",checks=["trace-fits"]},
        ]
    "#;

    fn patch(text: &str) -> Patch {
        toml::from_str(text).unwrap()
    }

    fn step(s: &Session, action: &str, patch: &Patch) -> Session {
        let mut next = s.project("main", action, patch, Intent::Advise).unwrap();
        // The store advances the revision when it saves.
        next.revision += 1;
        next
    }

    fn start(patch: &Patch) -> Session {
        let graph = crate::elicitation::seed_session_graph(None, "triage", "");
        step(&Session::new(graph, ""), "decide", patch)
    }

    fn main_decision(s: &Session) -> &Decision {
        s.decisions.decision("main").unwrap()
    }

    fn assert_proposed(s: &Session) {
        let d = main_decision(s);
        assert!(!d.stale);
        assert_eq!(d.recommendation, "Run the lock trace next.");
        assert!(!d.rationale.is_empty());
        let answer = s.decisions.answer("main", 200).unwrap();
        assert!(
            answer.contains(
                "Proposal for review while checks remain open — Run the lock trace next."
            ),
            "{answer}"
        );
        assert!(!answer.contains("earlier"), "{answer}");
        // Portable replay evaluates a saved version again before inserting it.
        let mut replay = d.clone();
        let mut prior = s.decisions.clone();
        prior.decisions.get_mut("main").unwrap().pop();
        replay.evaluate(&prior, &s.graph).unwrap();
        assert_eq!(&replay, d);
    }

    fn assert_retired(s: &Session) {
        let d = main_decision(s);
        assert!(d.stale);
        assert_eq!((d.recommendation.as_str(), d.rationale.as_str()), ("", ""));
    }

    #[test]
    fn first_advice_with_an_unresolved_claim_remains_a_proposal() {
        let first = start(&patch(RIVALS));
        let d = main_decision(&first);
        assert_eq!(
            d.open_advice_claim().unwrap().status,
            ClaimStatus::Unresolved
        );
        assert_eq!(d.next_test, "Record lock waits during a spike.");
        assert_proposed(&first);
        let noted = step(&first, "decide", &patch(r#"next_test = "Trace one spike.""#));
        assert_proposed(&noted);

        // Changed evidence still retires it. Undo brings it back.
        let withdrawn = step(&noted, "withdraw", &patch(r#"withdraw = ["cpu"]"#));
        assert_retired(&withdrawn);
        assert_proposed(&step(&withdrawn, "undo", &Patch::default()));

        // The captured second trial had an unusable unit behind its claim.
        let mut unsupported = patch(RIVALS);
        unsupported.facts[0].unit = "waits per second".into();
        let unsupported = start(&unsupported);
        assert_eq!(
            main_decision(&unsupported).results[0].evaluation.status,
            crate::calculation::Status::Unsupported
        );
        assert_proposed(&unsupported);

        // A branch written for the open outcome is labelled as well.
        let mut branch = patch(RIVALS);
        branch.contingencies = patch(
            r#"contingencies = [{when={birch-excluded="unresolved",trace-fits="met",swap-fits="failed"},recommendation="Run the lock trace next.",next_test="Trace one spike."}]"#,
        )
        .contingencies;
        assert_proposed(&start(&branch));
    }

    #[test]
    fn contradicted_or_previously_supported_advice_is_still_retired() {
        let mut refuted = patch(RIVALS);
        refuted.claims.as_mut().unwrap()[1].checks = vec!["swap-fits".into()];
        assert_retired(&start(&refuted));

        let mut supported = patch(RIVALS);
        supported.claims.as_mut().unwrap().remove(0);
        let supported = start(&supported);
        assert!(main_decision(&supported).open_advice_claim().is_none());
        for text in [
            r#"withdraw = ["trace"]"#,
            // Repeating the advice does not restore its lost support.
            "withdraw = [\"trace\"]\nrecommendation = \"Run the lock trace next.\"",
        ] {
            assert_retired(&step(&supported, "decide", &patch(text)));
        }
    }
}
