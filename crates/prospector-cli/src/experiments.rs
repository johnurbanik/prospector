//! Private experiment history. Only a freshly persisted Running transition may
//! authorize work. A reloaded Running job (e.g. after a crash) cannot be
//! turned into another claim. Cancellation is a normal workspace edit.

use crate::container_runner::{self, ContainerOutput, ContainerPolicy, ContainerSpec};
use prospector_core::numerical::{self, Comparison, NumericalResult, NumericalSpec};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

mod archive;
pub(crate) use archive::Report;

const MAX_JOBS: usize = 64;
const MAX_BOOK_BYTES: usize = 24 * 1024 * 1024;
const MAX_PLAN_BYTES: usize = 64 * 1024;
const MAX_OBSERVATIONS: usize = 4;
const OFF: &str = "Experiments are disabled for this workspace";
const SETTINGS_CHANGED: &str = "Experiment settings changed. Review a fresh proposal";
const FACTS_CHANGED: &str = "A linked fact changed or is no longer available";
const INPUT_CHANGED: &str = "Experiment inputs changed or are no longer available";

/// IDs and canonical values (or versions) of live assumptions supplied by the host.
pub type Facts = BTreeMap<String, String>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub require_approval: bool,
    pub root: Option<String>,
    pub container: ContainerPolicy,
}

