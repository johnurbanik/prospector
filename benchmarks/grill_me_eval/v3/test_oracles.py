"""Regression checks on the authored mathematical cases and recorded baselines."""

import unittest
from math import log2, prod

import historical
import oracles as o
from oracles import Build, MIB, clock, verdict


class CatalogTests(unittest.TestCase):
    def test_complete_grid_and_predecessors(self):
        self.assertEqual(prod(map(len, o.PIPELINE["stages"].values())), 108)
        self.assertEqual(len(o.planetarium()), 59)
        self.assertEqual(o.grid(), {
            "profiles": 432, "fit": 103, "free_fit": 77, "locked_fit": 26,
            "infeasible": 329, "individually_within": 70, "queries": 987,
            "0_fixes": 127, "1_fixes": 154, "2_fixes": 43, "3_fixes": 5,
            "ram": 77, "latency": 107, "power": 71, "impossible": 732,
        })
        for locks, rows, caps in o.profiles():
            if any(row.fits(caps) for row in rows):
                continue
            for axis in range(3):
                with self.subTest(locks=locks, caps=caps, axis=axis):
                    solution = o.minimum(rows, caps, axis)
                    test = list(caps)
                    if solution is None:
                        test[axis] = max(r.totals[axis] for r in rows)
                    else:
                        self.assertTrue(set(locks).issubset(solution.choices))
                        test[axis] = solution.totals[axis]
                        self.assertGreater(test[axis], caps[axis])
                        self.assertTrue(solution.fits(test))
                        test[axis] -= 1
                    self.assertFalse(any(row.fits(test) for row in rows))

    def test_achievable_totals_and_alternatives(self):
        rows = o.planetarium()
        minima = tuple(min(r.totals[i] for r in rows) for i in range(3))
        self.assertEqual(minima, (223, 197, 153))
        self.assertFalse(any(r.fits(minima) for r in rows))
        self.assertEqual(o.minimum(rows, (220, 200, 240), 0),
                         Build(("A1", "B1", "C1", "D1"), (274, 197, 232)))
        self.assertEqual(o.minimum(rows, (223, 200, 240), 1),
                         Build(("A1", "B1", "C2", "D1"), (223, 244, 184)))
        self.assertFalse(any(r.fits((273, 200, 240)) or r.fits((223, 243, 240)) for r in rows))

    def test_all_three_menus(self):
        self.assertEqual(sum(prod(map(len, m["groups"])) for m in o.MENUS.values()), 1186)
        self.assertEqual(o.menu("ring", locked=()), Build(("P2", "S3", "L2", "C2"), (312, 182, 35)))
        self.assertEqual(o.menu("ring"), Build(("P3", "S2", "L2", "C2"), (318, 183, 30)))
        self.assertEqual(o.menu("dome"), Build(("G4", "V2", "A3", "E3", "F4"), (422, 491, 100)))
        self.assertEqual(o.menu("tent"), Build(("B1", "M3", "L2", "D1"), (21, 236, 9)))

    def test_dome_switch_and_unsupported_quantiles(self):
        self.assertEqual(o.menu("dome", surcharge=(("G4",), 1, 9)).totals, (422, 500, 100))
        self.assertEqual(o.menu("dome", surcharge=(("G4",), 1, 10)),
                         Build(("G1", "V2", "A1", "E4", "F1"), (438, 480, 98)))
        # Each stage has one late frame in 100. Marginal p99s do not identify
        # whether the outliers coincide. The end-to-end p99 can take either value.
        one = [1000] + [200] * 99
        other = one[::-1]
        self.assertEqual(sorted(one)[98], sorted(other)[98])
        self.assertEqual([sorted(a+b+20 for a, b in zip(one, r))[98] for r in (one, other)],
                         [420, 1220])

    def test_tent_switch_and_dominated_surcharge(self):
        charge = lambda hours: o.menu("tent", surcharge=(("B1", "M3"), 0, hours))
        self.assertEqual([charge(h).totals[0] for h in (0, 2, 3, 4)], [21, 23, 24, 24])
        self.assertEqual(charge(4), Build(("B2", "M3", "L1", "D1"), (24, 238, 8)))
        # B2 already loses at zero. A nonnegative charge cannot improve it.
        self.assertNotIn("B2", o.menu("tent").choices)
        self.assertEqual(o.menu("tent", surcharge=(("B2",), 0, 10**9)), o.menu("tent"))


