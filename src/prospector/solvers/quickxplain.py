"""Ulrich Junker's QUICKXPLAIN (AAAI 2004): Preferred Minimal Conflict Finder.

Grounded in:
- Junker (2004) 'QUICKXPLAIN: Preferred Explanations and Relaxations for Over-Constrained
  Problems', AAAI-04, pp. 167-172 (`research/texts/2004_junker_quickxplain.txt`).

Works generically over ANY monotonic consistency oracle (Z3 SMT assumption checks,
Clingo ASP satisfiability, HiGHS LP feasibility, or pure Python budget checks) in
O(k * log(n / k)) consistency checks using only an ordinal priority ordering.
"""

from collections.abc import Callable, Sequence
from typing import TypeVar

C = TypeVar("C")


def quickxplain(
    background: Sequence[C],
     prioritized_constraints: Sequence[C],
    is_consistent: Callable[[Sequence[C]], bool],
) -> list[C]:
    """Return the unique <_{antilex}-preferred minimal conflict subset of `prioritized_constraints`.

    Parameters
    ----------
    background:
        Immutable background axioms/physics `B` (assumed consistent on their own).
    prioritized_constraints:
        Relaxable user constraints `C = [c_1, ..., c_n]` ordered from MOST important (`c_1`)
        to LEAST important (`c_n`).
    is_consistent:
        Monotonic satisfiability predicate returning True iff a constraint sequence has a solution.

    Returns
    -------
    list[C]
        Empty list if `B U C` is already consistent; otherwise a minimal irreducible conflict
        focusing on the highest-priority conflicting constraints.
    """
    bg = list(background)
    reqs = list(prioritized_constraints)
    if not reqs or is_consistent(bg + reqs):
        return []
    if not is_consistent(bg):
        raise ValueError("Background constraints B are already inconsistent.")
    return _qx_rec(bg, bg, reqs, is_consistent)


def _qx_rec(
    b: list[C],
    delta: list[C],
    c: list[C],
    is_consistent: Callable[[Sequence[C]], bool],
) -> list[C]:
    if delta and not is_consistent(b):
        return []
    if len(c) == 1:
        return list(c)

    mid = len(c) // 2
    c1, c2 = c[:mid], c[mid:]
    delta2 = _qx_rec(b + c1, c1, c2, is_consistent)
    delta1 = _qx_rec(b + delta2, delta2, c1, is_consistent)
    return delta1 + delta2
