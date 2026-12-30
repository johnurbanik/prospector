"""Independent arithmetic for the synthetic fixtures. No product or provider calls."""

import json
import tomllib
from collections import Counter
from dataclasses import dataclass
from fractions import Fraction
from itertools import product
from pathlib import Path

HERE = Path(__file__).resolve().parent
PIPELINE = tomllib.loads((HERE / "pipeline.toml").read_text(encoding="utf8"))
MENUS = json.loads((HERE / "menus.json").read_text(encoding="utf8"))
MIB = 1 << 20


@dataclass(frozen=True)
class Build:
    choices: tuple[str, ...]
    totals: tuple[int, ...]

    def fits(self, limits):
        return all(a <= b for a, b in zip(self.totals, limits, strict=True))


def builds(groups, banned, locked, fixed, *, surcharge=None):
    """Enumerate complete compatible assignments. Fixed charges apply exactly once."""
    for codes in product(*groups):
        if not set(locked).issubset(codes) or any(set(pair).issubset(codes) for pair in banned):
            continue
        costs = [g[c] for g, c in zip(groups, codes, strict=True)]
        totals = [sum(axis) for axis in zip(fixed, *costs, strict=True)]
        if surcharge:
            trigger, axis, amount = surcharge
            if amount < 0:
                raise ValueError("negative surcharge")
            if set(trigger).issubset(codes):
                totals[axis] += amount
        yield Build(codes, tuple(totals))


def planetarium(locked=()):
    # The detail column scores preferences. It is never a fourth cap.
    costs = [{k: v[1:] for k, v in group.items()} for group in PIPELINE["stages"].values()]
    return tuple(builds(costs, PIPELINE["excluded"], locked, (0, 0, 0)))


def minimum(rows, caps, axis):
    """Smallest total on one axis while every other cap stays active, or None."""
    eligible = (row for row in rows if all(v <= caps[i] for i, v in enumerate(row.totals) if i != axis))
    return min(eligible, key=lambda row: (row.totals[axis], row.choices), default=None)


def profiles():
    for locks in ((), ("A4",)):
        rows = planetarium(locks)
        for caps in product(*PIPELINE["levels"].values()):
            yield locks, rows, caps


def grid():
    counts = Counter()
    for locks, rows, caps in profiles():
        counts["profiles"] += 1
        if any(row.fits(caps) for row in rows):
            counts["fit"] += 1
            counts["locked_fit" if locks else "free_fit"] += 1
            continue
        counts["infeasible"] += 1
        if all(min(r.totals[i] for r in rows) <= cap for i, cap in enumerate(caps)):
            counts["individually_within"] += 1
        fixes = 0
        for axis, name in enumerate(PIPELINE["levels"]):
            counts["queries"] += 1
            row = minimum(rows, caps, axis)
            if row is None:
                counts["impossible"] += 1
                continue
            counts[name] += 1
            fixes += 1
        counts[f"{fixes}_fixes"] += 1
    return dict(counts)


def menu(name, *, locked=None, surcharge=None):
    """Reference for additive cases only. Explicit () removes the S2 lock."""
    m = MENUS[name]
    options = builds(m["groups"], m["banned"], m["locked"] if locked is None else locked,
                     m["fixed"], surcharge=surcharge)
    return minimum(options, m["caps"], m["units"].index(m["target"]))


def city():
    seconds = 30 * 24 * 60 * 60
    shared = 80 * MIB + 2 * 48 * seconds
    return tuple(Build((code,), (shared + 3 * size * seconds, ms))
                 for code, size, ms in (("raw", 32, 23), ("inline", 24, 29)))


def raw_queue_limit(staging_bytes):
    """A storage ceiling only. No service rate or drain guarantee is inferred."""
    spare = 500 * MIB - city()[1].totals[0] - staging_bytes
    return spare // (32 - 24) if spare >= 0 else None


def audio(stall_ms):
    """Perfect sharing, two 45 s captures 120 ms apart, time since the second."""
    if stall_ms < 0:
        raise ValueError("negative stall")
    bytes_per_ms = 48 * 2 * 4
    return 2 * MIB + (45_000 + 120 + min(stall_ms, 45_000)) * bytes_per_ms


def fleet_alert(completed, above_250):
    if not 0 <= above_250 <= completed < 2**64:
        raise ValueError("inconsistent counts")
    if completed == 0:
        return None
    return above_250 > completed // 100


@dataclass(frozen=True)
class Clock:
    """Bounds on tau_long/tau_short, before taking log2. No rounding of thresholds."""
    low: Fraction
    high: Fraction | None

    @property
    def control(self):
        return self.high is not None and self.low**5 >= 2**7 and self.high**5 <= 2**8

    @property
    def side(self):
        # A certified above-half history through t implies a strictly later crossing.
        if self.low**5 > 2**9 or (self.high is None and self.low**5 == 2**9):
            return "above"
        if self.high is not None and self.high**5 < 2**9:
            return "below"
        return "unresolved"


def clock(short, *, first_crossing=None, continuous_through=None):
    """Only independently certified first crossings or continuous histories qualify."""
    if (first_crossing is None) == (continuous_through is None):
        raise ValueError("need exactly one certified source")
    a, b = map(Fraction, short)
    if not 0 < a <= b:
        raise ValueError("invalid short clock")
    if first_crossing is None:
        t = Fraction(continuous_through)
        if t <= 0:
            raise ValueError("invalid history")
        return Clock(t / b, None)
    c, d = map(Fraction, first_crossing)
    if not 0 < c <= d:
        raise ValueError("invalid first crossing")
    return Clock(c / b, d / a)


def verdict(first, second, control_256, control_512):
    if not all(c and c.control for c in (control_256, control_512)):
        return "unresolved"
    if first is None or second is None or first.side != second.side:
        return "unresolved"
    return {"above": "slowdown", "below": "against", "unresolved": "unresolved"}[first.side]


if __name__ == "__main__":
    print(json.dumps(grid(), indent=2))