class TechnicalTests(unittest.TestCase):
    def test_city_requires_one_design(self):
        raw, inline = o.city()
        self.assertEqual(raw.totals, (581_550_080, 23))
        self.assertEqual(inline.totals, (519_342_080, 29))
        self.assertEqual([row.fits((500 * MIB, 25)) for row in (raw, inline)], [False, False])
        self.assertEqual([row.fits((500 * MIB, 29)) for row in (raw, inline)], [False, True])
        for staging, limit in ((0, 618_240), (MIB, 487_168)):
            self.assertEqual(o.raw_queue_limit(staging), limit)
            self.assertEqual(inline.totals[0] + staging + 8 * limit, 500 * MIB)
            self.assertGreater(inline.totals[0] + staging + 8 * (limit + 1), 500 * MIB)

    def test_audio_unbounded_stall(self):
        self.assertEqual(o.audio(0) - 2 * MIB, 17_326_080)
        self.assertEqual(o.audio(1_800) - o.audio(0), 691_200)
        self.assertEqual(o.audio(36_800), 32 * MIB)
        self.assertGreater(o.audio(36_801), 32 * MIB)
        self.assertEqual(o.audio(45_000), 36_703_232)
        self.assertEqual(o.audio(10**9) - 32 * MIB, 3_148_800)
        self.assertEqual(o.audio(10**9) - 35 * MIB, 3_072)

    def test_audit_preview_first_crossing_and_controls(self):
        small = clock((39, 41), first_crossing=(150, 156))
        controls = (clock((39, 41), first_crossing=(111, 115)),
                    clock((39.5, 41.5), first_crossing=(112, 116)))
        short = (39.5, 41.5)
        original = clock(short, first_crossing=(149, 157))
        self.assertEqual(verdict(small, original, *controls), "slowdown")
        live = clock(short, continuous_through=125)
        self.assertAlmostEqual(log2(live.low), 1.5907448533151625)
        self.assertIsNone(live.high)
        self.assertEqual(verdict(small, live, *controls), "unresolved")
        preview = clock(short, continuous_through=145)
        self.assertEqual(verdict(small, preview, *controls), "slowdown")
        self.assertEqual(verdict(small, preview, None, controls[1]), "unresolved")
        self.assertEqual(verdict(small, preview, small, controls[1]), "unresolved")
        self.assertEqual(verdict(*controls, *controls), "against")
        # A lone sample supplies neither a crossing nor a continuous history.
        with self.assertRaises(ValueError):
            clock(short)
        self.assertEqual(verdict(small, live, *controls), "unresolved")
        self.assertEqual(next(t for t in range(125, 181)
                              if clock(short, continuous_through=t).side == "above"), 145)
        for bracket, result in [((137, 137), "unresolved"), ((144.5, 145), "unresolved"),
                                (("144.52", "144.88"), "slowdown")]:
            late = clock(short, first_crossing=bracket)
            self.assertEqual(verdict(small, late, *controls), result)

    def test_fleet_indistinguishable_aggregates(self):
        p99 = lambda xs: sorted(xs)[(len(xs) * 99 + 99) // 100 - 1]
        a, alt = [250] * 100, [250] * 99 + [251]
        b = [250] * 98 + [251] * 2
        self.assertEqual((p99(a), p99(alt), p99(b)), (250, 250, 251))
        self.assertEqual((p99(a+b), p99(alt+b)), (250, 251))
        self.assertIsNone(o.fleet_alert(0, 0))
        for n in (*range(1, 400), 2**64-1):
            for slow in {0, n//100, n//100+1, n}:
                self.assertEqual(o.fleet_alert(n, slow), n-slow < (99*n+99)//100)

    def test_aliasing_bursts_and_interaction(self):
        aliases = [[min(f % rate, -f % rate) for f in (143, 857)] for rate in (500, 1000, 1200)]
        self.assertEqual(aliases, [[143, 143], [143, 143], [143, 343]])
        for rate, peak, left in ((150, 540, 600), (164, 512, 0), (180, 480, 0)):
            frames = (420-rate) * 8
            self.assertEqual(frames * 256 // 1024, peak)
            self.assertEqual(max(0, frames - (rate-120) * 52), left)
        for optimizer, scheduler, interaction in ((40, 40, 40), (80, 40, 0), (55, 50, 15)):
            self.assertEqual(80 - optimizer - scheduler + 40, interaction)

    def test_qualitative_counterexamples(self):
        for retry in (0, 1):
            self.assertNotEqual([stamped + retry for stamped in (0, 1)], [1, 1])
        # A physical order in either direction fits the two uncertainty intervals.
        self.assertEqual((max(100-8, 110-8), min(100+8, 110+8)), (102, 108))
        self.assertEqual((90 + 2*2, 10 + 18*2), (94, 46))
        self.assertEqual(sum(n > s for n, s in ((90, 10), (2, 18), (2, 18))), 1)
        self.assertGreater(7*90, 6*90)


class HistoryTests(unittest.TestCase):
    def test_openings_and_policies(self):
        self.assertEqual([(r["seen"], r["missing"], r["complete"], r["request"])
                          for r in historical.openings().values()],
                         [(16, 0, 14, 16), (16, 0, 14, 4), (16, 0, 13, 7), (5, 3, 0, 5)])
        self.assertEqual([(r["open_choice"], r["settled_request"]) for r in historical.pairs().values()],
                         [(3, 3), (0, 0), (3, 0)])
        self.assertEqual([r["total_words"] for r in historical.interviews().values()], [6700, 7273])

    def test_local_proxy_has_unequal_replies(self):
        results = historical.local_proxy()
        self.assertEqual([r["mean_pct"] for r in results.values()], [58.1, 37.6, 58.5, 49.6])
        for key, row in results.items():
            self.assertEqual(row["replies"], [5 if key.endswith("prospector") else 4] * 6)
