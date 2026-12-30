import { test } from "node:test";
import assert from "node:assert/strict";
import { autoModel, translate, checkTool, menuInput, optionsTool } from "./check.mjs";

test("rejects excess data and malformed inputs without executing expressions", () => {
  for (const s of ["2;3", "x + 4 = 5", "1==2==3", "1..1=2", "2e3=4", "3(1)=3",
      "9=5)", "1+2", "1/ = 9", "1234567890123456 = 0", "9+".repeat(35) + "9=0"]) {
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
    lines: "(90-4)*220 >= 9600+78*120; x; 1/0=5; 0.5*2=1; 3<3; 3<=3"
  });
  const { results } = reply.details;
  assert.deepEqual(results.map(r => r.status), ["failed","unchecked","unsupported","met","failed","met"]);
  assert.equal(results[0].gap, 40);
  assert.match(results[1].repair, /numeric comparison/);
  await assert.rejects(checkTool.execute("check", { lines: "3=3;".repeat(7) }));
  assert.match(await autoModel("Can 3 files at 8 MiB each plus a 2 MiB reserve fit in a 24 MiB budget?"), /shortfall/);
});
