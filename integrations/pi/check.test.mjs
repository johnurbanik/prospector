import { test } from "node:test";
import assert from "node:assert/strict";
import { autoModel, translate, checkTool } from "./check.mjs";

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
