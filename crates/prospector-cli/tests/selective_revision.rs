//! Black-box decision lifecycle. Each call reopens from a new process.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Local {
    root: PathBuf,
}
impl Drop for Local {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Local {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "prospector-decision-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self { root }
    }
    fn run(&self, action: &str, input: Value, ok: bool) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_prospector"))
            .args(["decision", action, "--json", "-"])
            .env("PROSPECTOR_WORKSPACES", self.root.join("workspaces"))
            .current_dir(&self.root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let response = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            output.status.success(),
            ok,
            "{action} -> {response}, {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_str(&response).unwrap_or_else(|_| panic!("bad JSON {response}"))
    }
    fn call(&self, action: &str, body: Value) -> Value {
        self.run(action, body, true)
    }
    fn edit(&self, view: &Value, action: &str, mut fields: Value) -> Value {
        fields["workspace_id"] = view["workspace_id"].clone();
        fields["revision"] = view["revision"].clone();
        fields["operation_id"] = json!(format!("{}-{action}", view["revision"]));
        self.call(action, fields)
    }
}

fn amount(id: &str, n: u64) -> Value {
    json!({"id":id,"text":id,"value":n,"unit":"MiB","quality":"exact","source":"Design","quote":format!("{n} MiB")})
}

fn request() -> Value {
    json!({"operation_id":"start","patch":{
        "objective":"Choose the small deployment.",
        "recommendation":"Use the small deployment.",
        "advice_claims":["launch"],
        "facts":[amount("small",32),amount("large",48),amount("limit",64),amount("extra",1)],
        "checks":[
            {"id":"small-fit","label":"Small fits","rule":{"kind":"compare","left":{"fact":"small"},"op":"le","right":{"fact":"limit"}}},
            {"id":"large-fit","label":"Large fits","rule":{"kind":"compare","left":{"fact":"large"},"op":"le","right":{"fact":"limit"}}}
        ],
        "claims":[
            {"id":"launch","text":"We can launch small.","depends_on":["capacity"]},
            {"id":"capacity","text":"Small fits.","checks":["small-fit"]},
            {"id":"upgrade","text":"Large fits.","checks":["large-fit"]},
            {"id":"order","text":"We can order large.","depends_on":["upgrade"]}
        ]
    }})
}

fn lock(ws: &Local, body: Value) -> Value {
    let first = ws.call("decide", body);
    ws.edit(
        &first,
        "commit",
        json!({"patch":{"commitment":"Launch small."}}),
    )
}

fn result<'a>(d: &'a Value, id: &str) -> &'a Value {
    d["claim_results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap()
}

#[test]
fn independent_failure_retains_advice_and_commitment_through_replay() {
    let ws = Local::new();
    let locked = lock(&ws, request());
    let edited = ws.edit(
        &locked,
        "correct",
        json!({"patch":{"facts":[amount("large",80)]}}),
    );
    let d = &edited["decision"];
    assert_eq!(d["status"], "committed");
    assert_eq!(d["stale"], false);
    assert_eq!(d["recommendation"], locked["decision"]["recommendation"]);
    assert_eq!(result(d, "launch"), result(&locked["decision"], "launch"));
    assert_eq!(result(d, "upgrade")["status"], "contradicted");
    assert_eq!(result(d, "order")["status"], "unresolved");
    let answer = edited["answer"].as_str().unwrap();
    assert!(
        answer.contains("Use the small deployment.") && answer.contains("upgrade"),
        "{answer}"
    );

    let doc = ws.call(
        "compile",
        json!({"workspace_id":edited["workspace_id"],"target":"portable"}),
    );
    let copy = Local::new();
    let loaded = copy.call(
        "import",
        json!({"operation_id":"copy","legacy":doc["document"]}),
    );
    assert_eq!(loaded["decision"], *d);
    let restored = copy.edit(&loaded, "undo", json!({}));
    assert_eq!(
        restored["decision"]["claim_results"],
        locked["decision"]["claim_results"]
    );
    assert_eq!(restored["decision"]["status"], "committed");
}

#[test]
fn shared_and_unknown_sources_require_review_and_empty_scope_is_conservative() {
    for (key, scope) in [
        ("extra", json!(["launch"])),
        ("limit", json!(["launch"])),
        ("large", json!([])),
    ] {
        let ws = Local::new();
        let mut body = request();
        body["patch"]["advice_claims"] = scope;
        let locked = lock(&ws, body);
        let edited = ws.edit(&locked, "withdraw", json!({"patch":{"withdraw":[key]}}));
        assert_eq!(edited["decision"]["status"], "needs_review", "{key}");
        assert_eq!(edited["decision"]["recommendation"], "");
    }
}

