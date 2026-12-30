//! Read-only checks of one configuration under all modeled constraints.
//!
//! A preview keeps every other cap, all empirical constraints and every lock.
//! Raising one additive limit can only admit more configurations. The solver
//! minimizes its draw once, then checks both adjacent grid points with the
//! same constraints and allows a different configuration at each point.
//!
//! A menu must explicitly price every option on every border, including
//! zeroes. Fixed-only models need booked draws in matching units. The robust
//! claim uses all upper bounds, the optimistic claim all lower bounds.
//! Neither claim establishes whether the inputs describe the real system.
//! Missing coverage, changes coupled to a contingent deadline, unresolved
//! schedule risk and inconclusive numeric or search checks yield
//! [`JointStatus::Unsupported`]. Each search has a separate node budget of
//! [`EXACT_ENUMERATION_LIMIT`].

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::models::{DecisionStatus, ProspectGraph, ResourceBorder};
use crate::morphology::EXACT_ENUMERATION_LIMIT;
use crate::solvers::constraint_store::{ConstraintId, ConstraintKind, ConstraintStore, Model};
use crate::solvers::stnu::{LinkKind, check_dynamic_controllability};
use crate::workspace_solver::{
    can_bind_deadline, cap_id, compile_with_envelope, effective_temporal_links,
};

/// Applies to every border, including those that cannot change. The claim
/// is conditional on the stated additive bounds, never a measurement.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointClaim {
    #[default]
    Robust,
    Optimistic,
}

