use super::*;
use serde_json::json;
use std::fs;

fn facts() -> Facts {
    Facts::from([("workers".into(), "4".into())])
}

fn proposal() -> Proposal {
    serde_json::from_value(json!({
        "purpose":"Does a fourth worker increase throughput?",
        "expected_cost":"Four model evaluations",
        "outcomes":[
            {"label":"Increases","effect":"Schedule the fourth worker"},
            {"label":"Plateaus","effect":"Keep the current schedule"}
        ],
        "fact_refs":["workers"],
        "input":{"backend":"numerical","spec":{
            "kind":"sweep","start":1,"step":1,"count":4,"expression":"x 2 * 12 + 19 min"
        }}
    }))
    .unwrap()
}

fn book(require_approval: bool) -> Book {
    let mut book = Book::decode("").unwrap();
    book.configure(
        Settings {
            enabled: true,
            require_approval,
            ..Default::default()
        },
        1,
    )
    .unwrap();
    book
}

fn reload(book: &Book) -> Book {
    Book::decode(&book.encode().unwrap()).unwrap()
}

fn pending() -> (Book, String) {
    let mut book = book(true);
    assert!(
        book.propose(proposal(), &facts(), 2, "propose")
            .unwrap()
            .is_none()
    );
    let id = book.jobs[0].id.clone();
    assert_eq!(book.jobs[0].status, Status::Pending);
    assert!(book.jobs[0].attempt.is_none());
    (reload(&book), id)
}

fn automatic() -> (Book, Claim) {
    let mut book = book(false);
    let claim = book
        .propose(proposal(), &facts(), 2, "perform")
        .unwrap()
        .unwrap();
    (reload(&book), claim)
}

#[test]
fn off_precedes_even_validation_and_source_access() {
    let mut book = Book::decode("{}").unwrap();
    assert_eq!(book.settings, Settings::default());
    let mut invalid = proposal();
    invalid.fact_refs.clear();
    invalid.expected_cost.clear();
    assert_eq!(
        book.propose(invalid, &Facts::new(), 2, "off").unwrap_err(),
        OFF
    );
    let mut off = Settings {
        root: Some("unavailable".into()),
        ..Default::default()
    };
    off.container.enabled = true;
    book.configure(off, 2).unwrap();
    let mut request = proposal();
    request.input = Input::Container(ContainerSpec {
        image: "invalid".into(),
        argv: vec![],
        files: vec![],
    });
    assert_eq!(book.propose(request, &facts(), 3, "off").unwrap_err(), OFF);
    assert_eq!(
        book.approve("missing", &facts(), 3, "off").unwrap_err(),
        OFF
    );
    assert!(book.jobs.is_empty());
}

#[test]
fn enabled_runs_once_and_records_replayable_evidence() {
    let (mut book, claim) = automatic();
    let job = &book.jobs[0];
    assert!(book.active(&claim, &facts()));
    assert_eq!(job.proposal, proposal());
    assert_eq!(job.status, Status::Running);
    assert!(!job.attempt.as_ref().unwrap().explicitly_approved);
    let completed = claim.run(|| book.active(&claim, &facts()));
    let repeated = claim.run(|| panic!("duplicate execution"));
    assert!(std::ptr::eq(completed, repeated));
    assert!(book.finish(&claim, completed, &facts(), 3));
    assert!(!book.finish(&claim, completed, &facts(), 4));
    let mut book = reload(&book);
    assert_eq!(book.jobs[0].status, Status::Succeeded);
    assert_eq!(book.jobs[0].revision, 3);
    assert!(book.jobs[0].elapsed_ms.is_some());
    assert_eq!(book.jobs[0].events.len(), 3);
    let Some(Output::Numerical(result)) = &book.jobs[0].result else {
        panic!("missing numerical result")
    };
    assert_eq!(result.points[3].y, 19.0);
    assert!(book.propose(proposal(), &facts(), 4, "perform").is_err());
    assert!(book.cancel(&claim.id, 4).is_err());
    assert_eq!(book.jobs.len(), 1);
}

#[test]
fn explicit_approval_is_one_shot_and_survives_reload() {
    let (mut book, id) = pending();
    let claim = book
        .approve(&id, &facts(), 3, "approve-123")
        .unwrap()
        .unwrap();
    let mut book = reload(&book);
    assert!(book.jobs[0].attempt.as_ref().unwrap().explicitly_approved);
    assert!(!book.encode().unwrap().contains("approve-123"));
    assert!(book.approve(&id, &facts(), 4, "approve-123").is_err());
    assert!(book.approve(&id, &facts(), 4, "different").is_err());
    assert!(
        book.propose(proposal(), &facts(), 4, "approve-123")
            .is_err()
    );
    let completed = claim.run(|| book.active(&claim, &facts()));
    assert!(book.finish(&claim, completed, &facts(), 4));
    assert_eq!(book.jobs[0].status, Status::Succeeded);
}

