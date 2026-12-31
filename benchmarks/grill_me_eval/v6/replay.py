"""Compare the actual Pi tool against Python enumeration, without a model."""
import json
import os
from pathlib import Path
import subprocess
import sys

import stress
import negotiation

NODE = """
import { optionsTool } from "./integrations/pi/check.mjs";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
const tuple = p => [p.totals, p.options.join("-")];
for (const test of JSON.parse(readFileSync(0, "utf8"))) {
  const { details: d } = await optionsTool.execute("stress", test.request);
  assert.equal(d.omittedExclusions, 0);
  assert.deepEqual(tuple(d.outcome.best), test.best);
  const sign = test.request.maximize ? -1 : 1;
  const rivals = d.rivals.map(r => r.outcome.best).filter(v => v && !v.increase);
  rivals.sort((a, b) => sign * (a.totals[0] - b.totals[0]));
  assert.deepEqual(tuple(rivals[0]), test.fallback);
  assert.equal(d.sensitivity.omitted, 0);
  assert.equal(d.sensitivity.flips.length, 3);
  for (const [index, f] of d.sensitivity.flips.entries()) {
    assert.ok(!f.unchecked);
    const flip = f.firstBetter;
    if (Array.isArray(test.flips)) {
      if (index === 0) assert.ok(test.flips.some(v => JSON.stringify(v) === JSON.stringify(tuple(flip))));
    } else {
      const expected = test.flips[f.target];
      if (expected === null) assert.equal(flip, null);
      else {
        const [increase, value, winners] = expected;
        assert.equal(flip.increase, increase);
        assert.equal(f.objectiveAtThreshold, value);
        assert.ok(winners.includes(flip.options.join("-")));
      }
    }
    if (flip) assert.equal(flip.increase, flip.totals[index + 1] - d.caps[index + 1]);
  }
  console.log(test.best[1], d.verification.examined);
}
"""


if __name__ == "__main__":
    tests = [t for gen in (stress, negotiation) for i, item in enumerate(gen.topics)
             for t in gen.case(i, item, replay=True)]
    subprocess.run(["node", "--input-type=module", "-e", NODE],
                   input=json.dumps(tests), encoding="utf8", check=True, timeout=240,
                   cwd=Path(__file__).resolve().parents[3],
                   env=dict(os.environ, PROSPECTOR_BIN=str(Path(sys.argv[1]).resolve())))