impl JointClaim {
    fn amount(self, (lower, upper): (f64, f64)) -> f64 {
        match self {
            Self::Robust => upper,
            Self::Optimistic => lower,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JointRequest {
    pub border_id: String,
    /// Positive increment from the existing effective cap, in its own unit.
    pub resolution: f64,
    /// Additional commitments. A request never unlocks or replaces a choice.
    pub locks: BTreeMap<String, String>,
    pub claim: JointClaim,
}

impl Default for JointRequest {
    fn default() -> Self {
        Self {
            border_id: String::new(),
            resolution: 1.0,
            locks: BTreeMap::new(),
            claim: JointClaim::Robust,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointStatus {
    AlreadyFeasible,
    Repaired,
    /// No assignment survives even after lifting the requested cap.
    Impossible,
    /// The inputs, coverage or search budget cannot substantiate a claim.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointTotal {
    pub border_id: String,
    pub unit: String,
    pub lower: f64,
    pub upper: f64,
    /// Enforced limit for this model (the stretch limit on elastic borders).
    pub ceiling: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointWitness {
    pub assignment: BTreeMap<String, String>,
    pub totals: Vec<JointTotal>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointResult {
    pub status: JointStatus,
    pub border_id: String,
    pub claim: JointClaim,
    pub resolution: f64,
    pub original_ceiling: Option<f64>,
    /// Best draw for the target without any resource ceilings. This is a
    /// diagnostic lower bound only, never the proposed joint concession.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub independent_minimum: Option<f64>,
    pub passing_ceiling: Option<f64>,
    pub nearest_failing_ceiling: Option<f64>,
    pub witness: Option<JointWitness>,
    pub reasons: Vec<String>,
}

fn effective_cap(border: &ResourceBorder) -> f64 {
    if border.hard_limit {
        border.ceiling
    } else {
        border.stretch_ceiling.unwrap_or(border.ceiling)
    }
}

/// Return one actual assignment and its totals, without running independent
/// optimizations or computing a preferred relaxation.
pub fn joint_witness(
    graph: &ProspectGraph,
    claim: JointClaim,
) -> Result<JointWitness, Vec<String>> {
    let check = || {
        let problem = Problem::new(graph, claim, &BTreeMap::new())?;
        let model = problem.model(None)?.ok_or_else(|| {
            Failure::impossible("No configuration satisfies all current limits and commitments.")
        })?;
        problem.witness(model, None)
    };
    check().map_err(|failure| failure.reasons)
}

/// Preview one limit change without editing the supplied graph.
///
/// [`JointStatus::AlreadyFeasible`] returns the current effective ceiling
/// and a witness. [`JointStatus::Repaired`] returns the first passing ceiling
/// on the grid `original_ceiling + n * resolution` and the failing ceiling
/// one step below it. Both statuses include all of that witness's totals.
pub fn preview_joint(graph: &ProspectGraph, request: &JointRequest) -> JointResult {
    let target = graph
        .resource_borders
        .iter()
        .find(|b| b.id == request.border_id);
    let mut result = JointResult {
        status: JointStatus::Unsupported,
        border_id: request.border_id.clone(),
        claim: request.claim,
        resolution: request.resolution,
        original_ceiling: target.map(effective_cap).filter(|n| n.is_finite()),
        independent_minimum: None,
        passing_ceiling: None,
        nearest_failing_ceiling: None,
        witness: None,
        reasons: Vec::new(),
    };
    let mut preview = || {
        let target =
            target.ok_or_else(|| format!("Unknown resource limit '{}'.", request.border_id))?;
        if !request.resolution.is_finite() || request.resolution <= 0.0 {
            return Err("Resolution must be a positive finite increment."
                .to_owned()
                .into());
        }
        let problem = Problem::new(graph, request.claim, &request.locks)?;
        result.independent_minimum = problem.independent_minimum(&target.id);
        problem.preview(target, request.resolution)
    };
    match preview() {
        Ok((witness, passing, failing)) => {
            result.status = if failing.is_some() {
                JointStatus::Repaired
            } else {
                JointStatus::AlreadyFeasible
            };
            result.passing_ceiling = Some(passing);
            result.nearest_failing_ceiling = failing;
            result.witness = Some(witness);
        }
        Err(failure) => {
            result.status = failure.status;
            result.reasons = failure.reasons;
        }
    }
    result
}

struct Failure {
    status: JointStatus,
    reasons: Vec<String>,
}

impl Failure {
    fn impossible(reason: impl Into<String>) -> Self {
        Self {
            status: JointStatus::Impossible,
            reasons: vec![reason.into()],
        }
    }
}

impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Self {
            status: JointStatus::Unsupported,
            reasons: vec![reason],
        }
    }
}

struct Problem<'a> {
    graph: Cow<'a, ProspectGraph>,
    store: ConstraintStore,
    active: Vec<ConstraintId>,
    claim: JointClaim,
    contingent: bool,
}

impl<'a> Problem<'a> {
    fn independent_minimum(&self, target: &str) -> Option<f64> {
        let caps = self
            .graph
            .resource_borders
            .iter()
            .map(|b| cap_id(&b.id))
            .collect::<BTreeSet<_>>();
        let active = self
            .active
            .iter()
            .filter(|id| !caps.contains(id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        let model = self
            .store
            .bounded_model(
                &active,
                Some((target, self.claim == JointClaim::Robust)),
                EXACT_ENUMERATION_LIMIT,
            )
            .ok()??;
        let minimum = self.claim.amount(*model.border_usage.get(target)?);
        minimum.is_finite().then_some(minimum)
    }

    fn new(
        graph: &'a ProspectGraph,
        claim: JointClaim,
        locks: &BTreeMap<String, String>,
    ) -> Result<Self, Failure> {
        validate_coverage(graph)?;
        validate_locks(graph, locks)?;
        // Locks also affect which temporal links are active. Apply them to
        // a private copy before compiling any part of the graph.
        let mut graph = Cow::Borrowed(graph);
        if !locks.is_empty() {
            graph
                .to_mut()
                .morphology_commitments
                .locked
                .extend(locks.clone());
        }
        let compiled = compile_with_envelope(&graph, claim == JointClaim::Robust);
        if !compiled.warnings.is_empty() {
            return Err(Failure {
                status: JointStatus::Unsupported,
                reasons: compiled.warnings,
            });
        }
        let mut contingent = false;
        if !graph.temporal_links.is_empty() {
            let links = effective_temporal_links(&graph);
            contingent = links.iter().any(|l| l.kind == LinkKind::Contingent);
            let dc = check_dynamic_controllability(&links)?;
            if !dc.dynamically_controllable || !dc.squeezed_contingencies.is_empty() {
                let reason = format!(
                    "The schedule is not dynamically controllable. {}",
                    dc.violation_reason.unwrap_or_default()
                );
                if !contingent && dc.negative_cycle.is_some() {
                    return Err(Failure::impossible(reason));
                }
                return Err(reason.into());
            }
        }
        Ok(Self {
            graph,
            active: compiled.store.all_ids(),
            store: compiled.store,
            claim,
            contingent,
        })
    }

    fn model(&self, minimize: Option<&str>) -> Result<Option<Model>, Failure> {
        Ok(self.store.bounded_model(
            &self.active,
            minimize.map(|id| (id, self.claim == JointClaim::Robust)),
            EXACT_ENUMERATION_LIMIT,
        )?)
    }

    fn preview(
        mut self,
        target: &ResourceBorder,
        step: f64,
    ) -> Result<(JointWitness, f64, Option<f64>), Failure> {
        let base = effective_cap(target);
        if let Some(model) = self.model(None)? {
            return Ok((self.witness(model, None)?, base, None));
        }
        if self.contingent && can_bind_deadline(target) {
            return Err(format!(
                "Changing '{}' can also change the schedule. An additive limit alone cannot verify it.",
                target.id
            ).into());
        }
        // Only this ID is removed. In particular, synthetic caps for board
        // conflicts, locks, empirical exclusions and justifications remain.
        let cap = cap_id(&target.id);
        let index = self
            .active
            .iter()
            .position(|id| id.as_str() == cap)
            .ok_or_else(|| format!("Missing compiled limit '{}'.", target.id))?;
        self.active.remove(index);
        let Some(best) = self.model(Some(&target.id))? else {
            return Err(Failure::impossible(format!(
                "Even without the '{}' limit, no configuration satisfies the remaining limits and commitments.",
                target.id
            )));
        };
        let minimum = self.claim.amount(best.border_usage[&target.id]);
        let (passing, failing) = grid_points(base, minimum, step)?;
        let model = self
            .check_at(&target.id, passing, "passing")?
            .ok_or_else(|| "The proposed limit failed its full recheck.".to_owned())?;
        let witness = self.witness(model, Some((&target.id, passing)))?;
        if self.check_at(&target.id, failing, "preceding")?.is_some() {
            return Err(
                "The preceding step also passed. Minimality could not be verified."
                    .to_owned()
                    .into(),
            );
        }
        Ok((witness, passing, Some(failing)))
    }

    /// Check each endpoint with a fresh cap against the same background.
    /// There is no assignment lock here: a different build at the preceding
    /// step would invalidate the claimed minimum.
    fn check_at(
        &mut self,
        border: &str,
        ceiling: f64,
        label: &str,
    ) -> Result<Option<Model>, Failure> {
        let cap = self.store.add_constraint(
            format!("joint:{label}"),
            label,
            ConstraintKind::BorderCap {
                border: border.into(),
                ceiling,
                robust: self.claim == JointClaim::Robust,
            },
        )?;
        self.active.push(cap);
        let model = self.model(None);
        self.active.pop();
        model
    }

    fn witness(&self, model: Model, changed: Option<(&str, f64)>) -> Result<JointWitness, Failure> {
        let mut totals = Vec::with_capacity(self.graph.resource_borders.len());
        for border in &self.graph.resource_borders {
            let ceiling = match changed {
                Some((id, cap)) if id == border.id => cap,
                _ => effective_cap(border),
            };
            let &(lower, upper) = model
                .border_usage
                .get(&border.id)
                .ok_or_else(|| format!("Missing model total for '{}'.", border.id))?;
            if !lower.is_finite()
                || !upper.is_finite()
                || !fits(self.claim.amount((lower, upper)), ceiling)
            {
                return Err(
                    format!("Could not verify the reported total for '{}'.", border.id).into(),
                );
            }
            totals.push(JointTotal {
                border_id: border.id.clone(),
                unit: border.unit.clone(),
                lower,
                upper,
                ceiling,
            });
        }
        Ok(JointWitness {
            assignment: model.assignment,
            totals,
        })
    }
}

// Permit floating-point roundoff on decimal inputs, not an absolute
// tolerance that could swallow an entire small resource unit.
fn fits(amount: f64, cap: f64) -> bool {
    amount <= cap || (amount - cap) <= 4.0 * f64::EPSILON * cap.abs()
}

fn grid_points(base: f64, minimum: f64, step: f64) -> Result<(f64, f64), String> {
    let steps = ((minimum - base) / step).ceil();
    // Grid indices beyond 2^53 can no longer distinguish adjacent integers.
    if !(1.0..=9_007_199_254_740_992.0).contains(&steps) {
        return Err("The requested grid is outside the supported numeric range.".into());
    }
    // E.g. (0.4 - 0.1) / 0.1 can be just above 3. The independent
    // satisfiability checks below still decide both boundaries.
    let n = if steps > 1.0 && fits(minimum, (steps - 1.0).mul_add(step, base)) {
        steps - 1.0
    } else {
        steps
    };
    let passing = n.mul_add(step, base);
    let failing = (n - 1.0).mul_add(step, base);
    if !passing.is_finite() || failing >= passing || failing < base {
        return Err("The requested resolution does not give distinct finite limits.".into());
    }
    Ok((passing, failing))
}

/// Absent rows are unknown, even if another option has a booked cost.
/// Explicit zeroes are evidence. Fixed-only models need one or more draws
/// per border, while menus need a complete additive option table.
fn validate_coverage(graph: &ProspectGraph) -> Result<(), String> {
    if graph.resource_borders.is_empty() {
        return Err("No resource limits were supplied.".into());
    }
    let borders: BTreeMap<_, _> = graph
        .resource_borders
        .iter()
        .map(|b| (b.id.as_str(), b))
        .collect();
    let mut fixed = BTreeSet::new();
    let mut costs = BTreeSet::new();
    let mut maxima = BTreeMap::<&str, f64>::new();
    for module in &graph.modules {
        for (id, draw) in &module.resource_draws {
            let border = borders
                .get(id.as_str())
                .ok_or_else(|| format!("Unknown draw limit '{id}'."))?;
            if draw.unit.trim() != border.unit.trim() {
                return Err(format!(
                    "Unit mismatch on '{}' for module '{}'.",
                    id, module.id
                ));
            }
            if draw.lower < 0.0 {
                return Err(format!(
                    "Negative draw on '{}' for module '{}'.",
                    id, module.id
                ));
            }
            fixed.insert(id.as_str());
            *maxima.entry(id).or_default() += draw.upper;
        }
    }
    for cost in &graph.morphology_commitments.option_costs {
        if !borders.contains_key(cost.border_id.as_str()) {
            return Err(format!("Unknown option cost limit '{}'.", cost.border_id));
        }
        if cost.lower < 0.0 {
            return Err(format!(
                "Negative cost for {}={} on '{}'.",
                cost.dimension, cost.option, cost.border_id
            ));
        }
        costs.insert((
            cost.border_id.as_str(),
            cost.dimension.as_str(),
            cost.option.as_str(),
        ));
        // Conservative overflow check even when an expensive assignment is
        // eliminated before a witness can be constructed.
        *maxima.entry(&cost.border_id).or_default() += cost.upper;
    }
    let dimensions = graph
        .morphology
        .as_ref()
        .map_or(&[][..], |m| m.dimensions.as_slice());
    for border in &graph.resource_borders {
        let id = border.id.as_str();
        if id.trim().is_empty() || border.unit.trim().is_empty() {
            return Err(format!("Limit '{id}' needs an identifier and a unit."));
        }
        if border.provisional {
            return Err(format!(
                "Limit '{id}' is provisional. Confirm it before checking a repair."
            ));
        }
        if !border.ceiling.is_finite()
            || border.ceiling < 0.0
            || border
                .stretch_ceiling
                .is_some_and(|s| !s.is_finite() || s < border.ceiling)
        {
            return Err(format!("Invalid ceiling or stretch ceiling on '{id}'."));
        }
        if maxima.get(id).is_some_and(|sum| !sum.is_finite()) {
            return Err(format!("Costs on '{id}' must have finite additive bounds."));
        }
        if dimensions.is_empty() && !fixed.contains(id) {
            return Err(format!("Missing resource draws for '{id}'."));
        }
        for dimension in dimensions {
            for option in &dimension.options {
                if !costs.contains(&(id, &dimension.id, option)) {
                    return Err(format!(
                        "Missing cost for {}={} on '{}'. Record zero explicitly if this option has no cost.",
                        dimension.id, option, id
                    ));
                }
            }
        }
    }
    Ok(())
}

/// The general-purpose compiler allows a sequence of checks to supersede
/// single-choice locks. A joint configuration cannot claim that sequence
/// as one assignment, or choose between contradictory sources of locks.
fn validate_locks(
    graph: &ProspectGraph,
    additional: &BTreeMap<String, String>,
) -> Result<(), Failure> {
    let dimensions = graph
        .morphology
        .as_ref()
        .map_or(&[][..], |m| m.dimensions.as_slice());
    let known = |dim: &str, option: &str| {
        dimensions
            .iter()
            .any(|d| d.id == dim && d.options.iter().any(|o| o == option))
    };
    if let Some(dim) = graph.ordered_multi_option_dimensions().first() {
        return Err(format!(
            "Ordered steps require multiple choices of '{dim}' in one assignment."
        )
        .into());
    }
    for check in &graph.ordered_checks {
        for choice in check
            .requires_options
            .iter()
            .chain(&check.incompatible_options)
        {
            if !known(&choice.dimension, &choice.option) {
                return Err(format!(
                    "Unknown choice {}={} in ordered check '{}'.",
                    choice.dimension, choice.option, check.id
                )
                .into());
            }
        }
    }
    let mut locks = BTreeMap::new();
    let mut include = |dim: &String, option: &String| -> Result<(), Failure> {
        if !known(dim, option) {
            return Err(format!("Unknown locked choice {dim}={option}.").into());
        }
        if let Some(previous) = locks.insert(dim.clone(), option.clone())
            && previous != *option
        {
            return Err(Failure::impossible(format!(
                "'{dim}' is locked to both '{previous}' and '{option}'."
            )));
        }
        Ok(())
    };
    for (dim, option) in graph.morphology_commitments.locked.iter().chain(additional) {
        include(dim, option)?;
    }
    for decision in graph.modules.iter().flat_map(|m| &m.decisions) {
        if decision.status != DecisionStatus::Locked
            || !dimensions.iter().any(|d| d.id == decision.id)
        {
            continue;
        }
        let option = decision
            .selected
            .as_ref()
            .ok_or_else(|| format!("Locked decision '{}' has no selection.", decision.id))?;
        include(&decision.id, option)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epistemic::CredalInterval;
    use crate::models::Module;
    use crate::morphology::{
        ConsistencyLayer, CrossConsistencyRule, MorphologicalDimension, MorphologicalField,
        OptionCost,
    };
    use crate::solvers::stnu::TemporalLink;
    use crate::workspace_solver::exact_minimum_ceiling;

    const RESOURCES: [&str; 3] = ["ram", "latency", "power"];
    const UNITS: [&str; 3] = ["KiB", "us", "mW"];

    fn request(border: &str) -> JointRequest {
        JointRequest {
            border_id: border.into(),
            ..JointRequest::default()
        }
    }

    fn limit(id: &str, ceiling: f64, unit: &str) -> ResourceBorder {
        ResourceBorder {
            id: id.into(),
            label: id.into(),
            ceiling,
            unit: unit.into(),
            hard_limit: true,
            stretch_ceiling: None,
            provisional: false,
        }
    }

    fn graph() -> ProspectGraph {
        toml::from_str("id = 'test'\ntitle = 'Test'").unwrap()
    }

    #[derive(Deserialize)]
    struct Pipeline {
        columns: [String; 4],
        excluded: Vec<[String; 2]>,
        stages: BTreeMap<String, BTreeMap<String, [u32; 4]>>,
        levels: BTreeMap<String, [u32; 6]>,
    }

    #[derive(Default, Clone)]
    struct Build {
        parts: BTreeMap<String, String>,
        totals: [u32; 3],
    }

    impl Pipeline {
        fn load() -> Self {
            let catalog: Self = toml::from_str(include_str!(
                "../../../benchmarks/grill_me_eval/v3/pipeline.toml"
            ))
            .unwrap();
            assert_eq!(catalog.columns, ["detail", "ram", "latency", "power"]);
            catalog
        }

        fn graph(&self, caps: [u32; 3]) -> ProspectGraph {
            let mut graph = graph();
            graph.resource_borders = (0..3)
                .map(|i| limit(RESOURCES[i], f64::from(caps[i]), UNITS[i]))
                .collect();
            let mut field = MorphologicalField::default();
            let mut stage_of = BTreeMap::new();
            for (stage, options) in &self.stages {
                field.dimensions.push(MorphologicalDimension {
                    id: stage.clone(),
                    label: stage.clone(),
                    options: options.keys().cloned().collect(),
                });
                for (part, row) in options {
                    stage_of.insert(part, stage);
                    for (i, id) in RESOURCES.iter().enumerate() {
                        let amount = f64::from(row[i + 1]);
                        graph.morphology_commitments.option_costs.push(OptionCost {
                            dimension: stage.clone(),
                            option: part.clone(),
                            border_id: (*id).into(),
                            lower: amount,
                            upper: amount,
                        });
                    }
                }
            }
            for [a, b] in &self.excluded {
                field.incompatibilities.push(CrossConsistencyRule {
                    dim_a: stage_of[a].clone(),
                    opt_a: a.clone(),
                    dim_b: stage_of[b].clone(),
                    opt_b: b.clone(),
                    layer: ConsistencyLayer::Empirical,
                    reason: "Excluded part pair".into(),
                });
            }
            graph.morphology = Some(field);
            graph
        }

        // Independent oracle. Enumerate catalog rows and add integer
        // columns without using the compiled graph, solver or diagnostics.
        fn enumerate(&self) -> Vec<Build> {
            let mut builds = vec![Build::default()];
            for (stage, options) in &self.stages {
                let mut next = Vec::new();
                for build in builds {
                    for (part, row) in options {
                        let mut candidate = build.clone();
                        candidate.parts.insert(stage.clone(), part.clone());
                        for (amount, cost) in candidate.totals.iter_mut().zip(&row[1..]) {
                            *amount += cost;
                        }
                        next.push(candidate);
                    }
                }
                builds = next;
            }
            assert_eq!(builds.len(), 108);
            builds.retain(|build| {
                !self.excluded.iter().any(|pair| {
                    pair.iter()
                        .all(|part| build.parts.values().any(|p| p == part))
                })
            });
            assert_eq!(builds.len(), 59);
            builds
        }
    }

    fn check_witness(witness: &JointWitness, eligible: &[&Build], caps: [u32; 3]) {
        let build = eligible
            .iter()
            .find(|b| b.parts == witness.assignment)
            .expect("Witness must be an eligible, compatible selection");
        assert_eq!(witness.totals.len(), 3);
        for (i, total) in witness.totals.iter().enumerate() {
            assert_eq!(total.border_id, RESOURCES[i]);
            assert_eq!(total.unit, UNITS[i]);
            assert_eq!(total.lower, f64::from(build.totals[i]));
            assert_eq!(total.upper, total.lower);
            assert_eq!(total.ceiling, f64::from(caps[i]));
            assert!(total.upper <= total.ceiling);
        }
    }

    #[test]
    fn independent_census_of_432_profiles_and_987_interventions() {
        let catalog = Pipeline::load();
        let builds = catalog.enumerate();
        let (mut profiles, mut infeasible, mut masked, mut repairable, mut interventions) =
            (0, 0, 0, 0, 0);
        for locked in [false, true] {
            let eligible: Vec<_> = builds
                .iter()
                .filter(|b| !locked || b.parts["Stars"] == "A4")
                .collect();
            for ram in catalog.levels["ram"] {
                for latency in catalog.levels["latency"] {
                    for power in catalog.levels["power"] {
                        let caps = [ram, latency, power];
                        let mut g = catalog.graph(caps);
                        if locked {
                            g.morphology_commitments
                                .locked
                                .insert("Stars".into(), "A4".into());
                        }
                        let feasible = eligible
                            .iter()
                            .any(|b| (0..3).all(|i| b.totals[i] <= caps[i]));
                        let current = joint_witness(&g, JointClaim::Robust);
                        assert_eq!(current.is_ok(), feasible, "{caps:?}, locked={locked}");
                        profiles += 1;
                        if let Ok(witness) = current {
                            check_witness(&witness, &eligible, caps);
                        } else {
                            infeasible += 1;
                            if (0..3).all(|i| eligible.iter().any(|b| b.totals[i] <= caps[i])) {
                                masked += 1;
                            }
                        }
                        let mut can_repair = false;
                        for (target, id) in RESOURCES.iter().enumerate() {
                            let result = preview_joint(&g, &request(id));
                            assert_eq!(result.original_ceiling, Some(f64::from(caps[target])));
                            let mut expected = caps;
                            if feasible {
                                assert_eq!(result.status, JointStatus::AlreadyFeasible);
                                assert_eq!(result.nearest_failing_ceiling, None);
                            } else {
                                interventions += 1;
                                let optimum = eligible
                                    .iter()
                                    .filter(|b| {
                                        (0..3).all(|i| i == target || b.totals[i] <= caps[i])
                                    })
                                    .map(|b| b.totals[target])
                                    .min();
                                let Some(value) = optimum else {
                                    assert_eq!(
                                        result.status,
                                        JointStatus::Impossible,
                                        "{result:?}"
                                    );
                                    assert_eq!(result.witness, None);
                                    assert_eq!(result.passing_ceiling, None);
                                    assert_eq!(result.nearest_failing_ceiling, None);
                                    continue;
                                };
                                assert_eq!(result.status, JointStatus::Repaired, "{result:?}");
                                assert_eq!(
                                    result.nearest_failing_ceiling,
                                    Some(f64::from(value - 1))
                                );
                                expected[target] = value;
                                can_repair = true;
                            }
                            assert_eq!(result.passing_ceiling, Some(f64::from(expected[target])));
                            check_witness(result.witness.as_ref().unwrap(), &eligible, expected);
                        }
                        if can_repair {
                            repairable += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(
            (profiles, infeasible, masked, interventions),
            (432, 329, 70, 987)
        );
        assert_eq!((repairable, infeasible - repairable), (202, 127));
    }

    #[test]
    fn joint_repair_preserves_separate_diagnostic_minima_and_does_not_mutate_the_graph() {
        let catalog = Pipeline::load();
        let g = catalog.graph([220, 200, 240]);
        let before = g.clone();
        assert_eq!(
            RESOURCES.map(|id| exact_minimum_ceiling(&g, id)),
            [Some(223.), Some(197.), Some(153.)]
        );
        let result = preview_joint(&g, &request("ram"));
        assert_eq!(result.independent_minimum, Some(223.));
        assert_eq!(result.passing_ceiling, Some(274.));
        assert_eq!(result.nearest_failing_ceiling, Some(273.));
        let witness = result.witness.as_ref().unwrap();
        assert_eq!(
            ["Stars", "Sky", "Filter", "Output"].map(|id| witness.assignment[id].as_str()),
            ["A1", "B1", "C1", "D1"]
        );
        assert_eq!(
            witness.totals.iter().map(|t| t.upper).collect::<Vec<_>>(),
            [274., 197., 232.]
        );
        assert_eq!(g, before);
        let second = catalog.graph([223, 200, 240]);
        let latency = preview_joint(&second, &request("latency"));
        assert_eq!(latency.passing_ceiling, Some(244.));
        assert_eq!(latency.nearest_failing_ceiling, Some(243.));
        let serialized = toml::to_string(&result).unwrap();
        assert_eq!(toml::from_str::<JointResult>(&serialized).unwrap(), result);
    }

    fn menu() -> ProspectGraph {
        let mut g = graph();
        g.resource_borders = vec![limit("ram", 4., "KiB"), limit("power", 5., "mW")];
        g.morphology = Some(MorphologicalField {
            dimensions: vec![MorphologicalDimension {
                id: "chip".into(),
                label: "Chip".into(),
                options: vec!["fast".into(), "slow".into()],
            }],
            ..Default::default()
        });
        let cost = |part: &str, id: &str, lower: f64, upper: f64| OptionCost {
            dimension: "chip".into(),
            option: part.into(),
            border_id: id.into(),
            lower,
            upper,
        };
        g.morphology_commitments.option_costs = vec![
            cost("fast", "ram", 2., 3.),
            cost("fast", "power", 4., 6.),
            cost("slow", "ram", 5., 7.25),
            cost("slow", "power", 3., 4.),
        ];
        g
    }

    fn module() -> Module {
        toml::from_str("id = 'fixed'\nname = 'Enclosure'\npurpose = 'Housing'").unwrap()
    }

    fn assert_rejected(g: &ProspectGraph, r: &JointRequest, status: JointStatus) -> JointResult {
        let result = preview_joint(g, r);
        assert_eq!(result.status, status, "{result:?}");
        assert!(!result.reasons.is_empty());
        assert_eq!(result.witness, None);
        assert_eq!(result.passing_ceiling, None);
        assert_eq!(result.nearest_failing_ceiling, None);
        result
    }

    #[test]
    fn bounds_apply_to_every_limit_and_include_fixed_draws_on_the_same_assignment() {
        let mut g = menu();
        let mut enclosure = module();
        enclosure
            .resource_draws
            .insert("ram".into(), CredalInterval::new(0.5, 1., "KiB").unwrap());
        g.modules.push(enclosure);
        let mut r = request("ram");
        r.resolution = 0.5;
        let result = preview_joint(&g, &r);
        assert_eq!(result.status, JointStatus::Repaired);
        assert_eq!(result.passing_ceiling, Some(8.5));
        assert_eq!(result.nearest_failing_ceiling, Some(8.));
        let w = result.witness.unwrap();
        assert_eq!(w.assignment["chip"], "slow");
        assert_eq!((w.totals[0].lower, w.totals[0].upper), (5.5, 8.25));
        assert_eq!((w.totals[1].lower, w.totals[1].upper), (3., 4.));
        assert!(joint_witness(&g, JointClaim::Robust).is_err());

        r.claim = JointClaim::Optimistic;
        let optimistic = preview_joint(&g, &r);
        assert_eq!(optimistic.status, JointStatus::AlreadyFeasible);
        assert_eq!(optimistic.passing_ceiling, Some(4.));
        assert_eq!(optimistic.nearest_failing_ceiling, None);
        let w = optimistic.witness.unwrap();
        assert_eq!(w.assignment["chip"], "fast");
        assert_eq!((w.totals[0].lower, w.totals[0].upper), (2.5, 4.));
        assert_eq!((w.totals[1].lower, w.totals[1].upper), (4., 6.));
        assert_eq!(joint_witness(&g, JointClaim::Optimistic).unwrap(), w);
        g.resource_borders[0].ceiling = 0.25;
        let optimistic = preview_joint(&g, &r);
        assert_eq!(optimistic.passing_ceiling, Some(2.75));
        assert_eq!(optimistic.nearest_failing_ceiling, Some(2.25));
    }

    #[test]
    fn additional_locks_cannot_weaken_the_graph_or_override_decisions() {
        let mut g = menu();
        let mut r = request("ram");
        r.locks.insert("chip".into(), "fast".into());
        assert_rejected(&g, &r, JointStatus::Impossible);
        assert!(g.morphology_commitments.locked.is_empty());
        r.border_id = "power".into();
        let result = preview_joint(&g, &r);
        assert_eq!(result.passing_ceiling, Some(6.));
        assert_eq!(result.witness.unwrap().assignment["chip"], "fast");
        g.morphology_commitments
            .locked
            .insert("chip".into(), "slow".into());
        assert_rejected(&g, &r, JointStatus::Impossible);
        r.locks.insert("chip".into(), "unknown".into());
        assert_rejected(&g, &r, JointStatus::Unsupported);
        let mut m = module();
        m.decisions.push(
            toml::from_str("id='chip'\ntitle='Chip'\nstatus='locked'\nselected='fast'").unwrap(),
        );
        g.modules.push(m);
        assert_rejected(&g, &request("ram"), JointStatus::Impossible);
    }

    #[test]
    fn malformed_and_incomplete_costs_never_become_free_choices() {
        let r = request("ram");
        let mut g = menu();
        let missing = g.morphology_commitments.option_costs.pop().unwrap();
        let result = assert_rejected(&g, &r, JointStatus::Unsupported);
        assert!(result.reasons[0].contains("chip=slow"));
        assert!(result.reasons[0].contains("power"));
        g.morphology_commitments.option_costs.push(OptionCost {
            lower: 0.,
            upper: 0.,
            ..missing
        });
        assert_eq!(preview_joint(&g, &r).passing_ceiling, Some(8.));
        for (lower, upper) in [(-1., 0.), (3., 2.), (0., f64::INFINITY), (f64::NAN, 0.)] {
            let mut invalid = menu();
            invalid.morphology_commitments.option_costs[0].lower = lower;
            invalid.morphology_commitments.option_costs[0].upper = upper;
            assert_rejected(&invalid, &r, JointStatus::Unsupported);
        }
        g.morphology_commitments.option_costs.clear();
        assert_rejected(&g, &r, JointStatus::Unsupported);
        assert!(joint_witness(&g, JointClaim::Optimistic).is_err());
        let mut g = menu();
        let duplicate = g.morphology_commitments.option_costs[0].clone();
        g.morphology_commitments.option_costs.push(duplicate);
        assert_rejected(&g, &r, JointStatus::Unsupported);
    }

    #[test]
    fn fixed_draws_require_consistent_units_and_a_representable_grid() {
        let mut g = graph();
        g.resource_borders.push(limit("ram", 0.1, "KiB"));
        let mut r = request("ram");
        assert_rejected(&g, &r, JointStatus::Unsupported);
        g.modules.push(module());
        let draw = |unit| CredalInterval::new(0.4, 0.4, unit).unwrap();
        g.modules[0]
            .resource_draws
            .insert("ram".into(), draw("MiB"));
        assert_rejected(&g, &r, JointStatus::Unsupported);
        g.modules[0]
            .resource_draws
            .insert("ram".into(), draw("KiB"));
        r.resolution = 0.1;
        let result = preview_joint(&g, &r);
        assert_eq!(result.status, JointStatus::Repaired);
        assert_eq!(result.passing_ceiling, Some(0.4));
        assert!((result.nearest_failing_ceiling.unwrap() - 0.3).abs() < 1e-15);
        assert!(result.witness.unwrap().assignment.is_empty());
        for step in [0., -1., f64::NAN, f64::INFINITY, 1e-30] {
            r.resolution = step;
            assert_rejected(&g, &r, JointStatus::Unsupported);
        }
        assert_rejected(&g, &request("ghost"), JointStatus::Unsupported);
        g.resource_borders[0].provisional = true;
        assert_rejected(&g, &request("ram"), JointStatus::Unsupported);
    }

    #[test]
    fn stretch_ceilings_are_the_enforced_limits() {
        let mut g = menu();
        g.resource_borders[1].hard_limit = false;
        g.resource_borders[1].stretch_ceiling = Some(6.);
        let result = preview_joint(&g, &request("ram"));
        assert_eq!(result.status, JointStatus::AlreadyFeasible);
        assert_eq!(result.witness.unwrap().totals[1].ceiling, 6.);
        g.resource_borders[1].stretch_ceiling = Some(5.5);
        let result = preview_joint(&g, &request("power"));
        assert_eq!(result.original_ceiling, Some(5.5));
        assert_eq!(result.passing_ceiling, Some(6.5));
        assert_eq!(result.nearest_failing_ceiling, Some(5.5));
    }

    #[test]
    fn impossible_background_and_schedule_risk_are_distinct() {
        let mut g = menu();
        let requirement = TemporalLink {
            id: "arrival".into(),
            source_event: "start".into(),
            target_event: "delivery".into(),
            lower: 0.,
            upper: 2.,
            kind: LinkKind::Requirement,
        };
        g.temporal_links = vec![
            requirement.clone(),
            TemporalLink {
                id: "lead".into(),
                lower: 3.,
                upper: 4.,
                ..requirement
            },
        ];
        assert_rejected(&g, &request("ram"), JointStatus::Impossible);
        g.temporal_links[1].kind = LinkKind::Contingent;
        g.temporal_links[1].lower = 1.;
        let risk = assert_rejected(&g, &request("ram"), JointStatus::Unsupported);
        assert!(risk.reasons[0].contains("schedule"));
        g.temporal_links.remove(0);
        g.resource_borders[0].unit = "days".into();
        g.resource_borders[0].label = "Delivery deadline".into();
        assert_rejected(&g, &request("ram"), JointStatus::Unsupported);
    }

    #[test]
    fn search_cutoff_cannot_certify_an_incumbent_as_optimal() {
        let g = menu();
        let compiled = compile_with_envelope(&g, true);
        let ids = compiled.hard;
        let store = compiled.store;
        assert!(store.bounded_model(&ids, None, 1).is_err());
        assert!(store.bounded_model(&ids, None, 2).unwrap().is_some());
        assert!(store.bounded_model(&ids, Some(("power", true)), 2).is_err());
        let best = store
            .bounded_model(&ids, Some(("power", true)), 3)
            .unwrap()
            .unwrap();
        assert_eq!(best.assignment["chip"], "slow");
    }
}