#[test]
fn pending_cancellation_never_yields_a_claim() {
    let (mut book, id) = pending();
    book.cancel(&id, 3).unwrap();
    book.cancel(&id, 4).unwrap();
    assert!(book.approve(&id, &facts(), 5, "attempt").is_err());
    assert_eq!(book.jobs[0].status, Status::Cancelled);
    assert_eq!(book.jobs[0].revision, 3);
    assert!(book.jobs[0].attempt.is_none());
    assert!(book.jobs[0].result.is_none());
}

#[test]
fn cancellation_during_execution_stops_the_approved_worker_and_wins_publication() {
    let (mut book, claim) = automatic();
    let (tx, rx) = mpsc::channel();
    let observed = AtomicBool::new(false);
    let mut reads = 0;
    let completed = claim.run_with(
        || {
            reads += 1;
            if reads == 2 {
                let mut other = reload(&book);
                other.cancel(&claim.id, 3).unwrap();
                book = reload(&other);
                tx.send(()).unwrap();
            }
            book.active(&claim, &facts())
        },
        {
            let observed = &observed;
            move |cancelled| {
                rx.recv_timeout(Duration::from_secs(2)).unwrap();
                let deadline = Instant::now() + Duration::from_secs(2);
                while !cancelled.load(Ordering::Acquire) {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
                observed.store(true, Ordering::Release);
                Err("cancelled".into())
            }
        },
    );
    assert!(observed.load(Ordering::Acquire));
    assert!(!book.finish(&claim, completed, &facts(), 4));
    assert_eq!(book.jobs[0].status, Status::Cancelled);
    assert!(book.jobs[0].result.is_none());
}

#[test]
fn lost_authorization_stops_before_execution_or_suppresses_late_result() {
    for before_run in [true, false] {
        let (mut book, claim) = automatic();
        let mut reads = 0;
        let called = AtomicBool::new(false);
        let completed = claim.run_with(
            || {
                reads += 1;
                !before_run && reads == 1
            },
            |_| {
                called.store(true, Ordering::Release);
                Err("backend result".into())
            },
        );
        assert_eq!(called.load(Ordering::Acquire), !before_run);
        assert!(book.finish(&claim, completed, &facts(), 3));
        assert_eq!(book.jobs[0].status, Status::Stale);
        assert!(book.jobs[0].result.is_none());
    }
}

#[test]
fn result_must_match_the_claim_and_cannot_override_a_later_cancel() {
    let (mut book, a) = automatic();
    // The same operation ID in a different workspace is still a different
    // authorization. Only that workspace's own completion can be published.
    let (mut other, b) = automatic();
    let completed = a.run(|| book.active(&a, &facts()));
    b.run(|| other.active(&b, &facts()));
    assert!(!other.finish(&b, completed, &facts(), 4));
    book.cancel(&a.id, 4).unwrap();
    assert!(!book.finish(&a, completed, &facts(), 5));
    assert_eq!(book.jobs[0].status, Status::Cancelled);
    assert!(book.jobs[0].late_result.is_none());
    assert_eq!(other.jobs[0].status, Status::Running);
}

#[test]
fn altered_fact_or_proposal_invalidates_approval() {
    for change in 0..4 {
        let (mut book, id) = pending();
        let mut assumptions = facts();
        match change {
            0 => assumptions.clear(),
            1 => *assumptions.get_mut("workers").unwrap() = "5".into(),
            2 => book.jobs[0].proposal.purpose = "Different decision".into(),
            _ => book.jobs[0].snapshot_id = "different".into(),
        }
        assert!(
            book.approve(&id, &assumptions, 3, "attempt")
                .unwrap()
                .is_none()
        );
        assert_eq!(book.jobs[0].status, Status::Stale);
        assert!(book.jobs[0].attempt.is_none());
        assert!(book.approve(&id, &facts(), 4, "retry").is_err());
    }
}

#[test]
fn changed_policy_or_linked_fact_archives_late_work_but_unrelated_edits_do_not() {
    let (mut book, claim) = automatic();
    let mut augmented = facts();
    augmented.insert("independent".into(), "different".into());
    book.invalidate(&augmented, 3);
    assert!(book.active(&claim, &augmented));
    let completed = claim.run(|| book.active(&claim, &facts()));
    let mut changed = reload(&book);
    assert!(changed.finish(&claim, completed, &Facts::new(), 4));
    assert_eq!(changed.jobs[0].status, Status::Stale);
    assert!(changed.jobs[0].result.is_none());
    assert_eq!(changed.jobs[0].late_result, completed.output);

    let mut disabled = reload(&book);
    disabled.configure(Settings::default(), 4).unwrap();
    assert!(!disabled.active(&claim, &facts()));
    assert!(disabled.finish(&claim, completed, &facts(), 5));
    assert!(!disabled.finish(&claim, completed, &facts(), 6));
    assert_eq!(disabled.jobs[0].status, Status::Stale);
    assert!(disabled.jobs[0].result.is_none());
    assert_eq!(disabled.jobs[0].late_result, completed.output);

    assert!(book.finish(&claim, completed, &augmented, 4));
    book.invalidate(&Facts::new(), 5);
    assert_eq!(book.jobs[0].status, Status::Stale);
    assert_eq!(book.jobs[0].events[2].status, Status::Succeeded);
    assert!(book.jobs[0].result.is_some(), "keep historical evidence");
    book.invalidate(&facts(), 6);
    assert_eq!(book.jobs[0].revision, 5);
}

#[test]
fn requiring_approval_cannot_be_bypassed_by_reconfiguring_a_pending_proposal() {
    let (mut book, id) = pending();
    let original = book.settings.clone();
    book.configure(
        Settings {
            enabled: true,
            ..Default::default()
        },
        3,
    )
    .unwrap();
    book.configure(original, 4).unwrap();
    assert_eq!(book.jobs[0].status, Status::Stale);
    assert!(book.approve(&id, &facts(), 5, "late").is_err());
}

#[test]
fn invalid_unbounded_or_unrelated_proposals_do_not_enter_history() {
    let mut book = book(false);
    for change in 0..10 {
        let mut p = proposal();
        match change {
            0 => p.purpose = " ".into(),
            1 => p.expected_cost = "x".repeat(513),
            2 => p.outcomes.clear(),
            3 => p.outcomes[0].effect.clear(),
            4 => p.outcomes[1].label = p.outcomes[0].label.to_uppercase(),
            5 => p.outcomes[1].effect = p.outcomes[0].effect.clone(),
            6 => p.fact_refs.push("unknown".into()),
            7 => p.fact_refs.push("workers".into()),
            8 => {
                p.input = Input::Numerical(NumericalSpec::Sweep {
                    start: f64::NAN,
                    step: 1.0,
                    count: 2,
                    expression: "x".into(),
                })
            }
            _ => {
                p.input = Input::Numerical(NumericalSpec::Simulation {
                    seed: 0,
                    trials: 1,
                    expression: "x".repeat(MAX_PLAN_BYTES),
                })
            }
        }
        assert!(book.propose(p, &facts(), 2, "invalid").is_err());
    }
    assert!(book.jobs.is_empty());
    for field in [
        "transcript",
        "command",
        "env",
        "approved",
        "result",
        "settings",
    ] {
        let mut encoded = serde_json::to_value(proposal()).unwrap();
        encoded[field] = json!("untrusted");
        assert!(serde_json::from_value::<Proposal>(encoded).is_err());
    }
    for backend in ["process", "host", "remote"] {
        let mut encoded = serde_json::to_value(proposal()).unwrap();
        encoded["input"]["backend"] = json!(backend);
        assert!(serde_json::from_value::<Proposal>(encoded).is_err());
    }
}

#[test]
fn failed_calculation_and_timeout_are_terminal_attempts_without_evidence() {
    let mut book = book(false);
    let mut p = proposal();
    p.input = Input::Numerical(NumericalSpec::Sweep {
        start: 0.0,
        step: 1.0,
        count: 2,
        expression: "1 x /".into(),
    });
    let claim = book.propose(p, &facts(), 2, "zero").unwrap().unwrap();
    let completed = claim.run(|| true);
    assert!(book.finish(&claim, completed, &facts(), 3));
    assert_eq!(book.jobs[0].status, Status::Failed);
    assert!(book.jobs[0].reason.as_ref().unwrap().contains("non-finite"));
    assert!(book.jobs[0].result.is_none());
    assert!(book.jobs[0].attempt.is_some());
    for message in [
        "Container experiment timed out",
        "numerical experiment exceeded its wall-clock limit",
    ] {
        let claim = book
            .propose(proposal(), &facts(), 4, message)
            .unwrap()
            .unwrap();
        let completed = claim.run_with(|| true, |_| Err(message.into()));
        assert!(book.finish(&claim, completed, &facts(), 5));
        let last = book.jobs.last().unwrap();
        assert_eq!(last.status, Status::TimedOut);
        assert!(last.result.is_none());
        assert!(last.attempt.is_some());
    }
}

#[test]
fn nonfinite_results_and_control_sequences_are_never_published() {
    let invalid = Completion::classify(
        Ok(Output::Numerical(NumericalResult {
            kind: "sweep".into(),
            steps: 1,
            metrics: BTreeMap::from([("mean".into(), f64::INFINITY)]),
            points: vec![],
        })),
        Duration::ZERO,
    );
    assert_eq!(invalid.status, Status::Failed);
    assert!(invalid.output.is_none());

    let failed = Completion::classify(
        Ok(Output::Container(ContainerOutput {
            exit_code: 2,
            elapsed_ms: 0,
            truncated: false,
            stdout: "\x1b[31mraw\x00\ntext".into(),
            stderr: "😀".repeat(16384),
        })),
        Duration::ZERO,
    );
    assert_eq!(failed.status, Status::Failed);
    let Some(Output::Container(log)) = failed.output else {
        panic!("missing diagnostic log")
    };
    assert!(log.truncated);
    assert_eq!(log.stdout, "[31mraw\ntext");
    assert_eq!(log.stderr.len(), 32 * 1024);
}

#[test]
fn corrupt_duplicate_ids_and_replay_after_capacity_are_rejected() {
    assert!(Book::decode("{").is_err());
    let (mut book, _) = pending();
    book.jobs.push(book.jobs[0].clone());
    assert!(Book::decode(&book.encode().unwrap()).is_err());
    book.jobs.pop();
    for n in 1..MAX_JOBS {
        book.propose(proposal(), &facts(), n as u64 + 2, &n.to_string())
            .unwrap();
    }
    assert!(book.propose(proposal(), &facts(), 100, "extra").is_err());
    assert_eq!(reload(&book).jobs.len(), MAX_JOBS);
}

#[test]
fn local_snapshot_requires_authorized_files_and_fresh_inputs_before_and_after_run() {
    use std::hash::{BuildHasher, RandomState};

    let root = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!(
            "prospector-job-{}-{}",
            std::process::id(),
            RandomState::new().hash_one(Instant::now()),
        ));
    fs::create_dir(&root).unwrap();
    let source = root.join("input.txt");
    fs::write(&source, "file contents should stay private").unwrap();
    let image = format!("sha256:{}", "a".repeat(64));
    let settings = Settings {
        enabled: true,
        require_approval: true,
        root: Some(root.to_str().unwrap().into()),
        container: ContainerPolicy {
            enabled: true,
            allowed_images: vec![image.clone()],
            ..Default::default()
        },
    };
    let make_request = |file: &str| Proposal {
        input: Input::Container(ContainerSpec {
            image: image.clone(),
            argv: vec!["/bin/cat".into(), "input.txt".into()],
            files: vec![file.into()],
        }),
        ..proposal()
    };
    let mut book = book(true);
    assert!(
        book.propose(make_request("input.txt"), &facts(), 2, "container-off")
            .is_err()
    );
    let mut wrong = settings.clone();
    wrong.root = Some(".".into());
    assert!(book.configure(wrong, 2).is_err());
    let mut alternative = Book::default();
    alternative
        .configure(
            Settings {
                require_approval: false,
                ..settings.clone()
            },
            2,
        )
        .unwrap();
    let mut two = two_steps();
    two.follow_up.as_mut().unwrap().proposal.input = make_request("input.txt").input;
    let parent = alternative
        .propose(two, &facts(), 3, "precondition")
        .unwrap()
        .unwrap();
    let first_result = parent.run(|| alternative.active(&parent, &facts()));
    assert!(alternative.finish(&parent, first_result, &facts(), 4));
    book.configure(settings, 2).unwrap();
    for file in ["../input.txt", ".env", "missing.txt"] {
        assert!(
            book.propose(make_request(file), &facts(), 3, "unsafe")
                .is_err()
        );
    }
    assert!(
        book.propose(make_request("input.txt"), &facts(), 3, "safe")
            .unwrap()
            .is_none()
    );
    assert!(
        !book
            .encode()
            .unwrap()
            .contains("file contents should stay private")
    );
    let id = book.jobs[0].id.clone();
    let mut disabled = reload(&book);
    let revoked = disabled
        .approve(&id, &facts(), 4, "enable-then-revoke")
        .unwrap()
        .unwrap();
    let mut reads = 0;
    let called = AtomicBool::new(false);
    let blocked = revoked.run_with(
        || {
            reads += 1;
            if reads == 2 {
                disabled.configure(Settings::default(), 5).unwrap();
            }
            disabled.active(&revoked, &facts())
        },
        |_| {
            called.store(true, Ordering::Release);
            Err("unexpected invocation".into())
        },
    );
    assert!(!called.load(Ordering::Acquire));
    assert_eq!(blocked.status, Status::Stale);

    let mut delayed = reload(&book);
    let delayed_claim = delayed
        .approve(&id, &facts(), 4, "delayed")
        .unwrap()
        .unwrap();
    let mut authorized = reload(&book);
    let claim = authorized
        .approve(&id, &facts(), 4, "approve")
        .unwrap()
        .unwrap();
    let completed = claim.run_with(
        || authorized.active(&claim, &facts()),
        |_| {
            Ok(Output::Container(ContainerOutput {
                exit_code: 0,
                stdout: "done".into(),
                stderr: String::new(),
                truncated: false,
                elapsed_ms: 1,
            }))
        },
    );
    assert_eq!(completed.status, Status::Succeeded);
    fs::write(&source, "changed input").unwrap();
    assert!(
        alternative
            .follow_up(&parent.id, &facts(), 4, "next")
            .unwrap()
            .is_none()
    );
    assert_eq!(alternative.jobs.len(), 1);
    assert_eq!(alternative.jobs[0].status, Status::Succeeded);
    assert!(
        alternative.jobs[0]
            .follow_up_note
            .as_ref()
            .unwrap()
            .contains(INPUT_CHANGED)
    );
    assert!(book.approve(&id, &facts(), 4, "approve").unwrap().is_none());
    assert_eq!(book.jobs[0].status, Status::Stale);
    let called = AtomicBool::new(false);
    let rejected = delayed_claim.run_with(
        || delayed.active(&delayed_claim, &facts()),
        |_| {
            called.store(true, Ordering::Release);
            Err("unexpected invocation".into())
        },
    );
    assert!(!called.load(Ordering::Acquire));
    assert_eq!(rejected.status, Status::Stale);
    assert!(authorized.finish(&claim, completed, &facts(), 5));
    assert_eq!(authorized.jobs[0].status, Status::Stale);
    assert!(authorized.jobs[0].result.is_none());
    assert_eq!(authorized.jobs[0].late_result, completed.output);
    fs::remove_file(source).unwrap();
    fs::remove_dir(root).unwrap();
}

