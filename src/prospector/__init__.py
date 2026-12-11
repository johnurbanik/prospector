"""Prospector: Visual-first neuro-symbolic decision, sensemaking, and spec compiler."""

from prospector.compilers import AgentExecutionBundle, compile_agent_bundle, compile_human_report
from prospector.epistemic import (
    CredalInterval,
    EpistemicTier,
    ExpandedChoice,
    ProbeResponse,
    RelativeOddsBand,
    SpohnSurpriseRank,
)
from prospector.models import (
    ArgumentNode,
    Module,
    ProspectGraph,
    ResourceBorder,
    ScenarioTest,
    Seam,
    WorkspacePhase,
)
from prospector.morphology import (
    ConsistencyLayer,
    CrossConsistencyRule,
    MorphologicalDimension,
    MorphologicalField,
)

__version__ = "0.2.0"

__all__ = [
    "AgentExecutionBundle",
    "ArgumentNode",
    "ConsistencyLayer",
    "CredalInterval",
    "CrossConsistencyRule",
    "EpistemicTier",
    "ExpandedChoice",
    "Module",
    "MorphologicalDimension",
    "MorphologicalField",
    "ProbeResponse",
    "ProspectGraph",
    "RelativeOddsBand",
    "ResourceBorder",
    "ScenarioTest",
    "Seam",
    "SpohnSurpriseRank",
    "WorkspacePhase",
    "compile_agent_bundle",
    "compile_human_report",
]
