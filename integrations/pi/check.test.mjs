import { test } from "node:test";
import assert from "node:assert/strict";
import { autoModel, translate, checkTool, decisionTool, menuInput, modelsTool, optionsTool, scheduleTool } from "./check.mjs";

test("rejects excess data and malformed inputs without executing expressions", () => {
  for (const s of ["2;3", "x + 4 = 5", "1==2==3", "1..1=2", "2e3=4", "3(1)=3",
      "9=5)", "1+2", "1/ = 9", "1234567890123456 = 0"]) {
    assert.throws(() => translate(s), s);
  }
  const x = translate("8/4/2 + 3*2 <= (7-1)");
  assert.equal(x.rule.op, "le");
  assert.equal(x.rule.left.add[0].div[0].div[0].fact, "n0");
  assert.equal(x.rule.left.add[1].mul[1].fact, "n4");
  assert.equal(x.rule.right.sub[1].fact, "n6");
  assert.deepEqual(x.facts.map(f => f.value), [8,4,2,3,2,7,1]);
});

test("automatic modeling runs only on a potential limit and does not write", async () => {
  const seen = [];
  const run = async (action, data) => {
    seen.push([action, data]);
    return {matched:true, checks:[{summary:"Over capacity"}]};
  };
  assert.equal(await autoModel("one or two?", run), "");
  const text = "Will 10 hours fit within 9 hours?";
  assert.match(await autoModel(text, run), /Over capacity/);
  assert.deepEqual(seen, [["model", {text}]]);
  assert.equal(await autoModel(text, async () => { throw Error("offline"); }), "");
});

const grid = { columns:"cost=* time=9",target:"cost",
  rows:["chip A 4 6","chip B 7 3","bus X 2 4","bus Y 3 2"], banned:["B X"] };

test("option translation preserves grouping and rejects invalid input", () => {
  assert.deepEqual(menuInput(grid).groups, [{ A:[4,6], B:[7,3] }, { X:[2,4], Y:[3,2] }]);
  for (const row of ["chip A 9 2","chip Z 2","chip Z -1 3","chip Z 1.9 4"]) {
    assert.throws(() => menuInput({...grid, rows:[...grid.rows,row]}));
  }
  assert.equal(translate(".5 + .5 = 1").facts[0].value, 0.5);
});

test("verified exclusions retain locks, bans and fixed costs", { skip: !process.env.PROSPECTOR_BIN }, async () => {
  const {details} = await optionsTool.execute("grid", grid);
  assert.equal(details.verification.examined, 4);
  assert.deepEqual(details.objectiveBound, {base:0, independent:[4,2], direction:"lower"});
  assert.deepEqual(details.outcome.best.options, ["A","Y"]);
  assert.deepEqual(details.rivals[0].outcome.best.options, ["B","Y"]);
  assert.equal(details.rivals[1].outcome.best, null);
  const flip = details.sensitivity.flips[0].firstBetter;
  assert.equal(flip.increase, 1);
  assert.deepEqual(flip.options, ["A","X"]);
  assert.deepEqual(flip.totals, [6,10]);
  const revised = await optionsTool.execute("grid", {...grid, fixed:"0 2", locked:["Y"]});
  assert.deepEqual(revised.details.outcome.best.totals, [10,7]);
  assert.equal(revised.details.rivals.length, 1);
  assert.equal(revised.details.rivals[0].outcome.best, null);
});

test("reward sensitivity respects fixed costs, forbidden pairs and the original reward cap",
  { skip: !process.env.PROSPECTOR_BIN }, async () => {
    const plan = {columns:"reward=19 cost=8 mass=10", target:"reward", maximize:true,
      fixed:"2 1 1", rows:["chip A 5 4 3","chip B 10 7 5","chip C 17 7 4",
        "bus X 4 2 1","bus Y 7 2 6"], banned:["B X"]};
    const {details} = await optionsTool.execute("test", plan);
    assert.deepEqual(details.outcome.best.options, ["A","Y"]);
    // B+Y breaches both resource caps, B+X is forbidden, C exceeds the reward cap.
    assert.deepEqual(details.sensitivity.flips.map(f => f.firstBetter), [null, null]);
    const relaxed = await optionsTool.execute("test", {...plan, columns:"reward=19 cost=8 mass=12"});
    const better = relaxed.details.sensitivity.flips[0].firstBetter;
    assert.deepEqual(better.totals, [19,10,12]);
    assert.deepEqual(better.options, ["B","Y"]);
    assert.equal(better.increase, 2);
  });