fn two_steps() -> Proposal {
    let mut request = serde_json::to_value(proposal()).unwrap();
    request["follow_up"] = json!({
        "metric":"max",
        "comparison":"at_least",
        "threshold":19,
        "proposal":{
            "purpose":"Which worker count first reaches 19 units per hour?",
            "expected_cost":"Four threshold candidates",
            "outcomes":[
                {"label":"Reached","effect":"Use the smallest passing count"},
                {"label":"Missed","effect":"Revise the target"}
            ],
            "input":{"backend":"numerical","spec":{
                "kind":"threshold","start":1,"step":1,"count":4,
                "expression":"x 2 * 12 + 19 min","target":19,"comparison":"at_least"
            }}
        }
    });
    serde_json::from_value(request).unwrap()
}

fn observation() -> Observation {
    Observation {
        text: "The operator reported a successful trial".into(),
        quote: "Run 8\nresult = pass".into(),
        source: "Lab notebook, entry 8".into(),
        scope: "One manual trial on the test rig".into(),
    }
}

#[test]
fn automatic_and_approved_claims_share_one_workspace_slot() {
    let (mut auto, first) = automatic();
    let prior = auto.encode().unwrap();
    assert!(auto.propose(proposal(), &facts(), 3, "another").is_err());
    assert_eq!(auto.encode().unwrap(), prior);
    auto.cancel(&first.id, 3).unwrap();
    assert!(
        auto.propose(proposal(), &facts(), 4, "another")
            .unwrap()
            .is_some()
    );

    let (mut manual, id) = pending();
    let first = manual
        .approve(&id, &facts(), 3, "approve-a")
        .unwrap()
        .unwrap();
    assert!(
        manual
            .propose(proposal(), &facts(), 4, "propose-b")
            .unwrap()
            .is_none()
    );
    let mut manual = reload(&manual);
    let next = manual.jobs[1].id.clone();
    assert!(manual.approve(&next, &facts(), 5, "approve-b").is_err());
    assert_eq!(manual.jobs[1].status, Status::Pending);
    assert!(manual.jobs[1].attempt.is_none());
    let completed = first.run(|| manual.active(&first, &facts()));
    assert!(manual.finish(&first, completed, &facts(), 5));
    assert!(
        manual
            .approve(&next, &facts(), 6, "approve-b")
            .unwrap()
            .is_some()
    );
}

