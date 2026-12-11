"""Simple Temporal Networks with Uncertainty (STNU) Triangular Dynamic Controllability.

Grounded in:
- Morris, Muscettola & Vidal (IJCAI 2001) 'Dynamic Control of Plans With Temporal Uncertainty'
  (`research/texts/2001_morris_dynamic_control_of_plans_with_temporal_uncertainty.txt`).

Separates controllable `Requirement` links from Nature/vendor-controlled `Contingent` links
(e.g., PCB fab spin, IRB approval, assay turnaround) to detect plans that implicitly
'squeeze' uncontrollable durations and to derive conditional execution wait rules.
"""

from enum import StrEnum
from pydantic import BaseModel


class LinkKind(StrEnum):
    REQUIREMENT = "requirement"
    CONTINGENT = "contingent"


class TemporalLink(BaseModel):
    id: str
    source_event: str
    target_event: str
    lower: float
    upper: float
    kind: LinkKind = LinkKind.REQUIREMENT


class StnuCheckResult(BaseModel):
    dynamically_controllable: bool
    tightened_ab_bounds: tuple[float, float] | None = None
    wait_rule: str | None = None
    violation_reason: str | None = None


def check_triangle_stnu(
    ac_contingent: TemporalLink,
    ab_requirement: TemporalLink,
    bc_requirement: TemporalLink,
) -> StnuCheckResult:
    """Verify Morris et al. (2001, Section 3) triangular STNU reduction.

    Triangle:
    - A -> C is a CONTINGENT link with Nature-controlled duration [x, y] (0 < x <= y).
    - A -> B is an agent-controlled REQUIREMENT link with initial bounds [p, q].
    - B -> C is a REQUIREMENT link with bounds [u, v] (meaning T_C - T_B in [u, v]).
    """
    x, y = ac_contingent.lower, ac_contingent.upper
    p, q = ab_requirement.lower, ab_requirement.upper
    u, v = bc_requirement.lower, bc_requirement.upper

    # Pseudo-controllability check: requirement path A -> B -> C cannot squeeze Nature's [x, y]
    # Implied bounds on A -> C from AB + BC are [p + u, q + v]; Nature requires [x, y] subseteq [p+u, q+v]
    if p + u > x or q + v < y:
        return StnuCheckResult(
            dynamically_controllable=False,
            violation_reason=(
                f"Contingent link '{ac_contingent.id}' [{x}, {y}] is squeezed by requirement "
                f"window [{p + u}, {q + v}] — plan assumes Nature finishes inside a narrower window."
            ),
        )

    # Case 1: Follow case (v < 0 => B strictly follows C; C is already observed when B executes)
    if v < 0:
        low_ab = max(p, x - v)
        high_ab = min(q, y - u)
        return StnuCheckResult(
            dynamically_controllable=True,
            tightened_ab_bounds=(low_ab, high_ab),
        )

    # Case 2: Precede case (u >= 0 => B executes before or at C without observing C)
    if u >= 0:
        new_low = max(p, y - v)
        new_high = min(q, x - u)
        if new_low > new_high:
            return StnuCheckResult(
                dynamically_controllable=False,
                violation_reason=(
                    f"Precede reduction [{y - v}, {x - u}] on '{ab_requirement.id}' is empty: "
                    f"cannot schedule '{ab_requirement.target_event}' blindly before observing "
                    f"contingent '{ac_contingent.target_event}'."
                ),
            )
        return StnuCheckResult(
            dynamically_controllable=True,
            tightened_ab_bounds=(new_low, new_high),
        )

    # Case 3: Unordered case (u < 0 <= v) => derives Morris's ternary conditional WAIT rule
    wait_expiry = y - v
    effective_low = max(p, min(x, wait_expiry))
    if effective_low > q or wait_expiry > q:
        return StnuCheckResult(
            dynamically_controllable=False,
            violation_reason=(
                f"Conditional wait expiry ({wait_expiry}) exceeds '{ab_requirement.id}' upper "
                f"deadline ({q}) when Nature takes worst-case duration ({y})."
            ),
        )
    return StnuCheckResult(
        dynamically_controllable=True,
        tightened_ab_bounds=(effective_low, q),
        wait_rule=(
            f"Hold '{ab_requirement.target_event}' until EITHER contingent "
            f"'{ac_contingent.target_event}' completes OR {wait_expiry} time units elapse after "
            f"'{ac_contingent.source_event}'."
        ),
    )
