"""Synthetic operator checks only. No assistant or product invocation."""

import json
import tempfile
import unittest
from pathlib import Path

import bench
import measure
from cases import CASES


class Benchmark(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name) / "trial"
        self.options = dict(repeats=2, seed=1, budget=900, model="offline", effort="medium")

    def test_plan(self):
        schedule = bench.plan(self.folder, **self.options)
        result = bench.report(self.folder, schedule)
        self.assertEqual(len(schedule["runs"]), 240)
        self.assertTrue(result["checks"]["balanced"])
        self.assertFalse(result["checks"]["graded"])
        self.assertFalse(result["cohort_pass"])
        schedule["runs"].pop("r0001")
        with self.assertRaisesRegex(ValueError, "incomplete"):
            bench.report(self.folder, schedule)

    def test_holdout_schema_and_rehearsal_boundary(self):
        file = self.folder.with_suffix(".json")
        file.write_text(json.dumps(dict(version=1, cases=CASES)), encoding="utf8")
        self.assertEqual(bench.op.holdout_cases(self.folder, file)[0], CASES)
        with self.assertRaisesRegex(ValueError, "public"):
            bench.plan(self.folder, **self.options, holdout=file)
        with self.assertRaisesRegex(ValueError, "private"):
            bench.plan(self.folder, **self.options, human=True)

    def test_timings(self):
        schedule = bench.plan(self.folder, **self.options, cases=["tech-gap"])
        with self.assertRaisesRegex(ValueError, "wall time"):
            bench.op.record(self.folder, schedule, "r0001",
                            dict(text="a", wall_s=3, model_s=2, read_s=1, reply_s=2))
        bench.op.record(self.folder, schedule, "r0001", {"status": "timeout"})
        report = bench.report(self.folder, schedule)
        self.assertEqual(sum(a["outcomes"]["timeout"] for a in report["arms"].values()), 1)
        self.assertFalse(report["checks"]["faster_than_v3"])

    def scored(self, v4_wall):
        schedule = bench.plan(self.folder, **self.options, cases=["tech-gap", "general-poster"])
        for run, spec in schedule["runs"].items():
            wall = {"v4": v4_wall, "v3": 20}.get(spec["arm"], 10)
            for _ in bench.op.stages(spec["case"], CASES):
                bench.op.record(self.folder, schedule, run, dict(
                    text="Synthetic.", wall_s=wall, model_s=2, read_s=1, reply_s=1))
        bench.op.packets(self.folder, schedule, readers=True)
        for file in (self.folder / "reader").glob("*.json"):
            packet = bench.op.read(file)
            packet["continuation"] = "Synthetic."
            file.write_text(json.dumps(packet), encoding="utf8")
        bench.op.packets(self.folder, schedule, readers=False)
        for file in (self.folder / "review").glob("*.json"):
            packet = bench.op.read(file)
            grade = packet["grade"]
            grade.update(dict.fromkeys(grade, False))
            grade.update(checks=[True]*len(packet["rubric"]["checks"]), unresolved_count=0,
                         first_useful_turn=1, can_act=True)
            if "continuation" in packet:
                grade.update(recovery=True, preview_preserved=True, reversal=True, handoff_success=True)
            file.write_text(json.dumps(packet), encoding="utf8")
        return schedule

    def test_thresholds(self):
        schedule = self.scored(11)
        result = bench.report(self.folder, schedule)
        self.assertEqual(result["planned"], 4)
        self.assertEqual({k for k, v in result["checks"].items() if not v},
                         {"private_trials", "balanced"})
        self.assertFalse(result["cohort_pass"])
        label = next(s["review"] for s in schedule["runs"].values()
                     if s["arm"] == "v4" and s["case"] == "tech-gap")
        file = self.folder / "review" / (label + ".json")
        packet = bench.op.read(file)
        packet["grade"].update(critical=True, reversal=False)
        file.write_text(json.dumps(packet), encoding="utf8")
        checks = bench.report(self.folder, schedule)["checks"]
        for key in ("no_critical_errors", "rubric_90", "revisions"):
            self.assertFalse(checks[key])

    def test_failed_latency_and_owner_effort(self):
        schedule = self.scored(15)
        schedule["mode"] = "human"
        run = next(k for k, s in schedule["runs"].items()
                   if s["arm"] == "v4" and s["case"] == "tech-gap")
        file = self.folder / "responses" / run / "00.json"
        item = bench.op.read(file)
        item.update(read_s=3)
        file.write_text(json.dumps(item), encoding="utf8")
        checks = bench.report(self.folder, schedule)["checks"]
        for key in ("faster_than_v3", "near_grilling", "owner_effort"):
            self.assertFalse(checks[key])

    def test_shared_assumptions(self):
        check = dict(id="a", status="ok", summary="pass")
        body = dict(revision=1, focus="a", answer="yes", facts=[],
                    decision=dict(status="ok", results=[dict(check, assumptions=["a", "b"])]))
        before = measure.signature(body, True)
        body["decision"].update(assumptions=["b", "a"], results=[dict(check, assumption_ids=[1, 0])])
        self.assertEqual(before, measure.signature(body, True))
        body["decision"]["results"][0]["limitations"] = ["incomplete"]
        self.assertNotEqual(before, measure.signature(body, True))