#[test]
fn matched_follow_up_is_one_shot_decision_scoped_and_inherits_assumptions() {
    let mut book = book(false);
    let mut context = facts();
    context.insert("@decision/staffing".into(), "steady demand".into());
    let first = book
        .propose_for("staffing", two_steps(), &context, 2, "plan")
        .unwrap()
        .unwrap();
    let mut book = reload(&book);
    assert!(
        book.follow_up(&first.id, &context, 2, "early")
            .unwrap()
            .is_none()
    );
    let result = first.run(|| book.active(&first, &context));
    assert!(book.finish(&first, result, &context, 3));
    let before_save = reload(&book);
    let child = book
        .follow_up(&first.id, &context, 3, "next")
        .unwrap()
        .unwrap();
    assert!(!before_save.active(&child, &context));
    let mut book = reload(&book);
    assert_eq!(book.jobs.len(), 2);
    assert_eq!(book.jobs[0].status, Status::Succeeded);
    assert_eq!(book.jobs[1].status, Status::Running);
    assert_eq!(book.jobs[1].parent_id.as_ref(), Some(&first.id));
    assert_eq!(book.jobs[1].decision_id, "staffing");
    assert!(book.jobs[1].proposal.follow_up.is_none());
    assert!(
        book.follow_up(&first.id, &context, 3, "duplicate")
            .unwrap()
            .is_none()
    );
    assert!(book.active(&child, &context));
    let result = child.run(|| book.active(&child, &context));
    assert!(book.finish(&child, result, &context, 4));
    assert!(
        book.follow_up(&child.id, &context, 4, "third")
            .unwrap()
            .is_none()
    );
    assert!(
        book.follow_up(&first.id, &context, 3, "repeat")
            .unwrap()
            .is_none()
    );
    let Some(Output::Numerical(second)) = &book.jobs[1].result else {
        panic!("missing threshold")
    };
    assert_eq!(second.metrics["first_x"], 4.0);
    assert_eq!(book.jobs.len(), 2);

    let mut changed = reload(&book);
    context.insert("workers".into(), "5".into());
    changed.invalidate(&context, 5);
    assert!(changed.jobs.iter().all(|j| j.status == Status::Stale));
    context.insert("workers".into(), "4".into());
    context.insert("@decision/staffing".into(), "seasonal demand".into());
    book.invalidate(&context, 5);
    assert!(book.jobs.iter().all(|j| j.status == Status::Stale));
}

