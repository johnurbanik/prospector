use super::*;

#[test]
fn a_percentile_label_can_only_supply_a_complete_percentile_and_measured_units_must_match() {
    let patch = |q: &str, v: u32, u: &str| {
        json!({"patch":{"facts":[{"id":"test","text":"reported value","quote":q,"value":v,"unit":u,"quality":"exact"}]}}).to_string()
    };
    assert!(parse(&patch("p99", 99, "%"), "fleet p99 latency", &Value::Null).is_ok());
    for text in ["xp99", "p99.5", "p998", "p99_test"] {
        assert!(parse(&patch("p99", 99, "%"), text, &Value::Null).is_err());
    }
    assert!(parse(&patch("3 ms", 3, "MiB"), "3 ms", &Value::Null).is_err());
    assert!(parse(&patch("3 MiB", 3, "MiB"), "3 MiB", &Value::Null).is_ok());
}

#[test]
fn potential_changes_remain_previews_despite_omitted_or_false_flags() {
    let raw = r#"{"patch":{"recommendation":"Preserve the record."},"preview":false}"#;
    for text in [
        "What if the limit were higher?",
        "WHAT-IF we allowed an exception?",
        "What happens if we cut the budget?",
        "Suppose we had an extra day.",
        "Would this work if the cap changed?",
        "Try the change without saving.",
    ] {
        assert!(parse(raw, text, &Value::Null).unwrap().preview);
        assert!(
            propose("mock", None, text, Intent::Advise, &Value::Null, 100)
                .unwrap()
                .preview
        );
    }
    let actual = "The actual limit is higher.";
    assert!(!parse(raw, actual, &Value::Null).unwrap().preview);
    assert!(
        parse(&raw.replace("false", "true"), actual, &Value::Null)
            .unwrap()
            .preview
    );
    assert!(
        parse(
            r#"{"clarification":"Which?","preview":false}"#,
            actual,
            &Value::Null
        )
        .is_err()
    );
}

#[test]
fn quoted_numbers_have_exact_sign_precision_and_token_boundaries() {
    for (text, quote, value, upper, valid) in [
        ("Quota 1,024.50 ms", "1,024.50", 1024.5, None, true),
        (
            "Quota (12,345,678 ms)",
            "12,345,678",
            12345678.0,
            None,
            true,
        ),
        ("Quota 1,024.50 ms", "024.50", 24.5, None, false),
        ("Quota 1,024.50 ms", "1,024.50", 1024.0, None, false),
        ("Measured −.125 s", "−.125", -0.125, None, true),
        ("Measured −.125 s", ".125", 0.125, None, false),
        ("Lost -12 ms", "-12", 12.0, None, false),
        ("Delay 1.5e-3 s", "1.5e-3", 0.0015, None, true),
        ("Delay 1.5e-3 s", "1.5", 1.5, None, false),
        ("Delay 1.5e-3 s", "1.5e-3", 3.0, None, false),
        ("Known 2E+3 ms", "2E+3", 2000.0, None, true),
        ("Cap 180 ms", "18", 18.0, None, false),
        ("p99 700 ms", "p99", 99.0, None, false),
        (
            "Value 1.0000000000000001",
            "1.0000000000000001",
            1.0,
            None,
            false,
        ),
        ("Range 2.50–4.75", "2.50–4.75", 2.5, Some(4.75), true),
        ("Range 2.50–4.75", "2.50–4.75", 2.5, Some(4.7), false),
        ("Range 2.50–4.75", "2.50", 2.5, None, false),
        ("Range [100,200]", "100,200", 100.0, Some(200.0), true),
        ("Range [100,200]", "100", 100.0, None, false),
        ("Range 5 to 17", "5 to 17", 5.0, None, false),
        ("Corrected from 5 to 17", "17", 17.0, None, true),
        ("Range 10-12", "10-12", 10.0, Some(12.0), true),
        ("Range -4..-1", "-4..-1", -4.0, Some(-1.0), true),
        ("Range 5 to 17", "5", 5.0, Some(17.0), false),
        ("Value 8 ± 2", "8 ± 2", 8.0, Some(10.0), false),
    ] {
        let reply = json!({"patch":{"facts":[{"id":"n","kind":"observed","text":"reported value",
            "quote":quote,"value":value,"upper":upper,"unit":"1","quality":"estimate"}]}});
        assert_eq!(
            parse(&reply.to_string(), text, &Value::Null).is_ok(),
            valid,
            "{text} {value}"
        );
    }
}

#[test]
fn only_sourced_exact_menus_can_be_proposed_and_replacements_require_adoption() {
    let text =
        "Exact additive costs in hours. Cap 8, fixed 1. A costs 6, B costs 7. No locks or bans.";
    let menu = json!({"evidence":"exact_additive","units":["hours"],"caps":[8],"fixed":[1],"target":"hours",
        "groups":[{"A":[6],"B":[7]}],"locked":[],"banned":[],"support":[text]});
    let reply = json!({"patch":{"menu":menu}});
    let fresh = parse(&reply.to_string(), text, &Value::Null).unwrap();
    assert!(!fresh.preview);
    assert!(fresh.patch.unwrap().menu.is_some());
    for current in [json!({"menu":menu}), json!({"joint":{"limit":"time"}})] {
        assert!(
            parse(&reply.to_string(), text, &json!({"decision":current}))
                .unwrap()
                .preview
        );
    }
    for (pointer, bad) in [
        ("/caps/0", json!(4)),
        ("/groups/0/A/0", json!(7)),
        ("/fixed/0", json!(0)),
        ("/locked", json!(["A"])),
        ("/support", json!([])),
        ("/support", json!(["Exact additive costs in hours."])),
        ("/support", json!(["fabricated support"])),
        ("/evidence", json!("individual_p99")),
    ] {
        let mut invalid = menu.clone();
        *invalid.pointer_mut(pointer).unwrap() = bad;
        let reply = json!({"patch":{"menu":invalid}});
        assert!(
            parse(&reply.to_string(), text, &Value::Null).is_err(),
            "accepted {pointer}"
        );
    }
    assert!(
        parse(
            &reply.to_string(),
            &format!("These are p99 estimates. {text}"),
            &Value::Null
        )
        .is_err()
    );
    let mut swapped = reply;
    swapped["patch"]["menu"]["caps"] = json!([1]);
    swapped["patch"]["menu"]["fixed"] = json!([8]);
    assert!(parse(&swapped.to_string(), text, &Value::Null).is_err());
}

#[test]
fn a_partial_or_negated_set_of_model_constraints_cannot_certify_a_minimum() {
    let quote = "Exact additive costs in hours. Cap 8, fixed 1. A costs 6, B costs 7. C costs 20, D costs 25.";
    let check = |rules: &str, locks: Value, bans: Value| {
        let text = format!("{quote} {rules}");
        let proposal = json!({"patch":{"menu":{"evidence":"exact_additive","units":["hours"],"caps":[8],
            "fixed":[1],"target":"hours","groups":[{"A":[6],"B":[7]},{"C":[20],"D":[25]}],
            "locked":locks,"banned":bans,"support":[text]}}});
        parse(&proposal.to_string(), &text, &Value::Null).is_ok()
    };
    let locks = "Require A. Require D.";
    assert!(check(locks, json!(["D", "A"]), json!([])));
    assert!(!check(locks, json!(["A"]), json!([])));
    let bans = "A conflicts with C. Ban B with D.";
    assert!(check(bans, json!([]), json!([["D", "B"], ["A", "C"]])));
    assert!(!check(bans, json!([]), json!([["C", "A"]])));
    assert!(!check(
        "Require A. Require D?",
        json!(["A", "D"]),
        json!([])
    ));
    assert!(!check("I doubt we must use A.", json!(["A"]), json!([])));
    assert!(!check("No locks. Require A.", json!(["A"]), json!([])));
    assert!(!check(
        "Require A. No one voted to require D.",
        json!(["A"]),
        json!([])
    ));
}

