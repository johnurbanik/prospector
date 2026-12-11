"""4-Tier Epistemic Scale Hierarchy & Expanded-Choice Elicitation Protocol.

Grounded in:
- Wallsten, Budescu, Zwick & Kemp (1993): 65% convey verbally, 70% receive numerically.
- Campbell & Moore (2026): Visual bucket allocation mitigates high-stakes overprecision.
- Mahajan et al. (2026) 'Mind the Gap': Allowing EQUAL and DEPENDS boosts Stated-Revealed
  preference correlation from ~0.2 to ~0.7 by filtering weak forced-choice artifacts.
"""

from enum import StrEnum
from pydantic import BaseModel, Field, model_validator


class EpistemicTier(StrEnum):
    """Stevens-aligned epistemic hierarchy: never demand a stronger scale than needed."""

    TIER_0_CRISP = "tier_0_crisp"
    TIER_1_ORDINAL = "tier_1_ordinal"
    TIER_2_RELATIVE = "tier_2_relative"
    TIER_3_CARDINAL = "tier_3_cardinal"


class ExpandedChoice(StrEnum):
    """Non-coercive elicitation response categories (Mahajan et al. 2026 + Spike deferral)."""

    PREFER_A = "prefer_a"
    PREFER_B = "prefer_b"
    ROUGHLY_EQUAL = "roughly_equal"
    DEPENDS_ON = "depends_on"
    DEFER_TO_SPIKE = "defer_to_spike"


class RelativeOddsBand(StrEnum):
    """Cognitively natural log-odds ratio anchors (Bradley-Terry-Luce Tier 2)."""

    EVEN_1X = "1x_even"
    NOTICEABLE_3X = "3x_noticeable"
    ORDER_OF_MAGNITUDE_10X = "10x_strong"
    DECISIVE_30X_PLUS = "30x_decisive"


class SpohnSurpriseRank(BaseModel):
    """Wolfgang Spohn's ordinal conditional ranking function kappa in {0, 1, 2, ...}.

    kappa = 0: unsurprising / plausible default
    kappa = 1: mildly surprising (~1 in 3 to 1 in 5)
    kappa = 2: surprising (~1 in 10)
    kappa >= 3: black-swan shock if true
    """

    proposition: str
    kappa: int = Field(ge=0, le=10, default=0)


class CredalInterval(BaseModel):
    """Tier-3 imprecise probability or physical-unit envelope [lower, upper]."""

    lower: float
    median: float | None = None
    upper: float
    unit: str = "probability"
    provenance: str = "human_prior"

    @model_validator(mode="after")
    def _check_order(self) -> "CredalInterval":
        if self.lower > self.upper:
            raise ValueError(f"lower ({self.lower}) cannot exceed upper ({self.upper})")
        if self.median is not None and not (self.lower <= self.median <= self.upper):
            raise ValueError(
                f"median ({self.median}) must lie within [{self.lower}, {self.upper}]"
            )
        return self

    @property
    def epistemic_width(self) -> float:
        return self.upper - self.lower


class BucketAllocation(BaseModel):
    """Visual relative mass allocation across mutually exclusive possibilities."""

    buckets: dict[str, float] = Field(
        description="Mapping from option/region ID to non-negative relative visual weight."
    )

    def normalized(self) -> dict[str, float]:
        total = sum(max(0.0, v) for v in self.buckets.values())
        if total <= 0.0:
            n = len(self.buckets) or 1
            return {k: 1.0 / n for k in self.buckets}
        return {k: max(0.0, v) / total for k, v in self.buckets.items()}


class ProbeResponse(BaseModel):
    """Recorded user answer to an EIG-scheduled probe card."""

    probe_id: str
    target_node_ids: list[str] = Field(default_factory=list)
    choice: ExpandedChoice
    strength: RelativeOddsBand = RelativeOddsBand.NOTICEABLE_3X
    depends_condition: str | None = Field(
        default=None,
        description="Context variable named when choice == DEPENDS_ON.",
    )
    spike_question: str | None = Field(
        default=None,
        description="Empirical lookup or experiment generated when choice == DEFER_TO_SPIKE.",
    )
    bucket_allocation: BucketAllocation | None = None
    notes: str = ""