#[test]
fn separate_approval_is_required_for_a_matched_second_step() {
    let mut book = book(true);
    let mut plan = two_steps();
    let when = plan.follow_up.as_mut().unwrap();
    when.metric = "min".into();
    when.threshold = 14.0;
    when.comparison = Comparison::AtMost;
    assert!(book.propose(plan, &facts(), 2, "plan").unwrap().is_none());
    let id = book.jobs[0].id.clone();
    let first = book.approve(&id, &facts(), 3, "first").unwrap().unwrap();
    let result = first.run(|| book.active(&first, &facts()));
    assert!(book.finish(&first, result, &facts(), 4));
    assert!(book.follow_up(&id, &facts(), 4, "next").unwrap().is_none());
    assert!(book.follow_up(&id, &facts(), 4, "again").unwrap().is_none());
    let mut book = reload(&book);
    assert_eq!(book.jobs.len(), 2);
    assert_eq!(book.jobs[1].status, Status::Pending);
    assert!(book.jobs[1].attempt.is_none());
    let child_id = book.jobs[1].id.clone();
    let child = book
        .approve(&child_id, &facts(), 5, "second")
        .unwrap()
        .unwrap();
    assert!(book.jobs[1].attempt.as_ref().unwrap().explicitly_approved);
    assert!(book.active(&child, &facts()));
}

