"""Dual-Target Compilers: Human Domain Report & Modular Agent Execution Bundle.

Grounded in:
- Mahajan et al. (May 2026) 'Mind the Gap': Injecting flat lists of 16+ preferences into
  an LLM system prompt fails or regresses alignment. Agent bundles MUST therefore partition
  work along Simonian module seams with small local constraint sets, hard vetoes, and
  concrete ScenarioTest acceptance rubrics.
"""

from pydantic import BaseModel, Field

from prospector.epistemic import ExpandedChoice
from prospector.models import DecisionStatus, ProspectGraph, ScenarioTest


class AgentModuleTask(BaseModel):
    module_id: str
    module_name: str
    purpose: str
    aggregate_interface_contract: str
    locked_decisions: dict[str, str] = Field(default_factory=dict)
    neighbor_seam_contracts: list[str] = Field(default_factory=list)
    veto_invariants: list[str] = Field(default_factory=list)
    resource_allocations: dict[str, tuple[float, float, str]] = Field(default_factory=dict)
    acceptance_scenarios: list[ScenarioTest] = Field(default_factory=list)


class SpikeTask(BaseModel):
    source_id: str
    question: str
    blocking_modules: list[str] = Field(default_factory=list)


class AgentExecutionBundle(BaseModel):
    """Structured JSON/YAML packet ready to pipe to Deck, Pi, Claude Code, or Codex."""

    workspace_id: str
    title: str
    domain_id: str
    vision_statement: str
    non_goals: list[str] = Field(default_factory=list)
    border_warnings: list[str] = Field(default_factory=list)
    module_tasks: list[AgentModuleTask] = Field(default_factory=list)
    research_spikes: list[SpikeTask] = Field(default_factory=list)


def compile_agent_bundle(graph: ProspectGraph) -> AgentExecutionBundle:
    module_tasks: list[AgentModuleTask] = []
    spikes: list[SpikeTask] = []

    for mod in graph.modules:
        locked: dict[str, str] = {}
        vetoes: list[str] = []
        for dec in mod.decisions:
            if dec.selected and dec.status == DecisionStatus.LOCKED:
                locked[dec.title] = dec.selected
            if dec.veto_condition:
                vetoes.append(dec.veto_condition)
            if dec.status == DecisionStatus.DEFERRED_TO_SPIKE:
                spikes.append(
                    SpikeTask(
                        source_id=dec.id,
                        question=f"Resolve deferred decision: {dec.title}",
                        blocking_modules=[mod.id],
                    )
                )

        seam_contracts = [
            f"[{s.source_module_id} <-> {s.target_module_id}] {s.interface_contract}"
            for s in graph.seams
            if s.source_module_id == mod.id or s.target_module_id == mod.id
        ]
        mod_scenarios = [
            sc for sc in graph.scenarios if sc.module_id in (mod.id, None)
        ]
        for sc in mod_scenarios:
            if sc.is_veto_invariant:
                vetoes.append(f"Scenario '{sc.id}': {sc.stimulus} => {sc.expected_outcome}")

        allocs = {
            b_id: (interval.lower, interval.upper, interval.unit)
            for b_id, interval in mod.resource_draws.items()
        }

        module_tasks.append(
            AgentModuleTask(
                module_id=mod.id,
                module_name=mod.name,
                purpose=mod.purpose,
                aggregate_interface_contract=mod.aggregate_summary,
                locked_decisions=locked,
                neighbor_seam_contracts=seam_contracts,
                veto_invariants=vetoes,
                resource_allocations=allocs,
                acceptance_scenarios=mod_scenarios,
            )
        )

    for resp in graph.probe_history:
        if resp.choice == ExpandedChoice.DEFER_TO_SPIKE and resp.spike_question:
            spikes.append(
                SpikeTask(
                    source_id=resp.probe_id,
                    question=resp.spike_question,
                    blocking_modules=resp.target_node_ids,
                )
            )

    return AgentExecutionBundle(
        workspace_id=graph.id,
        title=graph.title,
        domain_id=graph.domain_id,
        vision_statement=graph.vision_statement,
        non_goals=list(graph.non_goals),
        border_warnings=graph.check_resource_borders(),
        module_tasks=module_tasks,
        research_spikes=spikes,
    )


def compile_human_report(graph: ProspectGraph) -> str:
    """Render a readable, provenance-rich Markdown specification & decision report."""
    lines = [
        f"# {graph.title}",
        "",
        f"- **Domain:** `{graph.domain_id}` | **Phase:** `{graph.phase}`",
    ]
    if graph.vision_statement:
        lines.extend(["", "## Vision & Governing Intent", "", graph.vision_statement])

    if graph.non_goals:
        lines.extend(["", "## Explicit Non-Goals", ""])
        for ng in graph.non_goals:
            lines.append(f"- {ng}")

    warnings = graph.check_resource_borders()
    if graph.resource_borders:
        lines.extend(["", "## Global Resource Borders", ""])
        for b in graph.resource_borders:
            kind = "Hard Cap" if b.hard_limit else "Elastic Target"
            lines.append(f"- **{b.label}:** <= {b.ceiling} {b.unit} (*{kind}*)")
        for w in warnings:
            lines.append(f"  - WARNING: {w}")

    if graph.morphology:
        feas = graph.morphology.propagate(include_normative=False)
        lines.extend(
            [
                "",
                "## Morphological Solution Space (Feasibility-First CCA)",
                "",
                f"- **Surviving Feasible Configurations:** {feas.surviving_count} / {feas.total_formal_configurations}",
            ]
        )

    if graph.modules:
        lines.extend(["", "## Simonian Sub-Assemblies (Modules)", ""])
        for mod in graph.modules:
            lines.append(f"### {mod.name} (`{mod.id}`)")
            lines.append(f"*{mod.purpose}*")
            if mod.aggregate_summary:
                lines.append(f"- **Interface Summary:** {mod.aggregate_summary}")
            for dec in mod.decisions:
                sel = dec.selected or "UNRESOLVED"
                lines.append(f"- **Decision [{dec.status}] {dec.title}:** `{sel}`")
            for arg in mod.arguments:
                lines.append(f"- **Assertion:** {arg.claim}")
                if arg.warrant:
                    lines.append(f"  - *Warrant:* {arg.warrant}")
                for u in arg.undercutters:
                    lines.append(f"  - *Undercutter / Backup Check:* {u}")
            lines.append("")

    if graph.scenarios:
        lines.extend(["## Scenario Acceptance Tests", ""])
        for sc in graph.scenarios:
            tag = " [VETO INVARIANT]" if sc.is_veto_invariant else ""
            lines.append(f"- **`{sc.id}`{tag}:** When *{sc.stimulus}* -> **{sc.expected_outcome}**")

    return "\n".join(lines).strip() + "\n"
