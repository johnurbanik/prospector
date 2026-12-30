"""Temporary rehearsal data checks the evaluation path, never a product score."""

import json
import tempfile
import unittest
from pathlib import Path

import trial as t


class TrialTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "pilot"
        self.opts = dict(cases=["city", "fleet"], repeats=1, seed=12, budget=90,
                         model="offline-test", effort="fixed")
        self.schedule = t.plan(self.path, **self.opts)
        self.runs = self.schedule["runs"]
        self.city = next(k for k, s in self.runs.items() if s["case"] == "city")
        self.fleet = next(k for k, s in self.runs.items() if s["case"] == "fleet")
        self.response = dict(wall_s=10, model_s=4, read_s=2, reply_s=1, text="test")

    def summary(self, run):
        arm = self.runs[run]["arm"]
        group = "interviews" if self.runs[run]["case"] in t.OWNER else "openings"
        return t.report(self.path, self.schedule)["arms"][f"{arm}/{group}"]

    def test_every_opening_has_separate_checks(self):
        self.assertEqual(t.OPENINGS.keys(), t.RUBRICS.keys())
        for case in t.OPENINGS:
            self.assertTrue(t.RUBRICS[case]["critical"])
            self.assertTrue(t.RUBRICS[case]["checks"])
            self.assertIn(t.OPENINGS[case], t.stages(case)[0]["message"])
            if case in t.OWNER:
                self.assertNotIn(t.OWNER[case]["correction"], t.OPENINGS[case])
                self.assertEqual([p["limit"] for p in t.stages(case)], [160]*4 + [550, 220, 100])
        for name in ("merge", "clock", "festival"):
            self.assertTrue(t.OPENINGS[f"{name}-settled"].startswith(t.OPENINGS[f"{name}-open"]))

    def test_balanced_schedule_and_different_blind_labels(self):
        another = t.plan(self.path.parent / "another", **self.opts)["runs"]
        self.assertEqual(self.schedule["mode"], "rehearsal")
        self.assertEqual(len(self.runs), 10)
        for case in self.opts["cases"]:
            ids = [k for k, r in self.runs.items() if r["case"] == case]
            self.assertCountEqual([self.runs[k]["arm"] for k in ids], t.ARMS)
            self.assertEqual([self.runs[k]["arm"] for k in ids], [another[k]["arm"] for k in ids])
            self.assertEqual(len({json.dumps(t.current(self.path, self.schedule, k)) for k in ids}), 1)
            for k in ids:
                self.assertNotEqual(self.runs[k]["reader"], self.runs[k]["review"])
                self.assertNotEqual(self.runs[k]["review"], another[k]["review"])
        with self.assertRaises(FileExistsError):
            t.plan(self.path, **self.opts)
        wrong = self.path / "schedule.json"
        with self.assertRaises(ValueError):
            t.plan(self.path / "bad", grilling=wrong, baseline=wrong, v3=wrong, **self.opts)

    def test_capture_validates_durations_and_excludes_session_metadata(self):
        for bad in ({"model_s": -1}, {"read_s": float("nan")}, {"model_s": 11},
                    {"read_s": True}, {"text": " "}, {"session": "private"}):
            with self.assertRaises(ValueError):
                t.record(self.path, self.schedule, self.city, {**self.response, **bad})
        self.assertEqual(t.history(self.path, self.city), [])
        t.record(self.path, self.schedule, self.city, self.response)
        self.assertEqual(self.summary(self.city)["outcomes"]["incomplete"], 1)
        self.assertEqual(t.packets(self.path, self.schedule, readers=True), 0)
        t.record(self.path, self.schedule, self.city, {"status": "declined"})
        self.assertEqual(self.summary(self.city)["outcomes"]["declined"], 1)
        self.assertEqual(self.summary(self.fleet)["outcomes"]["missing"], 1)
        with self.assertRaises(ValueError):
            t.record(self.path, self.schedule, self.city, self.response)
        t.record(self.path, self.schedule, self.fleet, dict(self.response, wall_s=91))
        self.assertEqual(self.summary(self.fleet)["outcomes"]["timeout"], 1)

    def test_blind_reader_gets_only_original_memo_and_correction(self):
        spec = self.runs[self.city]
        for step in t.stages("city"):
            self.assertEqual(t.current(self.path, self.schedule, self.city), step)
            t.record(self.path, self.schedule, self.city, dict(self.response, text="Prospector " + step["stage"]))
        with self.assertRaises(ValueError):
            t.packets(self.path, self.schedule, readers=False)
        self.assertEqual(t.packets(self.path, self.schedule, readers=True), 1)
        reader = self.path / "reader" / (spec["reader"] + ".json")
        data = t.read(reader)
        self.assertEqual(set(data), {"memo", "change", "task", "continuation"})
        self.assertEqual(data["memo"], "[system] memo")
        self.assertEqual(data["change"], t.OWNER["city"]["correction"])
        data["continuation"] = "fresh reader attempt"
        reader.write_text(json.dumps(data), encoding="utf8")
        self.assertEqual(t.packets(self.path, self.schedule, readers=False), 1)
        self.assertEqual(t.packets(self.path, self.schedule, readers=False), 0)
        review = self.path / "review" / (spec["review"] + ".json")
        packet = t.read(review)
        self.assertNotIn("arm", packet)
        self.assertNotIn("Prospector", json.dumps(packet))
        self.assertEqual(packet["continuation"], data["continuation"])
        self.assertEqual(self.summary(self.city)["graded"], 0)
        marks = packet["grade"]
        marks.update(dict.fromkeys(marks, False))
        marks.update(checks=[True]*6, critical=True, recovery=True, first_useful_turn=2,
                     unresolved_count=1, preview_preserved=True, handoff_success=True)
        review.write_text(json.dumps(packet), encoding="utf8")
        stats = self.summary(self.city)
        self.assertEqual(stats["graded"], 1)
        self.assertEqual(stats["graded_handoff"], 1)
        self.assertEqual(stats["marks"]["complete_rubric"], 0)
        self.assertEqual(stats["marks"]["critical"], 1)
        self.assertTrue(all(type(value) is int for value in stats["marks"].values()))
        self.assertEqual(stats["median"], dict(wall_s=70, model_s=28, read_s=14, reply_s=7,
                                               owner_s=21, first_useful_s=20))
        del marks["critical"]
        review.write_text(json.dumps(packet), encoding="utf8")
        with self.assertRaises(ValueError):
            self.summary(self.city)

    def test_over_budget_text_retained_and_flagged(self):
        t.record(self.path, self.schedule, self.fleet, dict(self.response, text="word " * 161))
        self.assertEqual(self.summary(self.fleet)["over_limit"], 1)
        self.assertEqual(t.packets(self.path, self.schedule, readers=False), 1)
        review = t.read(next((self.path / "review").glob("*.json")))
        self.assertEqual(len(review["messages"][0]["answer"].split()), 161)
        self.assertNotIn("recovery", review["grade"])