#[test]
fn outcomes_follow_prerequisites_and_reject_dangling_or_duplicate_roots() {
    let ws = Local::new();
    for roots in [json!(["missing"]), json!(["launch", "launch"])] {
        let mut body = request();
        body["patch"]["advice_claims"] = roots;
        ws.run("decide", body, false);
    }
    let mut view = lock(&ws, request());
    for (id, status) in [("upgrade", "committed"), ("capacity", "needs_review")] {
        view=ws.edit(&view,"decide",json!({"patch":{"outcome":{"claim_id":id,"verdict":"contradicted","text":"Allocation failed."}}}));
        assert_eq!(view["decision"]["status"], status);
    }
    assert_eq!(result(&view["decision"], "launch")["status"], "unresolved");
    assert_eq!(view["decision"]["recommendation"], "");
}

#[test]
fn shared_evidence_refreshes_sibling_predictions_without_invalidating_independent_advice() {
    let ws = Local::new();
    let locked = lock(&ws, request());
    let edited=ws.edit(&locked,"decide",json!({"decision_id":"sizing","patch":{"objective":"Size large","facts":[amount("large",80)]}}));
    let main = edited["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "main")
        .unwrap();
    assert_eq!(result(main, "upgrade")["status"], "contradicted");
    assert_eq!(main["status"], "committed");
    assert_eq!(main["recommendation"], locked["decision"]["recommendation"]);
}

#[test]
fn a_local_auxiliary_fact_can_still_change_a_parent_decision() {
    let ws = Local::new();
    let parent = ws.call(
        "decide",
        json!({
            "operation_id":"start",
            "patch":{"objective":"Set size.","facts":[amount("large",48)]}
        }),
    );
    let mut body = request();
    body["decision_id"] = json!("child");
    body["patch"]["depends_on"] = json!(["main"]);
    let child = ws.edit(&parent, "decide", body);
    let locked = ws.edit(
        &child,
        "commit",
        json!({
            "decision_id":"child","patch":{"commitment":"Launch small."}
        }),
    );
    let edited = ws.edit(
        &locked,
        "correct",
        json!({
            "decision_id":"child","patch":{"facts":[amount("large",80)]}
        }),
    );
    assert_eq!(result(&edited["decision"], "launch")["status"], "supported");
    assert_eq!(edited["decision"]["status"], "needs_review");
    assert_eq!(edited["decision"]["recommendation"], "");
}

#[test]
fn auxiliary_scoped_edit_does_not_falsely_reopen_committed_children() {
    let ws = Local::new();
    let parent = lock(&ws, request());
    let child = ws.edit(
        &parent,
        "decide",
        json!({
            "decision_id": "child",
            "patch": {
                "objective": "Deploy downstream service.",
                "recommendation": "Use standard ingress.",
                "depends_on": ["main"],
                "facts": [amount("child_need", 10), amount("child_cap", 20)],
                "checks": [{
                    "id": "child-fit",
                    "label": "Child fits",
                    "rule": {"kind": "compare", "left": {"fact": "child_need"}, "op": "le", "right": {"fact": "child_cap"}}
                }]
            }
        }),
    );
    let child_locked = ws.edit(
        &child,
        "commit",
        json!({"decision_id": "child", "patch": {"commitment": "Use standard ingress."}}),
    );
    // Correcting `large` only affects `main`'s auxiliary claim `upgrade`, NOT `launch`.
    let edited = ws.edit(
        &child_locked,
        "correct",
        json!({"decision_id": "main", "patch": {"facts": [amount("large", 80)]}}),
    );
    let child_after = edited["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "child")
        .unwrap();
    assert_eq!(child_after["status"], "committed");
    assert_eq!(child_after["stale"], false);
    assert_eq!(child_after["recommendation"], "Use standard ingress.");
    assert_eq!(edited["impact"]["reopened"], json!([]));
    assert_eq!(edited["impact"]["needs_review"], json!([]));
    assert_eq!(edited["impact"]["survived_commitments_count"], 2);

    // Portable round-trip must replay identically without false reopenings.
    let doc = ws.call(
        "compile",
        json!({"workspace_id": edited["workspace_id"], "target": "portable"}),
    );
    let copy = Local::new();
    let loaded = copy.call(
        "import",
        json!({"operation_id": "copy-scoped", "legacy": doc["document"]}),
    );
    let child_replayed = loaded["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "child")
        .unwrap();
    assert_eq!(child_replayed["status"], "committed");
    assert_eq!(child_replayed["stale"], false);
}

#[test]
fn conflicting_dated_sources_block_reliance_guard_stale_overwrites_and_stop_once_settled() {
    let ws = Local::new();
    let first = ws.call(
        "decide",
        json!({
            "operation_id": "conflict-start",
            "patch": {
                "objective": "Verify radiator capacity.",
                "recommendation": "Use baseline radiator.",
                "facts": [
                    {
                        "id": "rad_spec",
                        "text": "Vendor radiator spec",
                        "value": 180,
                        "unit": "W",
                        "quality": "exact",
                        "source": "Vendor Datasheet",
                        "quote": "180 W",
                        "as_of": "2026-01-15",
                        "conflicts_with": ["rad_test"]
                    },
                    {
                        "id": "rad_test",
                        "text": "Cryo bench measurement",
                        "value": 145,
                        "unit": "W",
                        "quality": "exact",
                        "source": "Cryo Run 44",
                        "quote": "145 W",
                        "as_of": "2026-06-03",
                        "conflicts_with": ["rad_spec"]
                    },
                    {"id": "load", "text": "Heat load", "value": 160, "unit": "W", "quality": "hard_bound", "source": "Thermal Model", "quote": "160 W"}
                ],
                "checks": [{
                    "id": "rad_ok",
                    "label": "Radiator margin",
                    "rule": {"kind": "compare", "left": {"fact": "load"}, "op": "le", "right": {"fact": "rad_spec"}}
                }],
                "claims": [{
                    "id": "margin",
                    "text": "Radiator covers full load.",
                    "facts": ["rad_spec"],
                    "checks": ["rad_ok"]
                }]
            }
        }),
    );
    assert_eq!(result(&first["decision"], "margin")["status"], "unresolved");
    assert!(first["answer"].as_str().unwrap().contains("conflict"));

    // Investigate must prioritize reconciling the active contradiction.
    let inv = ws.call("investigate", json!({"workspace_id": first["workspace_id"]}));
    assert_eq!(inv["stop"], false);
    assert_eq!(inv["investigation"]["kind"], "reconcile_conflict");

    // Audit exposes the active contradiction concisely.
    let aud = ws.call("audit", json!({"workspace_id": first["workspace_id"]}));
    assert_eq!(aud["counts"]["active_contradictions"], 1);

    // Stale date overwrite (2025-11-01 overwriting 2026-06-03 without supersedes) must fail.
    ws.run(
        "correct",
        json!({
            "workspace_id": first["workspace_id"],
            "revision": first["revision"],
            "operation_id": "stale-overwrite",
            "patch": {
                "facts": [{
                    "id": "rad_test",
                    "text": "Old draft",
                    "value": 210,
                    "unit": "W",
                    "quality": "exact",
                    "source": "Old Memo",
                    "quote": "210 W",
                    "as_of": "2025-11-01"
                }]
            }
        }),
        false,
    );

    // Withdrawing the outdated conflicting source reconciles the conflict and settles advice.
    let reconciled = ws.edit(
        &first,
        "decide",
        json!({
            "patch": {
                "withdraw": ["rad_test"],
                "recommendation": "Proceed with verified 180 W radiator."
            }
        }),
    );
    assert_eq!(result(&reconciled["decision"], "margin")["status"], "supported");
    let inv_after = ws.call(
        "investigate",
        json!({"workspace_id": reconciled["workspace_id"]}),
    );
    assert_eq!(inv_after["stop"], true);
    assert!(inv_after["stop_reason"].as_str().unwrap().contains("settled"));
}

#[test]
fn initial_commit_and_auxiliary_metadata_facts_never_falsely_reopen_or_dirty_children() {
    let ws = Local::new();
    let parent = ws.call(
        "decide",
        json!({
            "operation_id": "aux-p1",
            "decision_id": "power_bus",
            "patch": {
                "objective": "Primary solar power bus",
                "recommendation": "Use 620 W bus.",
                "facts": [amount("supply", 620), amount("draw", 600)],
                "checks": [{
                    "id": "power_ok",
                    "label": "Power fits",
                    "rule": {"kind": "compare", "left": {"fact": "draw"}, "op": "le", "right": {"fact": "supply"}}
                }]
            }
        }),
    );
    let child = ws.edit(
        &parent,
        "decide",
        json!({
            "decision_id": "rf_link",
            "patch": {
                "objective": "Ka-band transceiver",
                "recommendation": "Use Ka-band.",
                "depends_on": ["power_bus"]
            }
        }),
    );
    // Initial owner commitment on parent must NOT mark dependent child stale.
    let committed = ws.edit(
        &child,
        "commit",
        json!({"decision_id": "power_bus", "patch": {"commitment": "Use 620 W bus."}}),
    );
    let child_after_commit = committed["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "rf_link")
        .unwrap();
    assert_eq!(child_after_commit["stale"], false);
    assert_eq!(committed["impact"]["reopened"], json!([]));

    // Adding a brand-new verified auxiliary metadata fact on committed parent must NOT reopen it or child.
    let aux_added = ws.edit(
        &committed,
        "correct",
        json!({
            "decision_id": "power_bus",
            "patch": {
                "facts": [{
                    "id": "telemetry_hdr",
                    "text": "Telemetry header grows from 12 B to 16 B (logging only)",
                    "kind": "observed",
                    "quality": "exact",
                    "value": 16,
                    "unit": "B",
                    "source": "Logging note",
                    "quote": "16 B header",
                    "auxiliary": true
                }]
            }
        }),
    );
    assert_eq!(aux_added["decision"]["status"], "committed");
    assert_eq!(aux_added["decision"]["stale"], false);
    assert_eq!(aux_added["impact"]["reopened"], json!([]));
    assert_eq!(aux_added["impact"]["needs_review"], json!([]));
    assert_eq!(aux_added["impact"]["survived_commitments_count"], 1);
    assert_eq!(aux_added["impact"]["survived_commitments"], json!(["power_bus"]));
    assert_eq!(aux_added["impact"]["unaffected_decisions"], json!(["rf_link"]));

    // Auxiliary facts cannot be used inside a check.
    ws.run(
        "decide",
        json!({
            "workspace_id": aux_added["workspace_id"],
            "revision": aux_added["revision"],
            "operation_id": "aux-in-check",
            "decision_id": "power_bus",
            "patch": {
                "checks": [{
                    "id": "bad_check",
                    "label": "Bad aux check",
                    "rule": {"kind": "compare", "left": {"fact": "telemetry_hdr"}, "op": "le", "right": {"fact": "supply"}}
                }]
            }
        }),
        false,
    );

    // Flipping a load-bearing fact to auxiliary=true must NOT dodge invalidation (still rejected because check uses it).
    ws.run(
        "correct",
        json!({
            "workspace_id": aux_added["workspace_id"],
            "revision": aux_added["revision"],
            "operation_id": "flip-supply-aux",
            "decision_id": "power_bus",
            "patch": {
                "facts": [{
                    "id": "supply",
                    "text": "supply",
                    "value": 500,
                    "unit": "MiB",
                    "quality": "exact",
                    "source": "Design",
                    "quote": "500 MiB",
                    "auxiliary": true
                }]
            }
        }),
        false,
    );

    // Rich audit recovers full decision & fact digest in one call, and portable replay matches cleanly.
    let aud = ws.call("audit", json!({"workspace_id": aux_added["workspace_id"]}));
    assert_eq!(aud["counts"]["decisions"], 2);
    assert_eq!(aud["counts"]["committed"], 1);
    assert_eq!(aud["counts"]["stale"], 0);
    assert_eq!(aud["decisions"].as_array().unwrap().len(), 2);
    assert!(aud["facts"].as_array().unwrap().iter().any(|f| f["id"] == "telemetry_hdr" && f["auxiliary"] == true));
    let doc = ws.call(
        "compile",
        json!({"workspace_id": aux_added["workspace_id"], "target": "portable"}),
    );
    let copy = Local::new();
    let loaded = copy.call(
        "import",
        json!({"operation_id": "aux-copy", "legacy": doc["document"]}),
    );
    assert_eq!(loaded["decision"]["status"], "committed");
    assert_eq!(loaded["decision"]["stale"], false);
}

#[test]
fn native_batch_is_atomic_rolls_back_on_error_and_marks_reinvalidated_open_nodes_reopened() {
    let ws = Local::new();
    // 1. Atomic fresh batch creates 3 linked decisions, commits 1, previews hypothetical, adds auxiliary fact.
    let created = ws.call(
        "batch",
        json!({
            "operation_id": "batch-init-1",
            "operations": [
                {
                    "action": "decide",
                    "decision_id": "consensus",
                    "patch": {
                        "objective": "Multi-region consensus SLA",
                        "recommendation": "Hold pending joint p99 trace.",
                        "facts": [
                            {"id": "p99_est", "text": "Unverified p99", "kind": "assumption", "quality": "unknown", "unit": "ms", "source": "Design", "quote": "unproven"},
                            {"id": "sla_cap", "text": "SLA cap", "kind": "supplied", "quality": "hard_bound", "value": 180, "unit": "ms", "source": "SLA", "quote": "180 ms"}
                        ],
                        "checks": [{
                            "id": "sla_ok",
                            "label": "Joint p99 SLA",
                            "rule": {"kind": "compare", "left": {"fact": "p99_est"}, "op": "le", "right": {"fact": "sla_cap"}}
                        }]
                    }
                },
                {
                    "action": "decide",
                    "decision_id": "fx_oracle",
                    "patch": {"objective": "FX oracle lookup", "recommendation": "Use local cache.", "depends_on": ["consensus"]}
                },
                {
                    "action": "decide",
                    "decision_id": "hsm",
                    "patch": {"objective": "HSM signing", "recommendation": "Use FIPS HSM."}
                },
                {
                    "action": "commit",
                    "decision_id": "hsm",
                    "patch": {"commitment": "Use FIPS HSM."}
                },
                {
                    "action": "preview",
                    "decision_id": "consensus",
                    "patch": {"facts": [{"id": "p99_est", "text": "Hypothetical 195 ms", "kind": "supplied", "quality": "exact", "value": 195, "unit": "ms", "source": "Owner proposal", "quote": "195 ms"}]}
                },
                {
                    "action": "correct",
                    "decision_id": "hsm",
                    "patch": {"facts": [{"id": "csv_fmt", "text": "CSV column order", "kind": "observed", "quality": "exact", "source": "Ops", "quote": "reordered", "auxiliary": true}]}
                }
            ]
        }),
    );
    let ws_id = created["workspace_id"].as_str().unwrap().to_owned();
    assert_eq!(created["revision"], 5); // 5 mutating ops (preview does not advance revision)
    assert_eq!(created["steps"].as_array().unwrap().len(), 6);
    assert_eq!(created["audit"]["counts"]["decisions"], 3);
    assert_eq!(created["audit"]["counts"]["committed"], 1);
    assert_eq!(created["steps"][5]["impact"]["reopened"], json!([]));
    assert_eq!(created["steps"][5]["impact"]["survived_commitments"], json!(["hsm"]));

    // 2. Atomic rollback: a failing step 1 must NOT persist step 0!
    ws.run(
        "batch",
        json!({
            "workspace_id": ws_id,
            "revision": 5,
            "operation_id": "batch-fail-atomic",
            "operations": [
                {"action": "correct", "decision_id": "hsm", "patch": {"facts": [{"id": "tmp_aux", "text": "Temp", "kind": "observed", "quality": "exact", "source": "Ops", "quote": "tmp", "auxiliary": true}]}},
                {"action": "commit", "decision_id": "nonexistent_node", "patch": {"commitment": "Boom"}}
            ]
        }),
        false,
    );
    let after_fail = ws.call("audit", json!({"workspace_id": ws_id}));
    assert_eq!(after_fail["revision"], 5);
    assert!(!after_fail["facts"].as_array().unwrap().iter().any(|f| f["id"] == "tmp_aux"));

    // 3. Re-invalidating an already-open/unresolved decision MUST report it in `reopened` (never `refreshed_only`).
    let broken = ws.call(
        "batch",
        json!({
            "workspace_id": ws_id,
            "revision": 5,
            "operation_id": "batch-break-consensus",
            "operations": [
                {
                    "action": "correct",
                    "decision_id": "consensus",
                    "patch": {"facts": [{"id": "p99_est", "text": "WAN hop 197 ms", "kind": "observed", "quality": "exact", "value": 197, "unit": "ms", "source": "Trace", "quote": "197 ms"}]}
                }
            ]
        }),
    );
    let imp = &broken["steps"][0]["impact"];
    assert_eq!(imp["reopened"], json!(["consensus", "fx_oracle"]));
    assert_eq!(imp["refreshed_only"], json!([]));
    assert_eq!(imp["survived_commitments"], json!(["hsm"]));
    assert_eq!(imp["unaffected_decisions"], json!(["hsm"]));

    // 4. Portable round-trip replays the batched multi-revision history bit-for-bit.
    let doc = ws.call("compile", json!({"workspace_id": ws_id, "target": "portable"}));
    let copy = Local::new();
    let loaded = copy.call("import", json!({"operation_id": "batch-portable", "legacy": doc["document"]}));
    assert_eq!(loaded["revision"], 6);
}