#[test]
fn missing_metrics_unmet_conditions_and_invalid_child_inputs_preserve_the_first_result() {
    for case in 0..5 {
        let mut book = book(false);
        let mut plan = two_steps();
        let next = plan.follow_up.as_mut().unwrap();
        let mut context = facts();
        match case {
            0 => next.metric = "unreported".into(),
            1 => next.threshold = 20.0,
            2 => {
                context.insert("target".into(), "19".into());
                next.proposal.fact_refs.push("target".into());
            }
            3 => next.comparison = Comparison::AtMost,
            _ => {}
        }
        if case == 3 {
            next.threshold = 18.0;
        }
        let first = book.propose(plan, &context, 2, "plan").unwrap().unwrap();
        context.remove("target");
        let completed = first.run(|| book.active(&first, &context));
        assert!(book.finish(&first, completed, &context, 3));
        let token = if case == 4 { "plan" } else { "next" };
        assert!(
            book.follow_up(&first.id, &context, 3, token)
                .unwrap()
                .is_none()
        );
        let mut book = reload(&book);
        assert!(
            book.follow_up(&first.id, &context, 3, "retry")
                .unwrap()
                .is_none()
        );
        assert_eq!(book.jobs.len(), 1);
        assert_eq!(book.jobs[0].status, Status::Succeeded);
        assert_eq!(book.jobs[0].result, completed.output);
        assert!(book.jobs[0].follow_up_note.is_some());
    }
}

