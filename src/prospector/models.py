"""Simonian Bordered Block-Diagonal Specification & Belief Graph.

Grounded in:
- Simon (1962) 'The Architecture of Complexity': Near-decomposable rooms exposing
  aggregate summaries ('one thermometer per room'), off-diagonal seams, and global
  consumption/resource borders.
- Parnas (1972): Decompose modules to encapsulate volatile/uncertain decisions.
- Mohanani, Turhan & Ralph (IEEE TSE 2019): Keep early framing in 'PossibilitySpace'
  before locking 'CommitmentSpace' to prevent requirements fixation.
- Toulmin (1958) & Pollock (1987): Separate Claims, Grounds, Warrants, Rebutters,
  and Undercutting Defeaters.
"""

from enum import StrEnum
from pydantic import BaseModel, Field

from prospector.epistemic import CredalInterval, ProbeResponse
from prospector.morphology import MorphologicalField
from prospector.solvers.stnu import TemporalLink


class WorkspacePhase(StrEnum):
    POSSIBILITY_SPACE = "possibility_space"
    COMMITMENT_SPACE = "commitment_space"


class DoorKind(StrEnum):
    ONE_WAY_IRREVERSIBLE = "one_way"
    TWO_WAY_REVERSIBLE = "two_way"


class DecisionStatus(StrEnum):
    UNPROBED = "unprobed"
    TENTATIVE = "tentative"
    LOCKED = "locked"
    DEFERRED_TO_SPIKE = "deferred_to_spike"


class DecisionNode(BaseModel):
    id: str
    title: str
    door_kind: DoorKind = DoorKind.ONE_WAY_IRREVERSIBLE
    status: DecisionStatus = DecisionStatus.UNPROBED
    candidates: list[str] = Field(default_factory=list)
    selected: str | None = None
    rationale: str = ""
    volatility_rank: int = Field(
        default=1,
        ge=1,
        le=5,
        description="Parnas volatility rank (5 = highest uncertainty/likelihood of change).",
    )
    priority_rank: int = Field(
        default=1,
        ge=1,
        description="Ordinal importance rank (1 = highest priority; used by QuickXplain/Outranking).",
    )
    veto_condition: str | None = None


class ArgumentNode(BaseModel):
    """IBIS + Toulmin + Pollock defeasible argument unit."""

    id: str
    claim: str = Field(description="Falsifiable full-sentence assertion (Assertion-Evidence ready).")
    grounds: list[str] = Field(default_factory=list, description="Empirical evidence or citations.")
    warrant: str = Field(
        default="",
        description="Unspoken or abductively surfaced bridge assumption linking grounds to claim.",
    )
    rebutters: list[str] = Field(
        default_factory=list,
        description="Counter-arguments directly attacking the claim.",
    )
    undercutters: list[str] = Field(
        default_factory=list,
        description="Pollock undercutting defeaters attacking the warrant/methodology.",
    )


class Module(BaseModel):
    """Nearly decomposable Simonian sub-assembly encapsulating related decisions."""

    id: str
    name: str
    purpose: str
    aggregate_summary: str = Field(
        default="",
        description="Simon's 'single thermometer': low-dimensional contract exposed to neighbors.",
    )
    phase: WorkspacePhase = WorkspacePhase.POSSIBILITY_SPACE
    decisions: list[DecisionNode] = Field(default_factory=list)
    arguments: list[ArgumentNode] = Field(default_factory=list)
    resource_draws: dict[str, CredalInterval] = Field(
        default_factory=dict,
        description="Mapping from global ResourceBorder ID to this module's estimated draw.",
    )


class Seam(BaseModel):
    """Sparse off-diagonal coupling or Goldratt tension cloud between two Modules."""

    id: str
    source_module_id: str
    target_module_id: str
    interface_contract: str
    coupling_strength: str = Field(default="weak", description="weak | moderate | cyclic_dsm")
    unresolved_tension: str | None = Field(
        default=None,
        description="Optional Goldratt Evaporating Cloud / cross-module conflict statement.",
    )


class ResourceBorder(BaseModel):
    """Global resource conservation budget coupling across all modules (Simon 1962 p. 475)."""

    id: str
    label: str
    ceiling: float
    unit: str
    hard_limit: bool = True
    stretch_ceiling: float | None = None


class ScenarioTest(BaseModel):
    """Kruchten (+1) / ClarifyGPT concrete boundary scenario ('unit test for the plan')."""

    id: str
    module_id: str | None = None
    stimulus: str
    context: str = ""
    expected_outcome: str
    is_veto_invariant: bool = False


class ProspectGraph(BaseModel):
    """Root local-first / CRDT-syncable Prospector workspace document."""

    id: str
    title: str
    domain_id: str = "general"
    vision_statement: str = ""
    non_goals: list[str] = Field(default_factory=list)
    phase: WorkspacePhase = WorkspacePhase.POSSIBILITY_SPACE
    modules: list[Module] = Field(default_factory=list)
    seams: list[Seam] = Field(default_factory=list)
    resource_borders: list[ResourceBorder] = Field(default_factory=list)
    morphology: MorphologicalField | None = None
    temporal_links: list[TemporalLink] = Field(default_factory=list)
    scenarios: list[ScenarioTest] = Field(default_factory=list)
    probe_history: list[ProbeResponse] = Field(default_factory=list)

    def check_resource_borders(self) -> list[str]:
        """Fast deterministic envelope check across global resource borders."""
        warnings: list[str] = []
        for border in self.resource_borders:
            low_sum = 0.0
            high_sum = 0.0
            for mod in self.modules:
                draw = mod.resource_draws.get(border.id)
                if draw is not None:
                    low_sum += draw.lower
                    high_sum += draw.upper
            if low_sum > border.ceiling:
                warnings.append(
                    f"HARD OVERRUN on '{border.label}': minimum sum {low_sum:.2f} {border.unit} "
                    f"exceeds ceiling {border.ceiling:.2f} {border.unit}."
                )
            elif high_sum > border.ceiling:
                warnings.append(
                    f"TAIL RISK on '{border.label}': upper envelope {high_sum:.2f} {border.unit} "
                    f"exceeds ceiling {border.ceiling:.2f} {border.unit} (min={low_sum:.2f})."
                )
        return warnings
