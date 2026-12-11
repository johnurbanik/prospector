"""Bisdorff (2004) Concordant Outranking with Multiple Criteria of Ordinal Significance.

Grounded in:
- Raymond Bisdorff (2004) 'Concordant outranking with multiple criteria of ordinal
  significance', 4OR (`research/texts/2004_bisdorff_concordant_outranking_with_multiple_criteria_of_ordinal.txt`).

Evaluates whether alternative `a` robustly outranks alternative `b` across ALL valid cardinal
weight vectors `w` compatible with the user's purely ORDINAL priority ranking of criteria,
while honoring indifference (`q`), strict preference (`p`), and hard veto (`v`) thresholds.
Requires ZERO fake numerical criterion weights from the user.
"""

from enum import StrEnum
from pydantic import BaseModel, Field


class OutrankingTruth(StrEnum):
    TRUE = "true"
    FALSE = "false"
    UNDETERMINED = "undetermined_or_incomparable"


class OrdinalCriterion(BaseModel):
    id: str
    ordinal_rank: int = Field(
        ge=1,
        description="1 = most important criterion, 2 = next, etc. Ties allowed.",
    )
    higher_is_better: bool = True
    indifference_q: float = Field(default=0.0, ge=0.0)
    preference_p: float = Field(default=1.0, ge=0.0)
    veto_v: float | None = Field(default=None, ge=0.0)

    def signed_diff(self, val_a: float, val_b: float) -> float:
        return (val_a - val_b) if self.higher_is_better else (val_b - val_a)

    def local_credibility(self, val_a: float, val_b: float) -> float:
        delta = self.signed_diff(val_a, val_b)
        if delta >= -self.indifference_q:
            return 1.0
        if delta <= -self.preference_p:
            return 0.0
        span = self.preference_p - self.indifference_q
        if span <= 0.0:
            return 0.0
        return (self.preference_p + delta) / span

    def triggers_veto(self, val_a: float, val_b: float) -> bool:
        if self.veto_v is None:
            return False
        return self.signed_diff(val_a, val_b) <= -self.veto_v


def evaluate_outranking(
    criteria: list[OrdinalCriterion],
    perf_a: dict[str, float],
    perf_b: dict[str, float],
) -> OutrankingTruth:
    """Test whether `a` concordantly outranks `b` across all weights obeying ordinal ranks.

    By polyhedral extreme-point duality of the ordinal weight simplex
    `w_(1) >= w_(2) >= ... >= w_(m) >= 0, sum(w) = 1`, the extreme points are the uniform
    prefixes `(1/k, ..., 1/k, 0, ..., 0)` for each distinct rank prefix `k`.
    - If ANY criterion triggers a hard veto (`delta <= -v`), outranking is strictly FALSE.
    - If `min_w sum(w_j * r_j) > 0.5` across all ordinal extreme points, outranking is TRUE.
    - If `max_w sum(w_j * r_j) < 0.5` across all ordinal extreme points, outranking is FALSE.
    - Otherwise, truth is UNDETERMINED (either weight-sensitive or mutually incomparable).
    """
    if not criteria:
        return OutrankingTruth.UNDETERMINED

    for crit in criteria:
        if crit.triggers_veto(perf_a[crit.id], perf_b[crit.id]):
            return OutrankingTruth.FALSE

    # Group local credibilities by distinct ordinal rank levels sorted 1..K
    by_rank: dict[int, list[float]] = {}
    for crit in criteria:
        cred = crit.local_credibility(perf_a[crit.id], perf_b[crit.id])
        by_rank.setdefault(crit.ordinal_rank, []).append(cred)

    ordered_ranks = sorted(by_rank.keys())

    # Extreme points of w_r1 >= w_r2 >= ... >= 0: within a tied rank block, adversarial min/max
    # puts weight on the lowest/highest credibility item(s) in that tied block.
    prefix_min_scores: list[float] = []
    prefix_max_scores: list[float] = []

    running_min_items: list[float] = []
    running_max_items: list[float] = []
    for r in ordered_ranks:
        block = sorted(by_rank[r])
        # Check intermediate extreme points within tied block as well as full block
        for val in block:
            running_min_items.append(val)
            prefix_min_scores.append(sum(running_min_items) / len(running_min_items))
        for val in reversed(block):
            running_max_items.append(val)
            prefix_max_scores.append(sum(running_max_items) / len(running_max_items))

    if min(prefix_min_scores) > 0.5:
        return OutrankingTruth.TRUE
    if max(prefix_max_scores) < 0.5:
        return OutrankingTruth.FALSE
    return OutrankingTruth.UNDETERMINED