#[test]
fn completed_first_step_survives_full_history() {
    let mut book = book(true);
    for n in 0..MAX_JOBS - 1 {
        assert!(
            book.propose(proposal(), &facts(), n as u64 + 2, &format!("pending-{n}"))
                .unwrap()
                .is_none()
        );
    }
    assert!(
        book.propose(two_steps(), &facts(), 90, "last")
            .unwrap()
            .is_none()
    );
    let id = book.jobs.last().unwrap().id.clone();
    let claim = book.approve(&id, &facts(), 91, "first").unwrap().unwrap();
    let completed = claim.run(|| book.active(&claim, &facts()));
    assert!(book.finish(&claim, completed, &facts(), 92));
    assert!(book.follow_up(&id, &facts(), 92, "next").unwrap().is_none());
    assert_eq!(book.jobs.len(), MAX_JOBS);
    let last = book.jobs.last().unwrap();
    assert_eq!(last.status, Status::Succeeded);
    assert!(last.result.is_some());
    assert!(
        last.follow_up_note
            .as_deref()
            .unwrap()
            .contains("already has")
    );
}

#[test]
fn nested_plans_invalid_conditions_and_extra_fields_are_rejected_before_execution() {
    let encoded = serde_json::to_value(two_steps()).unwrap();
    let mut nested = encoded.clone();
    nested["follow_up"]["proposal"]["follow_up"] = encoded["follow_up"].clone();
    assert!(serde_json::from_value::<Proposal>(nested).is_err());
    for extra in [
        json!({"comparison":"run_if"}),
        json!({"threshold":"Infinity"}),
        json!({"script":"run"}),
    ] {
        let mut malformed = encoded.clone();
        malformed["follow_up"]
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(serde_json::from_value::<Proposal>(malformed).is_err());
    }
    let mut book = book(false);
    for case in 0..4 {
        let mut plan = two_steps();
        let next = plan.follow_up.as_mut().unwrap();
        match case {
            0 => next.threshold = f64::NAN,
            1 => next.metric = "mean > 0".into(),
            2 => next.proposal.fact_refs.push("missing".into()),
            _ => next.proposal.outcomes.clear(),
        }
        assert!(book.propose(plan, &facts(), 2, "plan").is_err());
    }
    assert!(book.jobs.is_empty());
}

#[test]
fn stale_race_archives_the_actual_output_only_once_and_cannot_trigger_follow_up() {
    let mut book = book(false);
    let first = book
        .propose(two_steps(), &facts(), 2, "root")
        .unwrap()
        .unwrap();
    let mut reads = 0;
    let Input::Numerical(spec) = &first.job.proposal.input else {
        unreachable!()
    };
    let output = numerical::run(spec, &AtomicBool::new(false)).unwrap();
    let completed = first.run_with(
        || {
            reads += 1;
            if reads == 2 {
                book.invalidate(&Facts::new(), 3);
            }
            book.active(&first, &facts())
        },
        |_| Ok(Output::Numerical(output)),
    );
    assert_eq!(completed.status, Status::Stale);
    assert!(completed.output.is_some());
    assert_eq!(book.jobs[0].status, Status::Stale);
    book.import_result(&first.id, observation(), 4).unwrap();
    let mut book = reload(&book);
    assert!(book.finish(&first, completed, &Facts::new(), 5));
    assert!(!book.finish(&first, completed, &facts(), 6));
    assert!(
        book.follow_up(&first.id, &facts(), 5, "next")
            .unwrap()
            .is_none()
    );
    let job = &book.jobs[0];
    assert_eq!(book.jobs.len(), 1);
    assert!(job.result.is_none());
    assert_eq!(job.status, Status::Stale);
    assert_eq!(job.observations.len(), 1);
    assert_eq!(job.late_result, completed.output);
    assert_eq!(job.revision, 5);
    assert!(job.reason.as_deref().unwrap().contains("historical"));
}

