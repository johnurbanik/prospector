"""Operator-only holdout data in temporary files. No provider calls."""

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import trial as t


class HoldoutTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name) / "trial"
        self.source = Path(tmp.name) / "hidden.json"
        self.opts = dict(repeats=1, seed=42, budget=90, model="offline", effort="fixed")
        self.opening = dict(opening="Opening only", rubric=dict(checks=["Private check"], critical="Private error"))
        self.cards = dict(replies=["Card 1", "Card 2", "Card 3", "Card 4"], correction="Live change",
                          preview="What if?", reversal="Withdraw the live change")
        self.interview = dict(opening="Interview only", owner=self.cards,
                              rubric=dict(checks=["Private rule"], critical="Private error",
                                          recovery="Private recovery", preview="Private preview",
                                          continuation="Private transfer", reversal="Private undo"))
        t.save(self.source, dict(version=1, cases={"fresh-a": self.opening, "fresh-b": self.interview}))
        self.answer = dict(wall_s=5, model_s=2, read_s=1, reply_s=1, text="Answer")

    def cli(self, *args):
        with patch.object(sys, "argv", ["trial.py", *map(str, args)]):
            return t.main()

    def test_register_and_select_from_private_cases_only(self):
        info = self.cli("plan", self.folder, "--holdout", self.source, "--repeats", 1)
        self.assertEqual(info, {"mode": "rehearsal", "runs": 10})
        schedule = t.read(self.folder / "schedule.json")
        self.assertNotIn("Private", json.dumps(schedule))
        self.assertEqual(schedule["holdout"]["sha256"], t.digest(self.source))
        for case in ("fresh-a", "fresh-b"):
            runs = [r for r in schedule["runs"].values() if r["case"] == case]
            self.assertCountEqual([r["arm"] for r in runs], t.ARMS)
        self.assertNotIn("fresh-a", t.OPENINGS)
        subset = self.folder.parent / "subset"
        with self.assertRaisesRegex(ValueError, "unknown case"):
            self.cli("plan", subset, "--holdout", self.source, "--case", "city")
        self.cli("plan", subset, "--holdout", self.source, "--case", "fresh-a")
        self.assertEqual(self.cli("next", subset, "r0001")["message"], "Opening only\n\nUse at most 160 words.")

    def test_disclosure_boundaries_and_anonymous_grades(self):
        schedule = t.plan(self.folder, holdout=self.source, **self.opts)
        ids = {spec["case"]: run for run, spec in schedule["runs"].items()}
        opening, run = ids["fresh-a"], ids["fresh-b"]
        t.record(self.folder, schedule, opening, self.answer)
        with self.assertRaisesRegex(ValueError, "closed"):
            t.current(self.folder, schedule, opening)
        texts = ["Interview only", *self.cards["replies"], self.cards["correction"],
                 self.cards["preview"], self.cards["reversal"]]
        for index, text in enumerate(texts):
            turn = t.current(self.folder, schedule, run)
            self.assertEqual(turn["message"], f"{text}\n\nUse at most {turn['limit']} words.")
            if index == 7:
                self.assertEqual(turn["stage"], "reversal")
                self.assertEqual(t.packets(self.folder, schedule, readers=True), 0)
            t.record(self.folder, schedule, run, dict(self.answer, text="Response " + str(index)))
        self.assertEqual(t.packets(self.folder, schedule, readers=True), 1)
        path = next((self.folder / "reader").glob("*.json"))
        reader = t.read(path)
        self.assertEqual(reader["memo"], "Response 4")
        self.assertEqual(reader["change"], "Live change")
        for hidden in ("Private", "fresh-b", "Card 1", "What if?", "Withdraw", "Response 5"):
            self.assertNotIn(hidden, json.dumps(reader))
        path.write_text(json.dumps(dict(reader, continuation="New assessment")), encoding="utf8")
        self.assertEqual(t.packets(self.folder, schedule, readers=False), 2)
        spec = schedule["runs"][run]
        path = self.folder / "review" / (spec["review"] + ".json")
        packet = t.read(path)
        self.assertEqual(packet["rubric"], self.interview["rubric"])
        self.assertIn("reversal", packet["grade"])
        self.assertIn("handoff_success", packet["grade"])
        grade = dict.fromkeys(packet["grade"], False)
        grade.update(checks=[True], recovery=True, preview_preserved=True, reversal=True,
                     first_useful_turn=1, unresolved_count=0)
        path.write_text(json.dumps(dict(packet, grade=grade)), encoding="utf8")
        report = self.cli("report", self.folder)
        stats = report["arms"][spec["arm"] + "/interviews"]
        self.assertEqual(stats["marks"]["reversal"], 1)
        self.assertEqual(stats["marks"]["handoff_success"], 0)
        self.assertEqual(stats["graded_handoff"], 1)
        self.assertEqual(stats["marks"]["complete_rubric"], 0)
        grade["handoff_success"] = True
        path.write_text(json.dumps(dict(packet, grade=grade)), encoding="utf8")
        stats = self.cli("report", self.folder)["arms"][spec["arm"] + "/interviews"]
        self.assertEqual(stats["marks"]["complete_rubric"], 1)
        for secret in ("Private", "fresh-", "Interview only", "Response", "New assessment", "hidden.json"):
            self.assertNotIn(secret, json.dumps(report))

    def test_frozen_bytes_checked_on_every_action(self):
        schedule = t.plan(self.folder, holdout=self.source, **self.opts)
        self.source.write_bytes(self.source.read_bytes() + b" ")
        for action in ("next", "readers", "blind", "report"):
            with self.subTest(action=action), self.assertRaisesRegex(ValueError, "holdout changed"):
                self.cli(action, self.folder, *(["r0001"] if action == "next" else []))
        with self.assertRaisesRegex(ValueError, "holdout changed"):
            t.record(self.folder, schedule, "r0001", self.answer)
        self.assertFalse((self.folder / "responses").exists())

    def test_rejects_repository_paths(self):
        for path, output in ((t.HERE / "openings.json", self.folder), (self.source, t.HERE)):
            with self.assertRaisesRegex(ValueError, "outside the repository"):
                t.plan(output, holdout=path, **self.opts)

    def test_invalid_holdouts_do_not_create_schedule(self):
        bad_cases = [
            {}, {"../bad": self.opening}, {"one": dict(self.opening, opening="  ")},
            {"one": dict(self.opening, private_notes="secret")},
            {"one": dict(self.opening, rubric={"checks": [], "critical": "x"})},
            {"one": dict(self.interview, owner=dict(self.cards, replies=["x"]))},
            {"one": dict(self.interview, owner=dict(self.cards, reversal=None))},
            {"one": dict(self.interview, rubric=self.opening["rubric"])},
        ]
        invalid = ['{"version":1,"version":1,"cases":{}}', '[]', '{"version":2}']
        invalid.extend(json.dumps({"version": 1, "cases": cases}) for cases in bad_cases)
        for raw in invalid:
            self.source.write_text(raw, encoding="utf8")
            with self.assertRaises(ValueError):
                t.plan(self.folder, holdout=self.source, **self.opts)
            self.assertFalse(self.folder.exists())