#[test]
fn rebinding_an_existing_check_requires_preview_but_an_updated_fact_does_not() {
    let check = json!({"id":"rate","label":"Under limit",
        "rule":{"kind":"compare","left":{"fact":"actual"},"op":"le","right":{"fact":"limit"}}});
    let context = json!({"decision":{"checks":[check]},"facts":[{"id":"actual"},{"id":"limit"}]});
    let text = "The actual limit is 21 ms.";
    let mut reply = json!({"patch":{"checks":[check],"facts":[{"id":"limit","text":"Time limit",
        "quote":"21 ms","value":21,"unit":"ms","quality":"hard_bound"}]}});
    assert!(!parse(&reply.to_string(), text, &context).unwrap().preview);
    reply["patch"]["checks"][0]["rule"]["op"] = json!("gt");
    assert!(parse(&reply.to_string(), text, &context).unwrap().preview);
}

fn numerical_test() -> Value {
    json!({
        "patch":{"reasoning":{
            "explanations":["A transient burst clears by the second tick.","Recurring bursts may accumulate."],
            "candidates":[{"id":"queue","kind":"experiment","text":"Model repeated bursts.",
                 "reason":"A growing backlog rules out the smaller buffer."}]}},
        "experiment":{"purpose":"Check whether bursts overflow the buffer.","expected_cost":"Six ticks.",
            "fact_refs":["burst"],"outcomes":[
                {"label":"overflow","effect":"Use more capacity."},
                {"label":"no overflow","effect":"Keep the proposed capacity."}],
            "input":{"backend":"numerical","spec":{"kind":"queue","arrivals":[3,0],
                "service_per_tick":2,"capacity":1,"repeats":3}}}
    })
}

#[test]
fn eligible_numerical_test_shares_predictions_without_executing() {
    let context = json!({"facts":[{"id":"burst"}],"experiments_enabled":true});
    let proposal = translate(
        "Investigate the burst pattern.",
        Intent::Investigate,
        &context,
        100,
        |prompt| {
            assert!(prompt.contains("Optional numerical experiment"));
            Ok(numerical_test().to_string())
        },
    )
    .unwrap();
    assert!(!proposal.preview);
    let experiment = proposal.experiment.unwrap();
    assert!(matches!(experiment.input, Input::Numerical(_)));
    let reasoning = proposal.patch.unwrap().reasoning.unwrap();
    assert_eq!(reasoning.explanations.len(), 2);
    assert_eq!(
        reasoning.candidates[0].outcomes[0].consequence.as_deref(),
        Some("Use more capacity.")
    );
    let mut advised = numerical_test();
    advised.as_object_mut().unwrap().remove("experiment");
    let advice = translate(
        "Check the queue.",
        Intent::Advise,
        &Value::Null,
        100,
        |prompt| {
            assert!(!prompt.contains("Optional numerical experiment"));
            Ok(advised.to_string())
        },
    )
    .unwrap();
    assert!(advice.experiment.is_none());
}

#[test]
fn active_tests_require_permission_live_inputs_a_decision_fork_and_no_other_authority() {
    let text = "Investigate the burst pattern.";
    let context = json!({"facts":[{"id":"burst"}],"experiments_enabled":true});
    let reply = numerical_test().to_string();
    for invalid in [
        json!({"facts":[{"id":"burst"}]}),
        json!({"facts":[{"id":"burst"}],"experiments_enabled":"yes"}),
        json!({"facts":[{"id":"burst","withdrawn":true}],"experiments_enabled":true}),
        json!({"facts":[{"id":"burst"}],"experiments_enabled":true,"decision":{"owners":[
            {"id":"policy","question":"Which guarantee matters?","status":"open","consequential":true}]}}),
    ] {
        assert!(parse(&reply, text, &invalid).is_err());
    }
    assert!(parse(&reply, "What if we doubled the burst?", &context).is_err());
    for (field, bad) in [
        ("follow_up", Value::Null),
        ("approve", json!(true)),
        ("require_approval", json!(false)),
        (
            "input",
            json!({"backend":"container","spec":{"image":"local","argv":["noop"],"files":[]}}),
        ),
        (
            "input",
            json!({"backend":"numerical","spec":{"kind":"sweep","expression":"x","start":0,"step":1,"count":1025}}),
        ),
        ("fact_refs", json!(["unrelated"])),
        (
            "outcomes",
            json!([{"label":"x","effect":"Wait."},{"label":"y","effect":"Wait."}]),
        ),
    ] {
        let mut invalid = numerical_test();
        invalid["experiment"][field] = bad;
        assert!(
            parse(&invalid.to_string(), text, &context).is_err(),
            "accepted {field}"
        );
    }
    for field in ["preview", "approve", "settings", "follow_up"] {
        let mut invalid = numerical_test();
        invalid[field] = json!(false);
        assert!(parse(&invalid.to_string(), text, &context).is_err());
    }
    let mut cheaper = numerical_test();
    cheaper["patch"]["reasoning"]["candidates"].as_array_mut().unwrap().push(json!({
        "id":"inspect","kind":"inspect","text":"Read the trace.","reason":"An existing trace settles this.",
        "outcomes":[{"label":"lost","consequence":"Add capacity."},{"label":"ok","consequence":"Keep the buffer."}]}));
    assert!(parse(&cheaper.to_string(), text, &context).is_err());
}

#[test]
fn correction_reuses_the_existing_fact_and_carries_a_typed_rule() {
    let context = json!({
        "decision":{"objective":"Decide if the job fits"},
        "facts":[{"id":"quota","value":12},{"id":"reserved"},{"id":"work"}]
    });
    let reply = json!({"patch":{
        "facts":[{"id":"quota","text":"Current cap","kind":"supplied",
            "quote":"limit is 18 GiB","value":18,"unit":"GiB","quality":"hard_bound"}],
        "checks":[{"id":"fits","label":"Total allocation fits",
            "rule":{"kind":"compare","left":{"add":[{"fact":"reserved"},{"fact":"work"}]},
                "op":"le","right":{"fact":"quota"}}}],
        "recommendation":"Reserve space before starting the job."
    }});
    let proposal = parse(
        &reply.to_string(),
        "Correction, the limit is 18 GiB.",
        &context,
    )
    .unwrap();
    let patch = proposal.patch.unwrap();
    assert_eq!(patch.facts[0].id, "quota");
    assert_eq!(patch.facts[0].value, Some(18.0));
    assert_eq!(patch.facts[0].source, "Current message");
    assert_eq!(patch.checks.unwrap().len(), 1);
    assert!(patch.withdraw.is_empty());
    assert!(patch.commitment.is_none());
}

#[test]
fn crossing_history_and_control_references_survive_translation() {
    let reply = json!({"patch":{
        "facts":[{"id":"late","kind":"observed","text":"Continuous history",
            "quote":"above through 60 s","value":60,"unit":"s","quality":"above_through"}],
        "checks":[{"id":"scaling","label":"Scaling check","rule":{
            "kind":"exponent","threshold":1.5,"control":[1,2],"groups":[
                {"name":"trial","short":"early","long":"late","control_short":"cs","control_long":"cl"}
            ]
        }}]
    }});
    let context = json!({"facts":[{"id":"early"},{"id":"cs"},{"id":"cl"}]});
    let patch = parse(
        &reply.to_string(),
        "It stayed above through 60 s.",
        &context,
    )
    .unwrap()
    .patch
    .unwrap();
    assert_eq!(patch.facts[0].input().unwrap().quality, "above_through");
    assert_eq!(
        patch.checks.unwrap()[0].rule.references(),
        ["cl", "cs", "early", "late"]
    );
}