#[test]
fn imported_observations_are_attributed_unverified_and_never_change_a_result() {
    for failure in [
        "runner unavailable",
        "Container experiment timed out",
        "stale",
    ] {
        let mut book = book(false);
        let claim = book
            .propose(two_steps(), &facts(), 2, "first")
            .unwrap()
            .unwrap();
        let completed = claim.run_with(|| true, |_| Err(failure.into()));
        if failure == "stale" {
            book.invalidate(&Facts::new(), 3);
        } else {
            assert!(book.finish(&claim, completed, &facts(), 3));
        }
        book.configure(Settings::default(), 4).unwrap();
        let original = book.jobs[0].clone();
        book.import_result(&claim.id, observation(), 5).unwrap();
        let mut book = reload(&book);
        assert!(!book.settings.enabled);
        assert!(
            book.follow_up(&claim.id, &facts(), 5, "never")
                .unwrap()
                .is_none()
        );
        assert_eq!(book.jobs.len(), 1);
        let job = &book.jobs[0];
        assert_eq!(job.status, original.status);
        assert_eq!(job.result, original.result);
        assert_eq!(job.reason, original.reason);
        assert_eq!(job.events, original.events);
        assert_eq!(job.observations[0].observation, observation());
        assert_eq!(job.observations[0].revision, 5);
        assert_eq!(
            serde_json::to_value(job).unwrap()["observations"][0]["verification"],
            "host_unverified"
        );
    }
}

#[test]
fn imports_are_bounded_and_cannot_claim_verification_or_modify_ineligible_jobs() {
    let (mut book, id) = pending();
    assert!(book.import_result(&id, observation(), 3).is_err());
    assert!(book.import_result("unknown", observation(), 3).is_err());
    let claim = book.approve(&id, &facts(), 3, "approve").unwrap().unwrap();
    assert!(book.import_result(&id, observation(), 4).is_err());
    let mut cancelled = reload(&book);
    cancelled.cancel(&id, 4).unwrap();
    assert!(cancelled.import_result(&id, observation(), 5).is_err());
    let completed = claim.run(|| true);
    assert!(book.finish(&claim, completed, &facts(), 4));
    assert!(book.import_result(&id, observation(), 5).is_err());
    book.invalidate(&Facts::new(), 5);
    for field in [
        "verification",
        "number",
        "guaranteed",
        "status",
        "result",
        "transcript",
    ] {
        let mut data = serde_json::to_value(observation()).unwrap();
        data[field] = json!(true);
        assert!(serde_json::from_value::<Observation>(data).is_err());
    }
    for case in 0..5 {
        let mut supplied = observation();
        match case {
            0 => supplied.text = " ".into(),
            1 => supplied.source.clear(),
            2 => supplied.scope = "x".repeat(1025),
            3 => supplied.quote = "x".repeat(4097),
            _ => supplied.quote = "\x1b[31m".into(),
        }
        assert!(book.import_result(&id, supplied, 6).is_err());
    }
    let original = book.jobs[0].result.clone();
    for n in 0..MAX_OBSERVATIONS {
        let mut supplied = observation();
        supplied.text = format!("Independent report {n}");
        book.import_result(&id, supplied.clone(), n as u64 + 6)
            .unwrap();
        assert!(book.import_result(&id, supplied, n as u64 + 7).is_err());
    }
    assert!(book.import_result(&id, observation(), 20).is_err());
    assert_eq!(book.jobs[0].status, Status::Stale);
    assert_eq!(book.jobs[0].result, original);
    assert_eq!(book.jobs[0].observations.len(), MAX_OBSERVATIONS);
}

#[test]
fn historical_single_step_wire_shape_and_approval_identity_still_work() {
    let (mut book, id) = pending();
    let job = &book.jobs[0];
    let legacy = fingerprint((
        &job.id,
        &job.decision_id,
        &job.proposal,
        &job.snapshot_id,
        &job.settings,
        &job.assumptions,
    ))
    .unwrap();
    assert_eq!(job.review_id, legacy);
    let raw = book.encode().unwrap();
    for absent in ["follow_up", "parent_id", "late_result", "observations"] {
        assert!(!raw.contains(absent));
    }
    assert!(book.approve(&id, &facts(), 3, "approve").unwrap().is_some());
}