impl Settings {
    fn root(&self) -> Result<&Path, String> {
        if !self.enabled || !self.container.enabled {
            return Err("Local container experiments are disabled".into());
        }
        self.root
            .as_deref()
            .map(Path::new)
            .ok_or_else(|| "Choose a local project root before enabling containers".into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub label: String,
    pub effect: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "backend",
    content = "spec",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Input {
    Numerical(NumericalSpec),
    Container(ContainerSpec),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub purpose: String,
    pub outcomes: Vec<Outcome>,
    pub expected_cost: String,
    #[serde(default)]
    pub fact_refs: Vec<String>,
    pub input: Input,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUp>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FollowUp {
    pub metric: String,
    pub comparison: Comparison,
    pub threshold: f64,
    pub proposal: NextProposal,
}

/// A separate, closed wire type bounds decoding depth even for hostile plans.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NextProposal {
    pub purpose: String,
    pub outcomes: Vec<Outcome>,
    pub expected_cost: String,
    #[serde(default)]
    pub fact_refs: Vec<String>,
    pub input: Input,
}

impl From<NextProposal> for Proposal {
    fn from(next: NextProposal) -> Self {
        Self {
            purpose: next.purpose,
            outcomes: next.outcomes,
            expected_cost: next.expected_cost,
            fact_refs: next.fact_refs,
            input: next.input,
            follow_up: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowUpReview {
    snapshot_id: String,
    assumptions: Facts,
}

impl FollowUp {
    fn review(
        &self,
        input: &Input,
        settings: &Settings,
        facts: &Facts,
    ) -> Result<FollowUpReview, String> {
        if !matches!(input, Input::Numerical(_))
            || !self.threshold.is_finite()
            || !text(&self.metric, 64)
            || !self
                .metric
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_')
        {
            return Err("A follow-up needs a numerical metric name and a finite threshold".into());
        }
        let proposal = Proposal::from(self.proposal.clone());
        Ok(FollowUpReview {
            assumptions: proposal.assumptions(facts)?,
            snapshot_id: proposal.snapshot(settings)?,
        })
    }

    fn matches(&self, result: &NumericalResult) -> bool {
        result.metrics.get(&self.metric).is_some_and(|&value| {
            value.is_finite()
                && self.threshold.is_finite()
                && match self.comparison {
                    Comparison::AtLeast => value >= self.threshold,
                    Comparison::AtMost => value <= self.threshold,
                }
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub text: String,
    pub quote: String,
    pub source: String,
    pub scope: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Verification {
    HostUnverified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportedObservation {
    revision: u64,
    verification: Verification,
    observation: Observation,
}

fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn fingerprint(value: impl Serialize) -> Result<String, String> {
    serde_json::to_vec(&value)
        .map(|bytes| digest(&bytes))
        .map_err(|_| "Cannot fingerprint the experiment".into())
}

impl Proposal {
    fn assumptions(&self, facts: &Facts) -> Result<Facts, String> {
        if !text(&self.purpose, 2048)
            || !text(&self.expected_cost, 512)
            || !(2..=16).contains(&self.outcomes.len())
            || self.fact_refs.len() > 64
            || !serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= MAX_PLAN_BYTES)
        {
            return Err(
                "Give a purpose, expected cost and 2–16 outcomes in a proposal up to 64 KiB".into(),
            );
        }
        let mut labels = BTreeSet::new();
        let mut effects = BTreeSet::new();
        for outcome in &self.outcomes {
            if !text(&outcome.label, 512)
                || !text(&outcome.effect, 2048)
                || !labels.insert(outcome.label.trim().to_lowercase())
            {
                return Err(
                    "Each outcome needs a distinct label and an effect on the decision".into(),
                );
            }
            effects.insert(outcome.effect.trim().to_lowercase());
        }
        if effects.len() < 2 {
            return Err("Explain which outcomes change the decision".into());
        }
        let mut assumptions = Facts::new();
        for id in &self.fact_refs {
            let fact = facts.get(id).ok_or("Unknown or inactive fact reference")?;
            if !text(id, 256)
                || assumptions
                    .insert(id.clone(), digest(fact.as_bytes()))
                    .is_some()
            {
                return Err("Use distinct fact references".into());
            }
        }
        Ok(assumptions)
    }

    fn snapshot(&self, settings: &Settings) -> Result<String, String> {
        if !settings.enabled {
            return Err(OFF.into());
        }
        match &self.input {
            Input::Numerical(spec) => {
                spec.validate()?;
                fingerprint(&self.input)
            }
            Input::Container(spec) => {
                container_runner::validate(&settings.container, settings.root()?, spec)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "backend",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Output {
    Numerical(NumericalResult),
    Container(ContainerOutput),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Running,
    Succeeded,
    Failed,
    TimedOut,
    Cancelled,
    Stale,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    status: Status,
    revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    revision: u64,
    explicitly_approved: bool,
    operation_hash: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: String,
    #[serde(default)]
    pub decision_id: String,
    pub revision: u64,
    pub status: Status,
    pub proposal: Proposal,
    pub snapshot_id: String,
    pub result: Option<Output>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub late_result: Option<Output>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    follow_up_review: Option<FollowUpReview>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) observations: Vec<ImportedObservation>,
    pub reason: Option<String>,
    pub elapsed_ms: Option<u64>,
    settings: Settings,
    assumptions: Facts,
    review_id: String,
    attempt: Option<Attempt>,
    events: Vec<Event>,
}

impl Job {
    fn review_id(&self) -> Result<String, String> {
        let plan = (
            &self.id,
            &self.decision_id,
            &self.proposal,
            &self.snapshot_id,
            &self.settings,
            &self.assumptions,
        );
        // Existing single-step approvals keep their original review identity.
        if self.parent_id.is_none() && self.follow_up_review.is_none() {
            fingerprint(plan)
        } else {
            fingerprint((plan, &self.parent_id, &self.follow_up_review))
        }
    }

    fn transition(&mut self, status: Status, revision: u64, reason: Option<&str>) {
        self.status = status;
        self.revision = revision;
        self.reason = reason.map(str::to_owned);
        self.events.push(Event { status, revision });
    }

    fn changed(&self, settings: &Settings, facts: &Facts) -> Option<&'static str> {
        if !settings.enabled || settings != &self.settings {
            return Some(SETTINGS_CHANGED);
        }
        if self.assumptions.iter().any(|(id, original)| {
            facts
                .get(id)
                .is_none_or(|fact| digest(fact.as_bytes()) != *original)
        }) {
            return Some(FACTS_CHANGED);
        }
        None
    }

    fn stale_reason(&self, settings: &Settings, facts: &Facts) -> Option<&'static str> {
        self.changed(settings, facts)
            .or_else(|| (!self.inputs_match()).then_some(INPUT_CHANGED))
    }

    fn inputs_match(&self) -> bool {
        self.review_id().as_ref() == Ok(&self.review_id)
            && self.proposal.snapshot(&self.settings).as_ref() == Ok(&self.snapshot_id)
    }

    fn claim(&mut self, revision: u64, operation_hash: String) -> Claim {
        self.attempt = Some(Attempt {
            revision,
            explicitly_approved: self.settings.require_approval,
            operation_hash,
        });
        self.transition(Status::Running, revision, None);
        Claim {
            id: self.id.clone(),
            job: self.clone(),
            completed: OnceLock::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Book {
    pub settings: Settings,
    pub jobs: Vec<Job>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) archived: Vec<Report>,
}

impl Book {
    pub fn decode(raw: &str) -> Result<Self, String> {
        if raw.is_empty() {
            return Ok(Self::default());
        }
        if raw.len() > MAX_BOOK_BYTES {
            return Err("Experiment history exceeds its size limit".into());
        }
        let book: Self = serde_json::from_str(raw).map_err(|_| "Invalid experiment history")?;
        let mut ids = BTreeSet::new();
        if book.jobs.len() > MAX_JOBS
            || book
                .jobs
                .iter()
                .any(|job| !ids.insert(&job.id) || job.observations.len() > MAX_OBSERVATIONS)
        {
            return Err("Invalid experiment list".into());
        }
        Ok(book)
    }

    pub(crate) fn from_reports(
        archived: Vec<Report>,
        history: &prospector_core::decisions::History,
        revision: u64,
    ) -> Result<Self, String> {
        for report in &archived {
            // A report's last revision can be the undo that archived its
            // decision. Require a live version by that date, even if the
            // latest version is archived. Reports never become local jobs.
            let known = history
                .decisions
                .get(&report.decision_id)
                .is_some_and(|versions| {
                    versions.iter().any(|d| {
                        d.id == report.decision_id
                            && !d.archived
                            && (1..=report.revision).contains(&d.revision)
                    })
                });
            if !known
                || !(1..=revision).contains(&report.revision)
                || !text(&report.id, 128)
                || !text(&report.purpose, 2048)
                || !text(&report.expected_cost, 512)
                || !(2..=16).contains(&report.outcomes.len())
                || report.observations.len() > MAX_OBSERVATIONS
                || report.fact_refs.len() > 64
            {
                return Err("Invalid historical experiment reference.".into());
            }
            match &report.method {
                archive::Method::Numerical(spec) => {
                    spec.validate()?;
                    if report.container_exit.is_some()
                        || report.result.as_ref().is_some_and(|r| {
                            r.metrics.len() > 64 || r.points.len() > 1024 || r.steps > 1_000_000
                        })
                    {
                        return Err("Invalid historical numerical report.".into());
                    }
                }
                archive::Method::Container if report.result.is_some() => {
                    return Err("Invalid historical container report.".into());
                }
                archive::Method::Container => {}
            }
        }
        Ok(Self {
            archived,
            ..Self::default()
        })
    }

    pub fn encode(&self) -> Result<String, String> {
        let raw = serde_json::to_string(self).map_err(|_| "Cannot encode experiment history")?;
        if raw.len() > MAX_BOOK_BYTES {
            return Err("Experiment history exceeds its size limit".into());
        }
        Ok(raw)
    }

    pub fn configure(&mut self, settings: Settings, revision: u64) -> Result<(), String> {
        if settings
            .root
            .as_deref()
            .is_some_and(|path| !text(path, 4096))
            || settings.container.allowed_images.len() > 32
            || settings
                .container
                .allowed_images
                .iter()
                .any(|id| !text(id, 71))
        {
            return Err(
                "Use a project root up to 4096 bytes and at most 32 local image IDs".into(),
            );
        }
        if settings.enabled && settings.container.enabled {
            container_runner::validate_settings(&settings.container, settings.root()?)?;
        }
        if settings != self.settings {
            self.settings = settings;
            for job in &mut self.jobs {
                if matches!(
                    job.status,
                    Status::Pending | Status::Running | Status::Succeeded
                ) {
                    job.transition(Status::Stale, revision, Some(SETTINGS_CHANGED));
                }
            }
        }
        Ok(())
    }

    // Keep the operation identity even after the host evicts an old retry receipt.
    fn fresh_operation(&self, token: &str) -> Result<String, String> {
        if !self.settings.enabled {
            return Err(OFF.into());
        }
        if !text(token, 256) {
            return Err("Use a nonempty operation token up to 256 bytes".into());
        }
        let hash = digest(token.as_bytes());
        if self.jobs.iter().any(|job| {
            job.id == hash
                || job
                    .attempt
                    .as_ref()
                    .is_some_and(|a| a.operation_hash == hash)
        }) {
            return Err("This experiment operation was already recorded".into());
        }
        Ok(hash)
    }

    fn require_slot(&self) -> Result<(), String> {
        if self.jobs.iter().any(|job| job.status == Status::Running) {
            return Err(
                "This workspace already has a running experiment. Wait for it or cancel it".into(),
            );
        }
        Ok(())
    }

    #[cfg(test)]
    fn propose(
        &mut self,
        proposal: Proposal,
        facts: &Facts,
        revision: u64,
        token: &str,
    ) -> Result<Option<Claim>, String> {
        self.propose_for("", proposal, facts, revision, token)
    }

    pub fn propose_for(
        &mut self,
        decision_id: &str,
        proposal: Proposal,
        facts: &Facts,
        revision: u64,
        token: &str,
    ) -> Result<Option<Claim>, String> {
        let job = self.prepare(decision_id, proposal, facts, revision, token, None)?;
        Ok(self.submit(job))
    }

    fn prepare(
        &self,
        decision_id: &str,
        proposal: Proposal,
        facts: &Facts,
        revision: u64,
        token: &str,
        parent: Option<&Job>,
    ) -> Result<Job, String> {
        let id = self.fresh_operation(token)?;
        if !self.settings.require_approval {
            self.require_slot()?;
        }
        if self.jobs.len() >= MAX_JOBS {
            return Err(format!("This workspace already has {MAX_JOBS} experiments"));
        }
        let mut assumptions = proposal.assumptions(facts)?;
        let snapshot_id = proposal.snapshot(&self.settings)?;
        if let Some(parent) = parent {
            // A child must use the inputs reviewed with the first job, never
            // new bytes or assumptions that appeared during the first run.
            let reviewed = parent.follow_up_review.as_ref().ok_or(INPUT_CHANGED)?;
            if reviewed.snapshot_id != snapshot_id || reviewed.assumptions != assumptions {
                return Err(INPUT_CHANGED.into());
            }
            assumptions.extend(parent.assumptions.clone());
        }
        if !decision_id.is_empty() {
            let key = format!("@decision/{decision_id}");
            let value = facts.get(&key).ok_or("Unknown experiment decision.")?;
            assumptions.insert(key, digest(value.as_bytes()));
        }
        let follow_up_review = proposal
            .follow_up
            .as_ref()
            .map(|next| next.review(&proposal.input, &self.settings, facts))
            .transpose()?;
        let mut job = Job {
            id,
            decision_id: decision_id.into(),
            parent_id: parent.map(|job| job.id.clone()),
            follow_up_review,
            follow_up_note: None,
            observations: vec![],
            revision,
            status: Status::Pending,
            proposal,
            snapshot_id,
            settings: self.settings.clone(),
            assumptions,
            review_id: String::new(),
            attempt: None,
            events: vec![Event {
                status: Status::Pending,
                revision,
            }],
            result: None,
            late_result: None,
            reason: None,
            elapsed_ms: None,
        };
        job.review_id = job.review_id()?;
        Ok(job)
    }

    fn submit(&mut self, mut job: Job) -> Option<Claim> {
        let claim =
            (!self.settings.require_approval).then(|| job.claim(job.revision, job.id.clone()));
        self.jobs.push(job);
        claim
    }

    /// Evaluate one condition in the same edit as finish. A missed condition
    /// or a rejected second plan cannot roll back the first result. The host
    /// must win the save before dispatching a returned claim.
    pub fn follow_up(
        &mut self,
        id: &str,
        facts: &Facts,
        revision: u64,
        token: &str,
    ) -> Result<Option<Claim>, String> {
        let index = self
            .jobs
            .iter()
            .position(|job| job.id == id)
            .ok_or("Unknown experiment")?;
        let parent = &self.jobs[index];
        let Some(next) = &parent.proposal.follow_up else {
            return Ok(None);
        };
        if parent.parent_id.is_some()
            || parent.status != Status::Succeeded
            || parent.revision != revision
            || parent.follow_up_note.is_some()
            || self
                .jobs
                .iter()
                .any(|job| job.parent_id.as_deref() == Some(id))
        {
            return Ok(None);
        }
        let eligible =
            matches!(&parent.result, Some(Output::Numerical(result)) if next.matches(result));
        let candidate = if !eligible {
            Err("The requested metric was absent or did not meet the threshold".into())
        } else if let Some(reason) = parent.stale_reason(&self.settings, facts) {
            Err(reason.into())
        } else {
            self.prepare(
                &parent.decision_id,
                next.proposal.clone().into(),
                facts,
                revision,
                token,
                Some(parent),
            )
        };
        match candidate {
            Ok(job) => Ok(self.submit(job)),
            Err(reason) => {
                self.jobs[index].follow_up_note = Some(format!("Follow-up skipped. {reason}"));
                Ok(None)
            }
        }
    }

    /// Importing an excerpt never executes a job, validates a claim, updates
    /// a model result, or promotes the observation into the live fact table.
    pub fn import_result(
        &mut self,
        id: &str,
        observation: Observation,
        revision: u64,
    ) -> Result<(), String> {
        let job = self
            .jobs
            .iter_mut()
            .find(|job| job.id == id)
            .ok_or("Unknown experiment")?;
        if !matches!(
            job.status,
            Status::Failed | Status::TimedOut | Status::Stale
        ) {
            return Err(
                "Only a failed, timed-out or stale experiment can receive an observation".into(),
            );
        }
        if !text(&observation.text, 2048)
            || !text(&observation.source, 1024)
            || !text(&observation.scope, 1024)
            || observation.quote.trim().is_empty()
            || observation.quote.len() > 4096
            || observation
                .quote
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(
                "Supply a concise observation, source, scope and a brief source excerpt".into(),
            );
        }
        if job.observations.len() >= MAX_OBSERVATIONS
            || job
                .observations
                .iter()
                .any(|o| o.observation == observation)
        {
            return Err("A job accepts up to four distinct imported observations".into());
        }
        job.observations.push(ImportedObservation {
            revision,
            verification: Verification::HostUnverified,
            observation,
        });
        job.revision = revision;
        Ok(())
    }

    pub fn approve(
        &mut self,
        id: &str,
        facts: &Facts,
        revision: u64,
        token: &str,
    ) -> Result<Option<Claim>, String> {
        let operation = self.fresh_operation(token)?;
        self.require_slot()?;
        let job = self
            .jobs
            .iter_mut()
            .find(|job| job.id == id)
            .ok_or("Unknown experiment")?;
        if job.status != Status::Pending || job.attempt.is_some() || !self.settings.require_approval
        {
            return Err("Only a pending experiment can be approved".into());
        }
        if let Some(reason) = job.stale_reason(&self.settings, facts) {
            job.transition(Status::Stale, revision, Some(reason));
            return Ok(None);
        }
        Ok(Some(job.claim(revision, operation)))
    }

    pub fn cancel(&mut self, id: &str, revision: u64) -> Result<(), String> {
        let job = self
            .jobs
            .iter_mut()
            .find(|job| job.id == id)
            .ok_or("Unknown experiment")?;
        match job.status {
            Status::Pending | Status::Running => job.transition(Status::Cancelled, revision, None),
            Status::Cancelled => (),
            _ => return Err("Only pending or running experiments can be cancelled".into()),
        }
        Ok(())
    }

    /// Recheck dependencies on edits. A historical result stays in the audit
    /// trail, but only a Succeeded job can be used as current evidence.
    pub fn invalidate(&mut self, facts: &Facts, revision: u64) {
        for job in &mut self.jobs {
            if matches!(
                job.status,
                Status::Pending | Status::Running | Status::Succeeded
            ) && let Some(reason) = job.stale_reason(&self.settings, facts)
            {
                job.transition(Status::Stale, revision, Some(reason));
            }
        }
    }

    /// Cheap check for the cancellation loop. The runner stages exactly the
    /// approved bytes and finish checks the source again before publication.
    pub fn active(&self, claim: &Claim, facts: &Facts) -> bool {
        self.jobs.iter().any(|job| {
            job.id == claim.id && *job == claim.job && job.changed(&self.settings, facts).is_none()
        })
    }

    /// Called on a fresh book before a CAS save. Losing a race to a cancellation,
    /// another publisher, or an edit cannot resurrect the old job.
    pub fn finish(
        &mut self,
        claim: &Claim,
        completion: &Completion,
        facts: &Facts,
        revision: u64,
    ) -> bool {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == claim.id) else {
            return false;
        };
        if !claim
            .completed
            .get()
            .is_some_and(|c| std::ptr::eq(c, completion))
        {
            return false;
        }
        let stale = if *job == claim.job {
            job.stale_reason(&self.settings, facts).or_else(|| {
                (completion.status == Status::Stale)
                    .then_some(completion.reason.as_deref().unwrap_or(INPUT_CHANGED))
            })
        } else if job.status == Status::Stale
            && job.attempt == claim.job.attempt
            && job.elapsed_ms.is_none()
            && job.review_id().as_ref() == Ok(&claim.job.review_id)
            && completion.output.is_some()
        {
            // The owner edited an input after the worker produced output.
            // Never reopen or revalidate a stale job to keep that output.
            Some(job.reason.as_deref().unwrap_or(INPUT_CHANGED))
        } else {
            return false;
        };
        if let Some(reason) = stale {
            let message = if completion.output.is_some() {
                format!("{reason}. Late output is historical evidence only.")
            } else {
                reason.to_owned()
            };
            job.late_result = completion.output.clone();
            job.transition(Status::Stale, revision, Some(&message));
        } else {
            job.result = completion.output.clone();
            job.transition(completion.status, revision, completion.reason.as_deref());
        }
        job.elapsed_ms = Some(completion.elapsed_ms);
        true
    }
}

#[derive(Debug)]
pub struct Claim {
    pub id: String,
    job: Job,
    completed: OnceLock<Completion>,
}

#[derive(Debug)]
pub struct Completion {
    status: Status,
    reason: Option<String>,
    output: Option<Output>,
    elapsed_ms: u64,
}

impl Completion {
    fn stale(reason: &str, elapsed: Duration) -> Self {
        Self {
            status: Status::Stale,
            reason: Some(reason.into()),
            output: None,
            elapsed_ms: elapsed.as_millis() as u64,
        }
    }

    fn classify(result: Result<Output, String>, elapsed: Duration) -> Self {
        let (status, reason, output) = match result {
            Err(error) => {
                if error.starts_with("Container inputs changed") {
                    return Self::stale(INPUT_CHANGED, elapsed);
                }
                let timed_out = error.contains("timed out") || error.contains("wall-clock limit");
                (
                    if timed_out {
                        Status::TimedOut
                    } else {
                        Status::Failed
                    },
                    Some(error),
                    None,
                )
            }
            Ok(Output::Container(mut log)) => {
                // A transcript is untrusted evidence. Keep it in this private
                // job, separate from provider messages and command parsing.
                for line in [&mut log.stdout, &mut log.stderr] {
                    if line.len() > 32 * 1024 {
                        line.truncate(line.floor_char_boundary(32 * 1024));
                        log.truncated = true;
                    }
                    let before = line.len();
                    line.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
                    log.truncated |= before != line.len();
                }
                let (status, reason) = if log.exit_code == 0 {
                    (Status::Succeeded, None)
                } else {
                    (
                        Status::Failed,
                        Some(format!("Container exited with status {}", log.exit_code)),
                    )
                };
                (status, reason, Some(Output::Container(log)))
            }
            Ok(Output::Numerical(result)) => {
                if result.metrics.values().all(|value| value.is_finite())
                    && result
                        .points
                        .iter()
                        .all(|point| point.x.is_finite() && point.y.is_finite())
                {
                    (Status::Succeeded, None, Some(Output::Numerical(result)))
                } else {
                    (
                        Status::Failed,
                        Some("Non-finite numerical result".into()),
                        None,
                    )
                }
            }
        };
        Self {
            status,
            reason,
            output,
            elapsed_ms: elapsed.as_millis() as u64,
        }
    }
}

impl Claim {
    /// The caller must save the Running transition first, then read fresh
    /// workspace state in active(). A retry uses the same completion.
    pub fn run(&self, active: impl FnMut() -> bool) -> &Completion {
        self.run_with(active, |cancelled| match &self.job.proposal.input {
            Input::Numerical(spec) => numerical::run(spec, cancelled).map(Output::Numerical),
            Input::Container(spec) => {
                let settings = &self.job.settings;
                container_runner::run(
                    &settings.container,
                    settings.root()?,
                    spec,
                    cancelled,
                    &self.job.snapshot_id,
                )
                .map(Output::Container)
            }
        })
    }

    fn run_with(
        &self,
        mut active: impl FnMut() -> bool,
        backend: impl FnOnce(&AtomicBool) -> Result<Output, String> + Send,
    ) -> &Completion {
        self.completed.get_or_init(|| {
            let start = Instant::now();
            let cancelled = AtomicBool::new(false);
            const UNVERIFIED: &str = "Experiment authorization changed or could not be verified";
            // A read failure is a stop signal. Never fall through to a runner.
            if !active() {
                return Completion::stale(UNVERIFIED, start.elapsed());
            }
            // Check before calling either adapter. Docker additionally hashes
            // the exact bytes staged after this check to close the copy race.
            if !self.job.inputs_match() {
                return Completion::stale(INPUT_CHANGED, start.elapsed());
            }
            // Reading a multi-file snapshot can take time. A concurrent opt-out
            // while it was read must stop before Docker receives a request.
            if matches!(self.job.proposal.input, Input::Container(_)) && !active() {
                return Completion::stale(UNVERIFIED, start.elapsed());
            }
            let result = observe(&mut active, &cancelled, backend);
            let mut completion = Completion::classify(result, start.elapsed());
            let reason = if cancelled.load(Ordering::Acquire) || !active() {
                Some(UNVERIFIED)
            } else if !self.job.inputs_match() {
                Some(INPUT_CHANGED)
            } else {
                None
            };
            if let Some(reason) = reason {
                completion.status = Status::Stale;
                completion.reason = Some(reason.into());
            }
            completion
        })
    }
}

// Both runners enforce their own wall-clock limits and support cooperative
// cancellation. Keep the workspace reader on the calling thread. A channel
// wakes it immediately on a quick computation without a polling delay.
fn observe(
    active: &mut impl FnMut() -> bool,
    cancelled: &AtomicBool,
    backend: impl FnOnce(&AtomicBool) -> Result<Output, String> + Send,
) -> Result<Output, String> {
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                let result = backend(cancelled);
                let _ = tx.send(());
                result
            })
            .map_err(|_| "Cannot start experiment worker")?;
        while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(50))
        {
            if !active() {
                cancelled.store(true, Ordering::Release);
                break;
            }
        }
        worker
            .join()
            .map_err(|_| "Experiment worker stopped unexpectedly")?
    })
}

#[cfg(test)]
mod tests;