test("a tied threshold selects the strongest newly feasible plan",
  { skip: !process.env.PROSPECTOR_BIN }, async () => {
    for (const maximize of [false, true]) {
      const plan = {columns:"value=* cost=5", target:"value", maximize,
        rows:["group A 5 5","group B 4 6","group C 1 6","group D 6 6","group E 9 6"]};
      const {details} = await optionsTool.execute("test", plan);
      const flip = details.sensitivity.flips[0];
      assert.equal(flip.firstBetter.increase, 1);
      assert.deepEqual(flip.firstBetter.options, [maximize ? "E" : "C"]);
      assert.equal(flip.objectiveAtThreshold, maximize ? 9 : 1);
    }
  });

test("partial mistakes never erase successful comparisons", { skip: !process.env.PROSPECTOR_BIN }, async () => {
  const reply = await checkTool.execute("check", {
    lines: "budget: (90-4)*220 >= 9600+78*120; x; 1/0=5; neg: -5 + 8 = 3; 3<3; 3<=3"
  });
  const { results } = reply.details;
  assert.deepEqual(results.map(r => r.status), ["failed","unchecked","unsupported","met","failed","met"]);
  assert.equal(results[0].label, "budget");
  assert.equal(results[0].gap, 40);
  assert.equal(results[3].label, "neg");
  assert.match(results[1].repair, /numeric comparison/);
  const many = await checkTool.execute("check", { lines: "3=3;".repeat(15) });
  assert.equal(many.details.results.length, 15);
  assert.equal(many.details.results.every(r => r.status === "met"), true);
  assert.match(await autoModel("Can 3 files at 8 MiB each plus a 2 MiB reserve fit in a 24 MiB budget?"), /shortfall/);
});

test("lower-bound coverage constraints (>=) solve 9-column depot set-cover in one call",
  { skip: !process.env.PROSPECTOR_BIN }, async () => {
    const sites = { A:"1235", B:"2467", C:"1378", D:"458", E:"1268", F:"3456", G:"2578", H:"1467", I:"2356", J:"3478" };
    const costs = { A:9, B:6, C:7, D:4, E:8, F:6, G:7, H:9, I:5, J:8 };
    const rows = [];
    for (const [id, districts] of Object.entries(sites)) {
      const cov = [1,2,3,4,5,6,7,8].map(d => districts.includes(String(d)) ? 1 : 0);
      rows.push(`${id} take_${id} ${costs[id]} ${cov.join(" ")}`);
      rows.push(`${id} skip_${id} 0 0 0 0 0 0 0 0 0`);
    }
    const { details } = await optionsTool.execute("depots", {
      columns: "cost=* d1>=2 d2>=2 d3>=2 d4>=2 d5>=2 d6>=2 d7>=2 d8>=2",
      target: "cost",
      rows,
    });
    assert.equal(details.verification.examined, 1024);
    assert.equal(details.outcome.best.at, 30);
    assert.deepEqual(
      details.outcome.best.options.filter(o => o.startsWith("take_")).map(o => o.slice(5)),
      ["B","C","D","E","I"],
    );
    assert.deepEqual(details.translationAudit.lowerBoundedColumns, ["d1","d2","d3","d4","d5","d6","d7","d8"]);
    assert.equal(details.translationAudit.winnerHeadroom.d1.kind, "min");
    assert.equal(details.translationAudit.winnerHeadroom.d1.actual >= 2, true);
    assert.equal(details.translationAudit.enteredBounds.d1, ">= 2");
    assert.equal(details.funnel.examined, 1024);
    assert.equal(details.funnel.pairValid, 1024);
    assert.equal(details.funnel.feasible > 0, true);
    assert.equal(details.optimalTies.count >= 1, true);
    assert.equal(details.runnerUp.objective > 30, true);
  });