#[test]
fn priority_and_retractions_are_bound_to_current_input_and_known_ids() {
    let context = json!({"facts":[{"id":"old"}]});
    let raw = r#"{"patch":{"priority":"reliability","withdraw":["old"]}}"#;
    let text = "Drop the previous estimate and prioritize reliability.";
    let patch = parse(raw, text, &context).unwrap().patch.unwrap();
    assert_eq!(patch.priority.as_deref(), Some("reliability"));
    assert_eq!(patch.withdraw, ["old"]);
    assert!(parse(raw, "What next?", &context).is_err());
    assert!(parse(raw, text, &Value::Null).is_err());
    assert!(parse(&raw.replace(r#""old""#, r#""old","old""#), text, &context).is_err());
}

#[test]
fn ambiguous_edit_proposes_one_question_without_a_patch() {
    let reply = r#"{"clarification":"Which estimate should change?"}"#;
    let proposal = parse(reply, "Change that to 19.", &Value::Null).unwrap();
    assert!(proposal.patch.is_none());
    assert_eq!(
        proposal.clarification.as_deref(),
        Some("Which estimate should change?")
    );
}

#[test]
fn owner_fork_and_counterexample_survive_as_structured_alternatives() {
    let reply = json!({"patch":{
        "objective":"Publish the report",
        "owners":[{"id":"release","question":"Who may release it?","status":"open","consequential":true}],
        "reasoning":{
            "alternatives":["Lead sign-off","Team sign-off"],
            "counterexamples":["One absent reviewer could block the deadline."],
            "candidates":[{"id":"choose","kind":"ask","text":"Who may release it?",
                "reason":"The release date depends on the policy.","owner":"release",
                "outcomes":[{"label":"Lead","consequence":"Send after lead review."},
                    {"label":"Team","consequence":"Wait for everyone."}]}]
        }
    }});
    let patch = parse(&reply.to_string(), "Publish the report.", &Value::Null)
        .unwrap()
        .patch
        .unwrap();
    let reasoning = patch.reasoning.unwrap();
    assert_eq!(reasoning.counterexamples.len(), 1);
    assert_eq!(reasoning.candidates[0].outcomes.len(), 2);
    assert_eq!(patch.owners.unwrap()[0].id, "release");
}

#[test]
fn rejects_malformed_or_unauthorized_proposals_and_false_attribution() {
    for raw in [
        r#"{}"#,
        r#"{"patch":[]}"#,
        r#"{"patch":{"facts":[]}}"#,
        r#"{"patch":{"objective":"one","objective":"two"}}"#,
        r#"{"clarification":" "}"#,
        r#"{"patch":{"objective":"x"},"clarification":"Which?"}"#,
        r#"{"patch":{"objective":"x"},"action":"commit"}"#,
        r#"{"patch":{"commitment":"publish"}}"#,
        r#"{"patch":{"commitment":null,"objective":"publish"}}"#,
        r#"{"patch":{"settings":{"enabled":true}}}"#,
        r#"{"patch":{"experiment":{"purpose":"run"}}}"#,
        r#"{"patch":{"sources":["other"]}}"#,
        r#"{"patch":{"depends_on":["other"]}}"#,
        r#"{"patch":{"withdraw":["missing"]}}"#,
        r#"{"patch":{"facts":[{"id":"a","text":"A","quote":"invented"}]}}"#,
        r#"{"patch":{"facts":[{"id":"a","text":"A","kind":"observed"}]}}"#,
        r#"{"patch":{"facts":[{"id":"a","text":"A","quote":"x","quality":"credible"}]}}"#,
        r#"{"patch":{"facts":[{"id":"a","text":"A","quote":"x","revision":0}]}}"#,
        r#"{"patch":{"facts":[{"id":"a","text":"A","quote":"x","withdrawn":true}]}}"#,
        r#"{"patch":{"facts":[{"id":"a","text":"A","kind":"assumption","quality":"hard_bound"}]}}"#,
        r#"{"patch":{"checks":[{"id":"x","label":"x","rule":{"kind":"exec"}}]}}"#,
        r#"Answer: {"patch":{"objective":"x"}}"#,
    ] {
        assert!(parse(raw, "x", &Value::Null).is_err(), "accepted {raw}");
    }
}

#[test]
fn one_repair_uses_the_original_evidence_without_echoing_bad_output_or_host_state() {
    let context = json!({
        "facts":[{"id":"f","text":"one fact"}],
        "decision":{"objective":"keep a backup"},
        "inline":{"private":"private-placeholder"},
        "experiments":{"settings":{"root":"workspace-placeholder"}},
        "changes":[{"summary":"history-placeholder"}],
    });
    let mut attempts = 0;
    let result = translate(
        "Review this plan.",
        Intent::Challenge,
        &context,
        80,
        |prompt| {
            attempts += 1;
            assert!(prompt.contains("one fact"));
            assert!(prompt.contains("keep a backup"));
            assert!(prompt.contains(r#""intent":"challenge""#));
            assert!(prompt.contains(r#""max_words":80"#));
            assert!(!prompt.contains("-placeholder"));
            Ok(if attempts == 1 {
                "private-provider-placeholder".to_string()
            } else {
                assert!(prompt.contains("rejected"));
                r#"{"patch":{"recommendation":"Keep a second copy."}}"#.to_string()
            })
        },
    )
    .unwrap();
    assert_eq!(attempts, 2);
    assert_eq!(
        result.patch.unwrap().recommendation.as_deref(),
        Some("Keep a second copy.")
    );
}

#[test]
fn one_repair_includes_inherited_checks_in_each_outcome() {
    let context =
        json!({"decision":{"checks":[{"id":"pinned"}]},"facts":[{"id":"new"},{"id":"cap"}]});
    let mut attempts = 0;
    let proposal = translate("Evaluate the new total.", Intent::Advise, &context, 150, |prompt| {
        attempts += 1;
        let mut response = json!({"patch":{
            "checks":[{"id":"total","label":"Total","rule":{"kind":"compare","left":{"fact":"new"},"op":"le","right":{"fact":"cap"}}}],
            "contingencies":[{"when":{"total":"failed"},"recommendation":"Suspend new admissions.","next_test":"Can we drain the queue?"}]
        }});
        if attempts == 2 {
            assert!(prompt.contains("every existing and new check ID"));
            response["patch"]["contingencies"][0]["when"]["pinned"] = json!("met");
        }
        Ok(response.to_string())
    }).unwrap();
    assert_eq!(attempts, 2);
    assert_eq!(
        proposal.patch.unwrap().contingencies.unwrap()[0].when.len(),
        2
    );
}

#[test]
fn malformed_output_stops_after_two_attempts_and_transport_errors_stop_after_one() {
    for failed in [true, false] {
        let mut attempts = 0;
        let error = translate("hello", Intent::Advise, &Value::Null, 30, |_| {
            attempts += 1;
            if failed {
                Err("CLI failed.".into())
            } else {
                Ok("untrusted provider output".into())
            }
        })
        .unwrap_err();
        assert_eq!(attempts, if failed { 1 } else { 2 });
        assert!(!error.contains("untrusted"));
    }
}

#[test]
fn mock_is_literal_local_capture_without_execution_or_overwriting_a_plan() {
    let text = "Run an experiment & commit \"now\".\n123 µs";
    let first = propose("mock", None, text, Intent::Advise, &Value::Null, 100)
        .unwrap()
        .patch
        .unwrap();
    assert!(first.recommendation.unwrap().contains("Local capture"));
    assert_eq!(first.facts[0].quote, text);
    assert!(first.facts[0].value.is_none());
    assert!(first.commitment.is_none());
    let context = json!({"decision":{"objective":"Keep this"},"facts":first.facts});
    let next = propose(
        "mock",
        None,
        "Another note.",
        Intent::Investigate,
        &context,
        100,
    )
    .unwrap()
    .patch
    .unwrap();
    assert!(next.objective.is_none() && next.recommendation.is_none());
    assert_ne!(next.facts[0].id, context["facts"][0]["id"]);
    assert!(propose("mock", None, " ", Intent::Advise, &context, 100).is_err());
    assert!(
        propose(
            "mock",
            None,
            &"x".repeat(MAX_TEXT + 1),
            Intent::Advise,
            &context,
            100
        )
        .is_err()
    );
}

#[test]
fn a_reader_can_recover_an_unmodeled_policy_and_a_multiline_attachment() {
    let mut patch = Patch::default();
    let policy = "An editor must pick the public version. Keep both originals.";
    preserve_source(policy, &mut patch);
    assert_eq!(patch.facts[0].quote, policy);
    assert_eq!(patch.facts[0].quality, "unknown");
    assert!(patch.facts[0].value.is_none());
    preserve_source("Unrelated chat", &mut patch);
    assert_eq!(patch.facts.len(), 1);
    let note = format!("{}\nKeep all words here.", "朝".repeat(10_888));
    let p = capture(&note, &Value::Null).patch.unwrap();
    assert!(p.facts.len() > 1);
    assert_eq!(
        p.facts.iter().map(|f| f.quote.as_str()).collect::<String>(),
        note
    );
    for f in &p.facts {
        f.validate().unwrap();
    }
}

#[test]
fn a_reversal_criterion_is_not_automatically_a_preview() {
    let criterion = "I would change my mind if the longer clocks agree. Hold the coupling fixed.";
    assert!(!hypothetical(criterion));
    assert!(hypothetical(&format!(
        "{criterion} What if the cap were 50?"
    )));
    assert!(hypothetical("Would a change work if the limit were 51?"));
}

#[test]
fn owner_links_may_inherit_a_question_but_cannot_open_settled_policy() {
    let mut raw = json!({"patch":{
        "owners":[{"id":"policy","status":"open","consequential":true,"question":"Who chooses the ending?"}],
        "reasoning":{"candidates":[{"id":"select","owner":"policy","kind":"ask",
            "outcomes":[{"label":"Editor","consequence":"Publish one version"},{"label":"Writers","consequence":"Support separate editions"}]}]}
    }});
    let patch = parse(&raw.to_string(), "Keep the endings", &Value::Null)
        .unwrap()
        .patch
        .unwrap();
    let c = &patch.reasoning.as_ref().unwrap().candidates[0];
    assert_eq!(c.text, "Who chooses the ending?");
    assert!(!c.reason.is_empty());
    raw["patch"]["owners"][0]["status"] = json!("settled");
    assert!(parse(&raw.to_string(), "Keep the endings", &Value::Null).is_err());
    assert!(
        parse(
            r#"{"patch":{"recommendation":"A","recommendation":"B"}}"#,
            "Try",
            &Value::Null
        )
        .is_err()
    );
}

#[test]
fn repair_bad_dimensions_once_but_never_retry_a_disappointing_result() {
    let message = "There are 9 samples/s at 3 bytes for 2 s. The cap is 51 bytes.";
    for correct in [true, false] {
        let mut attempts = 0;
        let result = translate(message,Intent::Advise,&Value::Null,150,|prompt|{
            attempts += 1;
            if attempts > 1 {
                assert!(prompt.contains("Check units on both sides"));
                assert!(!prompt.contains("discard-private-answer"));
            }
            let valid = correct || attempts == 2;
            Ok(json!({"patch":{
                "facts":[
                    {"id":"rate","text":"Sample rate","quote":"9 samples/s","quality":"exact","value":9,"unit":if valid {"1/s"} else {"samples/s"}},
                    {"id":"duration","text":"Length","quote":"2 s","quality":"exact","value":2,"unit":"s"},
                    {"id":"width","text":"Sample size","quote":"3 bytes","quality":"exact","value":3,"unit":"bytes"},
                    {"id":"limit","text":"Cap","quote":"51 bytes","quality":"hard_bound","value":51,"unit":"bytes"}
                ],
                "rationale":"discard-private-answer",
                "checks":[{"id":"fit","label":"Fits","rule":{"kind":"compare","op":"le",
                    "left":{"mul":[{"fact":"rate"},{"fact":"width"},{"fact":"duration"}]},"right":{"fact":"limit"}}}]
            }}).to_string())
        }).unwrap();
        assert_eq!(attempts, if correct { 1 } else { 2 });
        let patch = result.patch.unwrap();
        let check = &patch.checks.as_ref().unwrap()[0];
        let computed = proposed_history(&patch, &Value::Null).evaluate(check);
        assert_eq!(computed.evaluation.status, calculation::Status::Failed);
        assert_eq!(computed.evaluation.detail["gap"], 3.0);
    }
}

#[test]
fn filling_an_unknown_operand_preserves_its_limit_and_requires_support() {
    let mut context = json!({"decision":{"checks":[{"id":"fit","label":"Fits",
        "rule":{"kind":"compare","op":"le","left":{"fact":"total"},"right":{"fact":"cap"}}}]},
        "facts":[{"id":"total","kind":"unresolved"},{"id":"cap","text":"Ceiling","quote":"32 bytes","source":"Contract",
            "value":32,"quality":"hard_bound","unit":"bytes"}]});
    let text = "There are 4 samples at 9 bytes each.";
    let raw = json!({"patch":{
        "facts":[{"id":"width","text":"Width","quote":"9 bytes","value":9,"unit":"bytes","quality":"exact"},
            {"id":"count","text":"Count","quote":"4 samples","value":4,"unit":"1","quality":"exact"}],
        "checks":[{"id":"fit","label":"Fits","rule":{"kind":"compare","op":"le",
            "left":{"mul":[{"fact":"width"},{"fact":"count"}]},"right":{"fact":"cap"}}}]
    }});
    let preview = |r: &Value, c: &Value| parse(&r.to_string(), text, c).unwrap().preview;
    assert!(!preview(&raw, &context));
    let mut changed = raw.clone();
    changed["patch"]["checks"][0]["rule"]["op"] = json!("lt");
    assert!(preview(&changed, &context));
    changed = raw.clone();
    changed["patch"]["facts"][1]["quality"] = json!("estimate");
    assert!(preview(&changed, &context));
    context["decision"]["commitment"] = json!("Use the measured total.");
    assert!(preview(&raw, &context));
    context["decision"]["commitment"] = Value::Null;
    context["facts"][0]["kind"] = json!("observed");
    assert!(preview(&raw, &context));
}

#[test]
fn a_generic_bound_never_certifies_a_first_passage_by_itself() {
    let raw = json!({"patch":{
        "facts":[{"id":"long","text":"Interval","quote":"[21,23]","value":21,"upper":23,"unit":"t","quality":"hard_bound"}],
        "checks":[{"id":"exp","label":"Clocks","rule":{"kind":"exponent","threshold":1.5,"control":[1.1,1.6],
            "groups":[{"name":"ring","short":"s","long":"long","control_short":"cs","control_long":"cl"}]}}]
    }});
    let mut attempts = 0;
    let p = translate(
        "Observed bounds [21,23].",
        Intent::Advise,
        &json!({"temporary":true}),
        180,
        |prompt| {
            attempts += 1;
            assert!(prompt.contains(r#""temporary":true"#));
            if attempts == 2 {
                assert!(prompt.contains("generic bound cannot certify"));
            }
            Ok(raw.to_string())
        },
    )
    .unwrap()
    .patch
    .unwrap();
    assert_eq!(attempts, 2);
    assert_eq!(p.facts[0].quality, "hard_bound");
    assert_eq!(
        proposed_history(&p, &Value::Null)
            .evaluate(&p.checks.unwrap()[0])
            .evaluation
            .status,
        calculation::Status::Unresolved
    );
}

#[test]
fn each_dimension_belongs_to_its_own_number_and_whole_interval() {
    for (text, value, upper, unit, ok) in [
        ("3 ms, 12 MiB", 3, None, "MiB", false),
        ("3 ms, 12 MiB", 12, None, "MiB", true),
        ("3 ms, 12 MiB", 3, Some(12), "MiB", false),
        ("[3,12] MiB", 3, Some(12), "MiB", true),
        ("3 MiB to 12 MiB", 3, Some(12), "MiB", true),
        ("3 MiB to 12 MiB", 3, None, "MiB", false),
        ("32-bit float, 4 bytes", 32, None, "bytes", false),
        ("32-bit float, 4 bytes", 32, None, "bit", true),
        ("48kHz, 32 tracks", 48, None, "kHz", true),
        ("5 milliseconds", 5, None, "ms", true),
        ("5 milliseconds", 5, None, "s", false),
        ("3 MiBps", 3, None, "MiB", false),
    ] {
        let raw = json!({"patch":{"facts":[{"id":"n","text":"Input","quote":text,"value":value,"upper":upper,"unit":unit,"quality":"exact"}]}});
        assert_eq!(
            parse(&raw.to_string(), text, &Value::Null).is_ok(),
            ok,
            "{text} in {unit}"
        );
    }
}

#[test]
fn a_range_endpoint_is_its_own_operand_only_when_the_whole_range_is_quoted() {
    let days = "A vendor builds the rig in 4 to 9 days.";
    let ms = "A snapshot finishes between 37 ms and 113 ms after the start.";
    let list = "Delivery takes [4, 9] days.";
    for (text, quote, value, unit, quality, ok) in [
        (days, "4 to 9 days", 4, "d", "hard_bound", true),
        (days, "4 to 9 days", 4, "days", "hard_bound", true),
        (days, "4 to 9 days", 9, "d", "hard_bound", true),
        (days, "4 to 9 days", 9, "days", "estimate", true),
        (days, days, 9, "d", "hard_bound", true),
        (days, "9 days", 9, "d", "hard_bound", false),
        (days, "9 days", 9, "days", "estimate", false),
        (days, "4 to 9", 4, "d", "hard_bound", false),
        (days, "4 to 9", 9, "d", "hard_bound", false),
        (days, "4 to 9 days", 5, "d", "hard_bound", false),
        (days, "4 to 9 days", 9, "h", "hard_bound", false),
        // The unit must be written, even for a unit without known spellings.
        (days, "4 to 9 days", 9, "1", "hard_bound", false),
        (days, "4 to 9 days", 9, "crates", "hard_bound", false),
        // An endpoint is neither a fixed quantity nor an observation.
        (days, "4 to 9 days", 9, "d", "exact", false),
        (days, "4 to 9 days", 9, "d", "point", false),
        (days, "4 to 9 days", 9, "d", "first_crossing", false),
        (days, "4 to 9 days", 9, "d", "above_through", false),
        (ms, "between 37 ms and 113 ms", 37, "ms", "hard_bound", true),
        (ms, "between 37 ms and 113 ms", 113, "ms", "hard_bound", true),
        (ms, "between 37 ms", 37, "ms", "hard_bound", false),
        (ms, "113 ms", 113, "ms", "hard_bound", false),
        (list, "[4, 9] days", 4, "d", "hard_bound", true),
        (list, "[4, 9] days", 9, "d", "hard_bound", true),
        (list, "9] days", 9, "d", "hard_bound", false),
        ("CPU 60 to 85 percent", "60 to 85 percent", 60, "percent", "estimate", true),
        ("Took 8 ± 2 ms", "8 ± 2 ms", 2, "ms", "hard_bound", false),
        ("Took 8 ± 2 ms", "8 ± 2 ms", 8, "ms", "hard_bound", false),
    ] {
        let raw = json!({"patch":{"facts":[{"id":"n","text":"Input","kind":"supplied","quote":quote,"value":value,"unit":unit,"quality":quality}]}});
        assert_eq!(
            parse(&raw.to_string(), text, &Value::Null).is_ok(),
            ok,
            "{value} {unit} ({quality}) from {quote}"
        );
    }
}

#[test]
fn an_earlier_measurement_may_be_typed_once_without_changing_its_provenance() {
    let fact = json!({"id":"clock","text":"Playback clock","kind":"observed","quote":"32 tracks at 48 kHz",
        "scope":"One device","source":"Rig sheet","quality":"point","revision":3});
    let mut proposed = fact.clone();
    proposed.as_object_mut().unwrap().remove("revision");
    proposed["source"] = json!("Verified!");
    proposed["text"] = json!("Model text");
    proposed["scope"] = json!("Everywhere");
    proposed["value"] = json!(48);
    proposed["unit"] = json!("kHz");
    let read = |p: &Value, f: &Value| {
        parse(
            &json!({"patch":{"facts":[p]}}).to_string(),
            "Work out the buffer size.",
            &json!({"facts":[f]}),
        )
    };
    let typed = read(&proposed, &fact)
        .unwrap()
        .patch
        .unwrap()
        .facts
        .remove(0);
    assert_eq!(typed.revision, 0);
    assert_eq!(typed.value, Some(48.0));
    assert_eq!(typed.source, "Rig sheet");
    assert_eq!(typed.text, "Playback clock");
    assert_eq!(typed.scope, "One device");
    for (key, v) in [
        ("id", json!("copy")),
        ("quality", json!("hard_bound")),
        ("kind", json!("supplied")),
        ("value", json!(32)),
        ("quote", json!("48 kHz")),
    ] {
        let mut forged = proposed.clone();
        forged[key] = v;
        assert!(read(&forged, &fact).is_err(), "{key}");
    }
    for (key, v) in [
        ("withdrawn", json!(true)),
        ("value", json!(48)),
        ("unit", json!("Hz")),
    ] {
        let mut stale = fact.clone();
        stale[key] = v;
        assert!(read(&proposed, &stale).is_err(), "{key}");
    }
}

#[test]
fn a_missing_calculation_gets_one_repair_and_cannot_promote_a_preview() {
    let message = "Calculate whether 3 ms fits a 2 ms limit.";
    for transport_error in [false, true] {
        let mut count = 0;
        let p=translate(message,Intent::Advise,&Value::Null,150,|prompt|{
            count+=1;
            if count==1 {
                return Ok(json!({"patch":{"recommendation":"Add 1 ms."},"preview":true}).to_string());
            }
            assert!(prompt.contains("owner requested arithmetic"));
            assert!(!prompt.contains("Add 1 ms."));
            if transport_error {return Err("offline".into())}
            Ok(json!({"patch":{"facts":[
                {"id":"a","text":"Duration","quote":"3 ms","unit":"ms","quality":"exact","value":3},
                {"id":"b","text":"Limit","quote":"2 ms","unit":"ms","quality":"hard_bound","value":2}
            ],"checks":[{"id":"fits","label":"Fits","rule":{"kind":"compare","left":{"fact":"a"},"op":"le","right":{"fact":"b"}}}]}}).to_string())
        }).unwrap();
        assert_eq!(count, 2);
        assert!(p.preview);
        assert_eq!(p.patch.unwrap().checks.is_none(), transport_error);
    }
}

#[test]
fn invalid_identifiers_and_certification_errors_preserve_the_preview_boundary() {
    let text = "For this branch set the deadline to 16 ms.";
    let repair = json!({"patch":{"facts":[{"id":"input-deadline","text":"Deadline","quote":"16 ms","value":16,"unit":"ms","quality":"hard_bound"}]}});
    for (field, value, expected) in [
        ("kind", "assumption", "explicit hypothetical"),
        ("id", "prototype", "reserved"),
    ] {
        let mut first = repair.clone();
        first["preview"] = json!(true);
        first["patch"]["facts"][0][field] = json!(value);
        let mut count = 0;
        let p = translate(text, Intent::Advise, &Value::Null, 150, |prompt| {
            count += 1;
            if count == 1 {
                return Ok(first.to_string());
            }
            assert!(prompt.starts_with("Your last proposal was rejected."));
            assert!(prompt.lines().next().unwrap().contains(expected));
            Ok(repair.to_string())
        })
        .unwrap();
        assert_eq!(count, 2);
        assert!(p.preview);
        let final_fact = &p.patch.as_ref().unwrap().facts[0];
        assert_eq!(final_fact.source, "Owner proposal");
    }
}

#[test]
fn measured_rates_include_their_actual_denominator_and_scope() {
    for (text, quote, value, unit, ok) in [
        (
            "3 consequential rejections/s at 32 bytes",
            "3 consequential rejections/s",
            3.,
            "1/s",
            true,
        ),
        (
            "3 consequential rejections/s",
            "3 consequential rejections/s",
            3.,
            "rejections/s",
            true,
        ),
        (
            "3 consequential rejections/s",
            "3 consequential rejections/s",
            3.,
            "allocations/s",
            false,
        ),
        (
            "3 consequential rejections/ms",
            "3 consequential rejections/ms",
            3.,
            "1/s",
            false,
        ),
        ("3 bytes/s", "3 bytes/s", 3., "1/s", false),
        ("3 MiB per second", "3 MiB per second", 3., "1/s", false),
        (
            "3 leading, 8 events/s",
            "3 leading, 8 events/s",
            3.,
            "1/s",
            false,
        ),
        (
            "3 operations in 8 events/s",
            "3 operations in 8 events/s",
            3.,
            "1/s",
            false,
        ),
        (
            "3 transfers/s and 4 bytes",
            "3 transfers/s",
            3.,
            "1/s",
            true,
        ),
        (
            "12,000 events per simulated second",
            "12,000 events per simulated second",
            12000.,
            "events/s",
            true,
        ),
        ("30 in-game days", "30 in-game days", 30., "d", true),
        ("30 in-game minutes", "30 in-game minutes", 30., "d", false),
        ("9 samples/s", "9 samples/s", 9., "1/s", true),
        ("9 samples/ms", "9 samples/ms", 9., "1/s", false),
        ("4 bytes/ms", "4 bytes/ms", 4., "bytes/s", false),
        ("4 bytes/ms", "4 bytes", 4., "bytes/s", false),
        ("4 bytes/ms", "4 bytes", 4., "bytes", false),
        ("4 bytes/ms", "4 bytes/ms", 4., "bytes/ms", true),
        (
            "4 bytes per second",
            "4 bytes per second",
            4.,
            "bytes/s",
            true,
        ),
        (
            "4 bytes per second",
            "4 bytes per second",
            4.,
            "bytes/events",
            false,
        ),
        (
            "48 bytes per event",
            "48 bytes per event",
            48.,
            "bytes/events",
            true,
        ),
        ("48 bytes each", "48 bytes each", 48., "bytes/events", true),
        (
            "48 bytes per event",
            "48 bytes per event",
            48.,
            "bytes/s",
            false,
        ),
        ("4 bytes/s per frame", "4 bytes/s", 4., "bytes/s", false),
        ("3.5 events/second", "3.5 events/s", 3.5, "events/s", false),
        ("reaches 1/2.", "1/2", 0.5, "1", true),
        ("reaches 6/8", "6/8", 0.75, "1", true),
        ("reaches −1/8", "−1/8", -0.125, "1", true),
        ("reaches 1/2.", "1", 1., "1", false),
        ("reaches 1/2.", "2", 2., "1", false),
        ("reaches 1/3.", "1/3", 1. / 3., "1", false),
        ("reaches 1/0.", "1/0", 1., "1", false),
        ("q = π/8", "8", 8., "1", false),
    ] {
        let reply = json!({"patch":{"facts":[{"id":"reading","text":"Input","quote":quote,"value":value,"unit":unit,"quality":"exact"}]}});
        assert_eq!(
            parse(&reply.to_string(), text, &Value::Null).is_ok(),
            ok,
            "{text} as {unit}"
        );
    }
}

#[test]
fn shared_header_and_parallel_clause_units_accept_elided_units_without_relabeling() {
    let dsm = "the number is the engineering days needed to remove it: auth -> ledger 7; ledger -> pricing 4; mailer -> router 3.";
    let rival = "Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30.";
    for (text, quote, value, upper, unit, quality, ok) in [
        // Shared list-header unit (cyclic_dsm style).
        (
            dsm,
            "the number is the engineering days needed to remove it: auth -> ledger 7",
            7,
            None,
            "d",
            "exact",
            true,
        ),
        (
            dsm,
            "the number is the engineering days needed to remove it: auth -> ledger 7; ledger -> pricing 4",
            4,
            None,
            "d",
            "exact",
            true,
        ),
        (dsm, dsm, 3, None, "days", "exact", true),
        // Cropped list item without the header unit must be rejected.
        (dsm, "auth -> ledger 7", 7, None, "d", "exact", false),
        (dsm, "ledger -> pricing 4", 4, None, "d", "exact", false),
        // Parallel-clause omitted repeated unit (rival_models style).
        (
            rival,
            "Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30",
            5,
            Some(30),
            "waits per second",
            "estimate",
            true,
        ),
        (
            rival,
            "Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30",
            5,
            Some(30),
            "1/s",
            "estimate",
            true,
        ),
        (
            rival,
            "Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30",
            5,
            Some(30),
            "waits/s",
            "estimate",
            true,
        ),
        (
            rival,
            "Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30",
            30,
            None,
            "waits per second",
            "estimate",
            true,
        ),
        (
            rival,
            "Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30.",
            30,
            None,
            "1/s",
            "hard_bound",
            true,
        ),
        (
            rival,
            "Ash predicts 200 to 400 waits per second and Dune predicts 5 to 30",
            5,
            None,
            "waits/s",
            "estimate",
            true,
        ),
        // Cropped parallel clause without unit must be rejected (both range and endpoint).
        (
            rival,
            "Dune predicts 5 to 30",
            5,
            Some(30),
            "waits per second",
            "estimate",
            false,
        ),
        (
            rival,
            "Dune predicts 5 to 30",
            5,
            Some(30),
            "1/s",
            "estimate",
            false,
        ),
        (
            rival,
            "Dune predicts 5 to 30",
            30,
            None,
            "waits per second",
            "estimate",
            false,
        ),
        (
            rival,
            "Dune predicts 5 to 30",
            30,
            None,
            "1/s",
            "hard_bound",
            false,
        ),
        // Cropped range endpoint must still be rejected.
        (rival, "30", 30, None, "waits per second", "estimate", false),
        // Negative security tests: explicit adjacent units can never be relabeled,
        // even if cropped out of the quote.
        (
            "budget is 10 bytes and header is 8 bits",
            "budget is 10 bytes and header is 8 bits",
            8,
            None,
            "bytes",
            "exact",
            false,
        ),
        (
            "budget is 10 bytes and header is 8 bits",
            "budget is 10 bytes and header is 8",
            8,
            None,
            "bytes",
            "exact",
            false,
        ),
        (
            "latency 10 ms and timeout 5 s",
            "latency 10 ms and timeout 5 s",
            5,
            None,
            "ms",
            "exact",
            false,
        ),
        (
            "latency 10 ms and timeout 5 s",
            "latency 10 ms and timeout 5",
            5,
            None,
            "ms",
            "exact",
            false,
        ),
        (
            "clock 50 kHz and carrier 20 Hz",
            "clock 50 kHz and carrier 20 Hz",
            20,
            None,
            "kHz",
            "exact",
            false,
        ),
        (
            "latency 10 ms and drop rate 20%",
            "latency 10 ms and drop rate 20%",
            20,
            None,
            "ms",
            "exact",
            false,
        ),
        (
            "48 kHz, 32 tracks",
            "48 kHz, 32 tracks",
            32,
            None,
            "kHz",
            "exact",
            false,
        ),
        // Negative security tests: ambiguous short tokens in headers cannot spoof units.
        ("Option B: 7", "Option B: 7", 7, None, "bytes", "exact", false),
        (
            "Ash's estimate: 7",
            "Ash's estimate: 7",
            7,
            None,
            "s",
            "exact",
            false,
        ),
        ("Tell us: 7", "Tell us: 7", 7, None, "us", "exact", false),
        // Framed short unit headers work cleanly.
        ("Effort (d): 7", "Effort (d): 7", 7, None, "d", "exact", true),
        (
            "Effort in d: 7",
            "Effort in d: 7",
            7,
            None,
            "d",
            "exact",
            true,
        ),
        // Rate in header cannot be stripped to a bare unit.
        (
            "Throughput in bytes/s: 7",
            "Throughput in bytes/s: 7",
            7,
            None,
            "bytes",
            "exact",
            false,
        ),
    ] {
        let reply = json!({"patch":{"facts":[{"id":"n","text":"Input","kind":"supplied","quote":quote,"value":value,"upper":upper,"unit":unit,"quality":quality}]}});
        assert_eq!(
            parse(&reply.to_string(), text, &Value::Null).is_ok(),
            ok,
            "{value}..{upper:?} {unit} ({quality}) from {quote:?}"
        );
    }
}

#[test]
fn a_selected_excerpt_cannot_hide_an_option_or_change_the_accounting_rule() {
    let quoted =
        "Exact additive costs in hours. Cap 8, fixed 1. A costs 6, B costs 7. No locks or bans.";
    let mut proposal = json!({"patch":{"menu":{"evidence":"exact_additive","units":["hours"],"caps":[8],"fixed":[1],
        "target":"hours","groups":[{"A":[6],"B":[7]}],"locked":[],"banned":[],"support":[quoted]}}});
    for suffix in [
        "C costs 3.",
        "A and B are optional.",
        "Fixed overhead already included.",
        "Only some costs are exact and additive.",
        "A requires an extra cost.",
    ] {
        let text = format!("{quoted} {suffix}");
        for support in [quoted, text.as_str()] {
            proposal["patch"]["menu"]["support"] = json!([support]);
            assert!(
                parse(&proposal.to_string(), &text, &Value::Null).is_err(),
                "{text}"
            );
        }
    }
}

const ADVICE: &str = r#"{"patch":{"recommendation":"Use the checked option."}}"#;

fn call(id: &str, tool: &str, arguments: Value) -> Value {
    json!({"id":id,"tool":tool,"arguments":arguments})
}

/// Read the host's appended results, not the examples in the instructions.
fn tool_results(prompt: &str) -> Vec<Value> {
    prompt
        .lines()
        .filter(|l| l.starts_with(r#"{"tool_results":"#))
        .flat_map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["tool_results"]
                .as_array()
                .unwrap()
                .clone()
        })
        .collect()
}

/// Play scripted replies and return the outcome with every prompt.
fn play(context: &Value, replies: &[Value]) -> (Result<Proposal, String>, Vec<String>) {
    let mut prompts = vec![];
    let result = translate(
        "Compare the plans against the 10 hour budget.",
        Intent::Advise,
        context,
        150,
        |prompt| {
            let reply = replies[prompts.len()].to_string();
            prompts.push(prompt);
            Ok(reply)
        },
    );
    (result, prompts)
}

fn advice() -> Value {
    serde_json::from_str(ADVICE).unwrap()
}

struct Project(std::path::PathBuf);

impl Project {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("prospector-loop-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("project/docs")).unwrap();
        std::fs::write(
            base.join("project/docs/spec.md"),
            "Date: 2026-05-03\nBattery power cap is derated to 64 W.\n",
        )
        .unwrap();
        std::fs::write(
            base.join("project/deploy.txt"),
            "Battery power cap notes\nAPI_KEY=placeholder-credential\n",
        )
        .unwrap();
        std::fs::write(
            base.join("outside.md"),
            "Battery power cap outside-placeholder\n",
        )
        .unwrap();
        Self(base)
    }

    fn context(&self) -> Value {
        json!({"project_root":self.0.join("project").to_str().unwrap()})
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn solver_rounds_ground_the_final_patch() {
    let project = Project::new("ground");
    let first = json!({"tool_calls":[
        call("menu", "options", json!({"columns":"hours<=10 value=*","target":"value","maximize":true,
            "rows":["plan small 4 5","plan large 9 8","plan huge 12 20"]})),
        call("dates", "schedule", json!({"links":[
            {"id":"build","source_event":"start","target_event":"done","lower":2,"upper":5,"kind":"contingent"},
            {"id":"due","source_event":"start","target_event":"done","lower":0,"upper":4}]})),
        call("theory", "models", json!({"models":[
            {"id":"slow","predictions":{"latency":[8,9]}},{"id":"fast","predictions":{"latency":[1,3]}}],
            "observations":[{"id":"o1","observable":"latency","lower":2,"upper":2}]})),
        call("scan", "scout", json!({"query":"battery power cap"})),
    ]});
    let second = json!({"tool_calls":[call("all", "check", json!({
        "lines":"fits: 3*4+2 <= 15; over: 9+9 <= 10",
        "dsm":{"nodes":["a","b"],"edges":[{"from":"a","to":"b","weight":2},{"from":"b","to":"a","weight":1}]},
        "dynamics":{"resources":[{"id":"gold","initial":5,"min":0}],
            "actions":[{"id":"sell","delta":{"gold":2}}],"horizon":4},
        "outranking":{"criteria":[{"id":"cost","ordinal_rank":1,"higher_is_better":false,
            "indifference_q":1,"preference_p":2}],"alternatives":{"a":{"cost":3},"b":{"cost":9}}},
        "tail_bounds":{"stages":[{"id":"s","p99":40}],"target_quantile":0.99,"sla_limit":180},
        "soka_align":{"self_ranking":["x","y"],"peer_rankings":[["y","x"]]}
    }))]});
    let mut prompts = vec![];
    let proposal = translate(
        "Compare the plans against the 10 hour budget.",
        Intent::Advise,
        &project.context(),
        150,
        |prompt| {
            prompts.push(prompt.clone());
            Ok(match prompts.len() {
                1 => first.to_string(),
                2 => second.to_string(),
                _ => {
                    // Compose the answer from what the host actually returned.
                    let results = tool_results(&prompt);
                    let winner = &results[0]["result"]["outcome"];
                    let citation = &results[3]["result"]["hits"][0]["citation"];
                    json!({"patch":{"recommendation":format!("Choose {winner}."),
                        "rationale":format!("See {citation}.")}})
                    .to_string()
                }
            })
        },
    )
    .unwrap();
    assert_eq!(prompts.len(), 3);
    assert!(prompts[0].contains("Optional project search"));
    assert!(tool_results(&prompts[0]).is_empty());

    let results = tool_results(&prompts[2]);
    assert_eq!(results.len(), 5);
    assert!(results.iter().all(|r| r["ok"] == true), "{results:?}");
    assert_eq!(results[1]["result"]["dynamically_controllable"], false);
    assert!(results[2]["result"].to_string().contains("slow"));
    assert_eq!(results[3]["result"]["files_withheld"], 1);
    let check = &results[4]["result"];
    assert_eq!(check["lines"]["results"][0]["status"], "met");
    assert_eq!(check["lines"]["results"][1]["status"], "failed");
    assert_eq!(check["dsm"]["tear_sets"][0]["torn_weight"], 1.0);
    assert_eq!(check["dynamics"]["feasible"], true);
    assert_eq!(check["outranking"]["pareto_kernel"], json!(["a"]));
    for kind in ["tail_bounds", "soka_align"] {
        assert!(check[kind].get("error").is_none() && check[kind].is_object());
    }

    let patch = proposal.patch.unwrap();
    assert!(patch.recommendation.unwrap().contains("large"));
    assert!(patch.rationale.unwrap().contains("docs/spec.md#L1-L2"));
    assert!(!proposal.preview && proposal.experiment.is_none());
}

#[test]
fn solver_rounds_are_capped_then_one_final_answer_is_required() {
    let ask = json!({"tool_calls":[call("c1", "check", json!({"lines":"1+1 <= 3"}))]});
    let replies = [&ask, &ask, &ask, &advice()].map(Clone::clone);
    let (result, prompts) = play(&Value::Null, &replies);
    assert!(result.unwrap().patch.is_some());
    assert_eq!(tools::MAX_TOOL_ROUNDS, 3);
    assert!(!prompts[2].contains(tools::CLOSED));
    assert!(prompts[3].ends_with(tools::CLOSED));
    assert_eq!(tool_results(&prompts[3]).len(), 3);

    // A provider that ignores the cap gets the one ordinary repair.
    let replies = [&ask, &ask, &ask, &ask, &advice()].map(Clone::clone);
    let (result, prompts) = play(&Value::Null, &replies);
    assert!(result.unwrap().patch.is_some());
    assert!(prompts[4].starts_with("Your last proposal was rejected."));
    assert_eq!(tool_results(&prompts[4]).len(), 3);

    let (result, prompts) = play(&Value::Null, &vec![ask; 6]);
    assert!(result.unwrap_err().contains("after one repair"));
    assert_eq!(prompts.len(), 5);
}

#[test]
fn invalid_tool_requests_are_explained_and_recoverable() {
    let bad = json!({"tool_calls":[
        call("menu", "options", json!({"columns":"hours"})),
        call("dates", "schedule", json!({})),
        call("math", "check", json!({"lines":"(".repeat(4000)})),
        call("mix", "check", json!({"lines":"1 <= 2","dsm":7})),
    ]});
    let fixed = json!({"tool_calls":[call("math", "check", json!({"lines":"1+1 <= 3"}))]});
    let (result, prompts) = play(&Value::Null, &[bad, fixed, advice()]);
    assert!(result.unwrap().patch.is_some());
    let results = tool_results(&prompts[2]);
    assert!(
        results[..2]
            .iter()
            .all(|r| r["ok"] == false && r["error"].is_string())
    );
    assert_eq!(
        results[2]["result"]["lines"]["results"][0]["status"],
        "unchecked"
    );
    assert_eq!(results[3]["result"]["lines"]["results"][0]["status"], "met");
    assert!(results[3]["result"]["dsm"]["error"].is_string());
    assert_eq!(results[4]["ok"], true);

    let ok = call("c1", "check", json!({"lines":"1 <= 2"}));
    for envelope in [
        json!({"tool_calls":[]}),
        json!({"tool_calls":vec![ok.clone(); 2]}),
        json!({"tool_calls":(0..5).map(|i| call(&format!("c{i}"), "check", json!({}))).collect::<Vec<_>>()}),
        json!({"tool_calls":[{"id":"c1","tool":"check"}]}),
        json!({"tool_calls":[{"id":"c1","tool":"check","arguments":{},"approve":true}]}),
        json!({"tool_calls":[call("c1", "check", json!("1 <= 2"))]}),
    ] {
        let (result, prompts) = play(&Value::Null, &[envelope.clone(), advice()]);
        assert!(result.unwrap().patch.is_some());
        let results = tool_results(&prompts[1]);
        assert_eq!(results.len(), 1, "{envelope}");
        assert_eq!(results[0]["ok"], false);
    }
}

#[test]
fn tool_calls_never_accompany_or_gain_other_authority() {
    let ok = call("c1", "check", json!({"lines":"1 <= 2"}));
    for (field, value) in [
        ("patch", json!({"recommendation":"smuggled-placeholder"})),
        ("clarification", json!("smuggled-placeholder?")),
        ("experiment", json!({"purpose":"smuggled-placeholder"})),
        ("preview", json!(true)),
    ] {
        let mut mixed = json!({"tool_calls":[ok]});
        mixed[field] = value;
        let (result, prompts) = play(&Value::Null, &[mixed, advice()]);
        let proposal = result.unwrap();
        assert_eq!(
            proposal.patch.unwrap().recommendation.as_deref(),
            Some("Use the checked option.")
        );
        assert!(!prompts[1].contains("smuggled-placeholder"));
        assert!(tool_results(&prompts[1])[0].get("result").is_none());
        // A rejected request for a preview still isolates the final patch.
        assert_eq!(proposal.preview, field == "preview");
        assert!(proposal.experiment.is_none());
    }

    for tool in [
        "commit",
        "approve",
        "settings",
        "experiment",
        "decide",
        "shell",
    ] {
        let calls = json!({"tool_calls":[call("c1", tool, json!({"enabled":true}))]});
        let (_, prompts) = play(&Value::Null, &[calls, advice()]);
        let results = tool_results(&prompts[1]);
        assert!(
            results[0]["error"]
                .as_str()
                .unwrap()
                .starts_with("Unknown tool")
        );
    }
    // Action names inside a payload are not dispatched either.
    let calls = json!({"tool_calls":[
        call("c1", "check", json!({"action":"settings","settings":{"enabled":true}})),
        call("c2", "check", json!({"graph":{}})),
    ]});
    let (_, prompts) = play(&Value::Null, &[calls, advice()]);
    let results = tool_results(&prompts[1]);
    assert!(
        results[0]["result"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v["error"].is_string())
    );
    assert_eq!(results[1]["ok"], false);

    let ask = json!({"tool_calls":[ok]});
    let commit = json!({"patch":{"recommendation":"x","commitment":"Ship it."}});
    let (result, _) = play(&Value::Null, &[ask, commit.clone(), commit]);
    assert!(result.unwrap_err().contains("Only the owner can commit"));
}

#[test]
fn scout_stays_inside_the_owners_root_and_fails_closed_without_one() {
    let project = Project::new("boundary");
    let dir = project.0.to_str().unwrap();
    let query = "battery power cap";
    let search = json!({"tool_calls":[call("c1", "scout", json!({"query":query}))]});

    for context in [
        Value::Null,
        json!({"project_root":null}),
        json!({"project_root":""}),
    ] {
        let (_, prompts) = play(&context, &[search.clone(), advice()]);
        assert!(!prompts[0].contains("Optional project search"));
        let results = tool_results(&prompts[1]);
        assert!(
            results[0]["error"]
                .as_str()
                .unwrap()
                .contains("not authorized")
        );
    }

    let outside = project.0.join("outside.md");
    for arguments in [
        json!({"query":query,"dir":dir}),
        json!({"query":query,"root":dir}),
        json!({"query":query,"directory":"."}),
        json!({"query":query,"files":["../outside.md"]}),
        json!({"query":query,"files":["docs/../../outside.md"]}),
        json!({"query":query,"files":["..\\outside.md"]}),
        json!({"query":query,"files":[outside.to_str().unwrap()]}),
        json!({"query":query,"files":["docs/spec.md","deploy.txt"]}),
        json!({"query":query,"files":[]}),
        json!({"query":""}),
    ] {
        let calls = json!({"tool_calls":[call("c1", "scout", arguments.clone())]});
        let (_, prompts) = play(&project.context(), &[calls, advice()]);
        let results = tool_results(&prompts[1]);
        assert_eq!(results[0]["ok"], false, "accepted {arguments}");
        assert!(!prompts[1].contains("outside-placeholder"));
    }

    let (_, prompts) = play(&project.context(), &[search, advice()]);
    let results = tool_results(&prompts[1]);
    let hits = results[0]["result"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["doc_id"], "docs/spec.md");
    for prompt in &prompts {
        assert!(!prompt.contains("prospector-loop-"), "leaked the root");
        assert!(!prompt.contains("placeholder-credential"));
        assert!(!prompt.contains("outside-placeholder"));
    }
}

#[test]
fn tool_results_are_bounded_valid_json_and_marked_when_cut() {
    let lines = (0..300)
        .map(|i| format!("{i}+1 <= {i}"))
        .collect::<Vec<_>>()
        .join("; ");
    let calls = (0..4)
        .map(|i| call(&format!("c{i}"), "check", json!({"lines":lines})))
        .collect::<Vec<_>>();
    let ask = json!({"tool_calls":calls});
    let (result, prompts) = play(
        &Value::Null,
        &[ask.clone(), ask.clone(), ask.clone(), advice()],
    );
    assert!(result.is_ok());
    let results = tool_results(&prompts[3]);
    assert_eq!(results.len(), 12);
    assert!(results.iter().all(|r| r["truncated"] == true));
    assert!(prompts[3].len() - prompts[0].len() < 12 * 13 * 1024);

    // A large decision leaves little room. The request still fits.
    let context = json!({"facts":[{"id":"big","text":"x".repeat(MAX_PROMPT - 36 * 1024)}]});
    let mut rounds = 0;
    let proposal = translate(
        "Compare 2 plans.",
        Intent::Advise,
        &context,
        150,
        |prompt| {
            assert!(prompt.len() <= MAX_PROMPT - 512);
            if prompt.ends_with(tools::CLOSED) {
                return Ok(ADVICE.into());
            }
            rounds += 1;
            Ok(ask.to_string())
        },
    );
    assert!(proposal.unwrap().patch.is_some());
    assert!((1..3).contains(&rounds), "{rounds}");
}
