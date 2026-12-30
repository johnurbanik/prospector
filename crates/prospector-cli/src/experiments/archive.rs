//! A portable report is inert. In particular a saved "running" or "approved"
//! label cannot be deserialized into a job or carry local permissions.
use super::{
    ImportedObservation, Input, Job, NumericalResult, NumericalSpec, Outcome, Output, Status,
    Verification,
};
use serde::{Deserialize, Serialize};

/// Only share displayable model inputs. A container snapshot identifies a
/// method without including private paths, scripts, environment or output.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    deny_unknown_fields,
    tag = "backend",
    content = "spec",
    rename_all = "snake_case"
)]
pub(crate) enum Method {
    Numerical(NumericalSpec),
    Container,
}

impl Method {
    pub(crate) fn limitations(&self) -> &'static str {
        match self {
            Self::Numerical(NumericalSpec::Queue { .. }) => {
                "Start empty. Each tick adds arrivals, serves available work, then drops waiting items above capacity. Backlog carries across repeats. This covers the supplied trace only."
            }
            Self::Numerical(NumericalSpec::Simulation { .. }) => {
                "Sample from the specified seed and expression. A finite simulation does not establish a worst-case bound."
            }
            Self::Numerical(NumericalSpec::Threshold { .. }) => {
                "Search the specified discrete grid. No conclusion between samples or outside the grid."
            }
            Self::Numerical(NumericalSpec::Sweep { .. }) => {
                "Evaluate the supplied grid and expression. No conclusion between samples or outside the grid."
            }
            Self::Container => {
                "The result describes one isolated input snapshot. Reproducing it requires the original approved local image and inputs."
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Report {
    pub id: String,
    pub revision: u64,
    pub decision_id: String,
    pub purpose: String,
    pub reported_status: Status,
    pub expected_cost: String,
    pub outcomes: Vec<Outcome>,
    pub fact_refs: Vec<String>,
    pub snapshot: String,
    pub method: Method,
    pub elapsed_ms: Option<u64>,
    pub result: Option<NumericalResult>,
    pub container_exit: Option<i32>,
    pub observations: Vec<ImportedObservation>,
    verification: Verification,
}

impl Job {
    pub(crate) fn method(&self) -> Method {
        match &self.proposal.input {
            Input::Numerical(spec) => Method::Numerical(spec.clone()),
            Input::Container(_) => Method::Container,
        }
    }
    pub(crate) fn report(&self) -> Report {
        let (result, container_exit) = match self.result.as_ref().or(self.late_result.as_ref()) {
            Some(Output::Numerical(result)) => (Some(result.clone()), None),
            Some(Output::Container(result)) => (None, Some(result.exit_code)),
            None => (None, None),
        };
        Report {
            id: self.id.clone(),
            revision: self.revision,
            decision_id: self.decision_id.clone(),
            purpose: self.proposal.purpose.clone(),
            reported_status: self.status,
            expected_cost: self.proposal.expected_cost.clone(),
            outcomes: self.proposal.outcomes.clone(),
            fact_refs: self.proposal.fact_refs.clone(),
            snapshot: self.snapshot_id.clone(),
            method: self.method(),
            elapsed_ms: self.elapsed_ms,
            result,
            container_exit,
            observations: self.observations.clone(),
            verification: Verification::HostUnverified,
        }
    }
}