test("prospect_decision manages linked workspaces, dated conflicts, impact and audit offline",
  { skip: !process.env.PROSPECTOR_BIN }, async () => {
    const { mkdtempSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const { join } = await import("node:path");
    const prev = process.env.PROSPECTOR_WORKSPACES;
    process.env.PROSPECTOR_WORKSPACES = mkdtempSync(join(tmpdir(), "pi-decision-"));
    try {
      const created = await decisionTool.execute("d1", {
        action: "decide",
        response_format: "turn",
        patch: {
          objective: "Verify radiator margin",
          recommendation: "Use baseline radiator",
          facts: [
            { id: "rad_spec", text: "Vendor spec", value: 180, unit: "W", quality: "exact", source: "Datasheet", quote: "180 W", as_of: "2026-01-15", conflicts_with: ["rad_bench"] },
            { id: "rad_bench", text: "Bench test", value: 145, unit: "W", quality: "exact", source: "Bench 44", quote: "145 W", as_of: "2026-06-03", conflicts_with: ["rad_spec"] },
            { id: "load", text: "Heat load", value: 160, unit: "W", quality: "hard_bound", source: "Thermal", quote: "160 W" },
          ],
          checks: [{ id: "rad_ok", label: "Radiator fits", rule: { kind: "compare", left: { fact: "load" }, op: "le", right: { fact: "rad_spec" } } }],
          claims: [{ id: "margin", text: "Radiator covers load", facts: ["rad_spec"], checks: ["rad_ok"] }],
        },
      });
      const ws = created.details.workspace_id;
      assert.match(ws, /^[0-9a-f]{32}$/);
      const audited = await decisionTool.execute("d2", { action: "audit", workspace_id: ws });
      assert.equal(audited.details.counts.active_contradictions, 1);
      const listed = await decisionTool.execute("d3", { action: "list" });
      assert.equal(listed.details.workspaces.some(w => w.id === ws), true);
      // Batch multi-decision creation + commitment + preview + auxiliary fact in one call.
      const batched = await decisionTool.execute("d4", {
        action: "batch",
        operations: [
          { action: "decide", decision_id: "power", patch: { objective: "Power bus", recommendation: "620 W bus", facts: [{ id: "sup", text: "Supply", value: 620, unit: "W", quality: "exact", source: "Spec", quote: "620 W" }, { id: "load", text: "Load", value: 600, unit: "W", quality: "exact", source: "Spec", quote: "600 W" }], checks: [{ id: "p_ok", label: "Power fits", rule: { kind: "compare", left: { fact: "load" }, op: "le", right: { fact: "sup" } } }] } },
          { action: "decide", decision_id: "rf", patch: { objective: "RF link", recommendation: "Ka-band", depends_on: ["power"] } },
          { action: "commit", decision_id: "power", patch: { commitment: { value: "620 W bus" } } },
          { action: "preview", decision_id: "power", patch: { facts: [{ id: "sup", text: "Hypothetical 558 W", value: 558, unit: "W", kind: "supplied", quality: "exact", source: "Owner proposal", quote: "558 W" }] } },
          { action: "correct", decision_id: "power", patch: { facts: [{ id: "hdr", text: "Telemetry header 16 B", value: 16, unit: "B", kind: "observed", quality: "exact", source: "Log", quote: "16 B", auxiliary: true }] } },
          { action: "correct", decision_id: "power", patch: { facts: [{ id: "sup", text: "Derated 585 W", value: 585, unit: "W", kind: "observed", quality: "exact", source: "Fault", quote: "585 W" }] } },
          { action: "undo", decision_id: "power", reason: "Retracted test-rig fault", text: "ignored" },
        ],
      });
      assert.equal(batched.details.steps.length, 7);
      assert.equal(batched.details.steps[3].results[0].status, "failed");
      assert.deepEqual(batched.details.steps[4].impact.reopened, []);
      assert.deepEqual(batched.details.steps[4].impact.survived_commitments, ["power"]);
      assert.deepEqual(batched.details.steps[4].impact.unaffected_decisions, ["rf"]);
      assert.deepEqual(batched.details.steps[5].impact.needs_review, ["power"]);
      assert.deepEqual(batched.details.steps[5].impact.affected_decisions, ["power", "rf"]);
      assert.equal(batched.details.audit.counts.committed, 1);
      assert.equal(batched.details.audit.counts.stale, 0);
      assert.deepEqual(batched.details.audit.decisions.find(d => d.id === "power").dependents, ["rf"]);
      assert.equal(batched.details.audit.facts.find(f => f.id === "sup").value, 620);
      assert.equal(batched.details.audit.facts.find(f => f.id === "hdr").auxiliary, true);
      // Native batch rolls back atomically on failure without advancing revision.
      await assert.rejects(
        () => decisionTool.execute("d5", {
          action: "batch",
          workspace_id: batched.details.workspace_id,
          revision: batched.details.revision,
          operations: [
            { action: "correct", decision_id: "power", patch: { facts: [{ id: "never_saved", text: "Tmp", kind: "observed", quality: "exact", source: "Ops", quote: "tmp", auxiliary: true }] } },
            { action: "commit", decision_id: "missing_id", patch: { commitment: "Fail" } },
          ],
        }),
        /Zero changes were persisted/,
      );
      const afterFail = await decisionTool.execute("d6", { action: "audit", workspace_id: batched.details.workspace_id });
      assert.equal(afterFail.details.revision, batched.details.revision);
      assert.equal(afterFail.details.facts.some(f => f.id === "never_saved"), false);
      // Forward-referenced facts, out-of-order depends_on, and supplied owner updates resolve in one batch call.
      const reordered = await decisionTool.execute("d7", {
        action: "batch",
        operations: [
          { action: "decide", decision_id: "child_first", patch: { objective: "Child listed before parent", recommendation: "Use child.", depends_on: ["parent_second"], checks: [{ id: "ok", label: "Fits", rule: { kind: "compare", left: { fact: "later_need" }, op: "le", right: { fact: "later_cap" } } }] } },
          { action: "decide", decision_id: "parent_second", patch: { objective: "Parent listed second", recommendation: "Use parent.", facts: [{ id: "later_need", text: "Need 10 W", value: 10, unit: "W", kind: "supplied", quality: "exact" }, { id: "later_cap", text: "Cap 20 W", value: 20, unit: "W", kind: "supplied", quality: "hard_bound" }] } },
          { action: "correct", decision_id: "parent_second", patch: { facts: [{ id: "later_need", text: "Owner raised need to 25 W", value: 25, unit: "W", kind: "supplied", quality: "exact" }] } },
        ],
      });
      assert.equal(reordered.details.audit.counts.decisions, 2);
      assert.equal(reordered.details.steps[2].impact.reopened.includes("child_first"), true);
      // Missing workspace_id on preview/correct/undo + missing fact text + missing check label + missing objective on new batch all auto-resolve cleanly.
      const diamond = await decisionTool.execute("d8", {
        action: "batch",
        operations: [
          { action: "decide", decision_id: "leaf_c", patch: { recommendation: "C", depends_on: ["mid_b"] } },
          { action: "decide", decision_id: "root_a", commitment: "Lock A", patch: { objective: "Root A", recommendation: "A", facts: [{ id: "cap_a", kind: "observed", quality: "hard_bound", value: 20, unit: "ms", source: "dag.md#L1" }, { id: "use_a", text: "Use 16 ms", kind: "observed", quality: "exact", value: 16, unit: "ms", source: "dag.md#L2" }], checks: [{ id: "loop_ok", rule: { kind: "compare", left: { fact: "use_a" }, op: "le", right: { fact: "cap_a" } } }] } },
          { action: "decide", decision_id: "mid_b", patch: { objective: "Mid B", recommendation: "B", depends_on: ["root_a"] } },
        ],
      });
      const autoAudit = await decisionTool.execute("d9", { action: "audit" });
      assert.equal(autoAudit.details.workspace_id, diamond.details.workspace_id);
      assert.deepEqual(autoAudit.details.buckets.committed, ["root_a"]);
      assert.deepEqual(
        autoAudit.details.decisions.find(d => d.id === "root_a").transitive_dependents,
        ["leaf_c", "mid_b"],
      );
      // Preview + auxiliary batch without workspace_id auto-resolves latest workspace.
      const prevBatch = await decisionTool.execute("d9b", {
        action: "batch",
        operations: [
          { action: "preview", decision_id: "root_a", patch: { facts: [{ id: "use_a", text: "Hyp 22 ms", kind: "supplied", quality: "exact", value: 22, unit: "ms" }] } },
          { action: "correct", decision_id: "root_a", patch: { facts: [{ id: "decal", text: "Decal blue", kind: "supplied", quality: "exact", auxiliary: true }] } },
        ],
      });
      assert.equal(prevBatch.details.steps[0].results[0].status, "failed");
      assert.deepEqual(prevBatch.details.steps[1].impact.reopened, []);
      // Correct with facts + recommendation without workspace_id/revision auto-upgrades to 1 atomic revision so 1 undo restores cleanly.
      const inc = await decisionTool.execute("d10", {
        action: "correct",
        decision_id: "root_a",
        patch: {
          recommendation: "Re-evaluate after spike",
          facts: [{ id: "use_a", text: "Spike 23 ms", kind: "supplied", quality: "exact", value: 23, unit: "ms" }],
        },
      });
      assert.deepEqual(inc.details.impact.needs_review, ["root_a"]);
      const undone = await decisionTool.execute("d11", {
        action: "undo",
        decision_id: "root_a",
      });
      assert.equal(undone.details.audit ? undone.details.audit.counts.committed : undone.details.decision.status, "committed");
      // Shorthand algebraic check string + cross-domain diagnose action + modelsTool + scheduleTool + inspectSets.
      const shortRes = await decisionTool.execute("d12", {
        action: "decide",
        decision_id: "bus_alg",
        patch: {
          objective: "Algebraic check test",
          recommendation: "Use 16 ms",
          facts: [
            { id: "a_ms", value: 6, unit: "ms", kind: "supplied", quality: "exact" },
            { id: "b_ms", value: 10, unit: "ms", kind: "supplied", quality: "exact" },
            { id: "cap_ms", value: 20, unit: "ms", kind: "supplied", quality: "hard_bound" },
          ],
          checks: ["alg_ok: a_ms + b_ms <= cap_ms"],
        },
      });
      assert.equal(shortRes.details.decision.results[0].status, "met");
      const diagRes = await decisionTool.execute("d13", { action: "diagnose" });
      assert.equal(diagRes.details.feasible, true);

      const mDisc = await modelsTool.execute("m1", {
        observations: [{ id: "o1", observable: "cal", lower: -4.5, upper: -3.9, as_of: "2026-05-11" }],
        models: [
          { id: "M1", predictions: { cal: [-2.5, -2.1], T1: [5, 7] } },
          { id: "M2", predictions: { cal: [-4.4, -4.0], T1: [10, 12] } },
          { id: "M3", predictions: { cal: [-4.3, -3.9], T1: [20, 22] } },
        ],
        experiments: [{ id: "T1", observable: "T1", cost: 100 }],
        budget: 150,
      });
      assert.deepEqual(mDisc.details.falsified_models, ["M1"]);
      assert.equal(mDisc.details.recommended_experiment, "T1");

      const sched = await scheduleTool.execute("s1", {
        links: [
          { id: "fab", source_event: "start", target_event: "pcb", lower: 10, upper: 24, kind: "contingent" },
          { id: "deadline", source_event: "start", target_event: "pcb", lower: 0, upper: 30, kind: "requirement" },
        ],
      });
      assert.equal(sched.details.dynamically_controllable, true);

      const tbOut = await checkTool.execute("tb1", {
        tail_bounds: {
          stages: [
            { id: "s1", min: 10, p99: 85 },
            { id: "s2", min: 5, p99: 45 },
            { id: "s3", min: 10, p99: 60 },
          ],
          target_quantile: 0.99,
          sla_limit: 180,
          events: [{ id: "e1", prob: 0.99 }, { id: "e2", prob: 0.985 }],
        },
      });
      assert.equal(tbOut.details.verdict, "unverified_requires_joint_trace");
      assert.equal(tbOut.details.event_bounds.intersection_bounds[0], 0.975);

      const dsmOut = await checkTool.execute("dsm1", {
        dsm: {
          nodes: ["a", "b", "c"],
          edges: [
            { from: "a", to: "b", weight: 4, label: "ab" },
            { from: "b", to: "c", weight: 3, label: "bc" },
            { from: "c", to: "a", weight: 1.5, label: "ca" },
          ],
        },
      });
      assert.equal(dsmOut.details.tear_sets[0].dual_certificate.tight, true);

      const dynOut = await checkTool.execute("dyn1", {
        dynamics: {
          resources: [
            { id: "vp", initial: 0, min: 0 },
            { id: "ore", initial: 4, min: 0 },
            { id: "ingot", initial: 0, min: 0 },
          ],
          actions: [
            { id: "smelt", requires_min: { ore: 2 }, delta: { ore: -2, ingot: 3 } },
            { id: "salvage", requires_min: { ingot: 2 }, delta: { ingot: -2, ore: 3, vp: 4 } },
          ],
          objective_resource: "vp",
          horizon: 6,
        },
      });
      assert.equal(dynOut.details.feasible, true);
      assert.ok(dynOut.details.exploit_loop_certificate.objective_gain_per_step > 1.5);

      const outrankRes = await checkTool.execute("out1", {
        outranking: {
          criteria: [
            { id: "food", ordinal_rank: 1, higher_is_better: true, indifference_q: 0.5, preference_p: 1.5, veto_v: 4.0 },
            { id: "switches", ordinal_rank: 2, higher_is_better: false, indifference_q: 0.0, preference_p: 1.0, veto_v: 3.0 },
          ],
          alternatives: {
            kyoto_base: { food: 9.0, switches: 1.0 },
            bus_tour: { food: 6.5, switches: 5.0 },
          },
        },
      });
      assert.deepEqual(outrankRes.details.pareto_kernel, ["kyoto_base"]);
    } finally {
      if (prev === undefined) delete process.env.PROSPECTOR_WORKSPACES;
      else process.env.PROSPECTOR_WORKSPACES = prev;
    }
  });
