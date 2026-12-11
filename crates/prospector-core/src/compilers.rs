//! Dual-Target Compilers: Human Domain Report & Simonian-Modular Agent Execution Bundle.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

use crate::epistemic::ExpandedChoice;
use crate::models::{DecisionStatus, ProspectGraph, ScenarioTest};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentModuleTask {
    pub module_id: String,
    pub module_name: String,
    pub purpose: String,
    pub aggregate_interface_contract: String,
    pub locked_decisions: BTreeMap<String, String>,
    pub neighbor_seam_contracts: Vec<String>,
    pub veto_invariants: Vec<String>,
    pub resource_allocations: BTreeMap<String, (f64, f64, String)>,
    pub acceptance_scenarios: Vec<ScenarioTest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpikeTask {
    pub source_id: String,
    pub question: String,
    pub blocking_modules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentExecutionBundle {
    pub workspace_id: String,
    pub title: String,
    pub domain_id: String,
    pub vision_statement: String,
    pub non_goals: Vec<String>,
    pub border_warnings: Vec<String>,
    pub module_tasks: Vec<AgentModuleTask>,
    /// Locked morphological dimension -> option commitments.
    #[serde(default)]
    pub morphology_commitments: BTreeMap<String, String>,
    pub research_spikes: Vec<SpikeTask>,
}

pub fn compile_agent_bundle(graph: &ProspectGraph) -> AgentExecutionBundle {
    let mut module_tasks = Vec::new();
    let mut spikes = Vec::new();

    for module in &graph.modules {
        let mut locked = BTreeMap::new();
        let mut vetoes = Vec::new();
        for dec in &module.decisions {
            if dec.status == DecisionStatus::Locked
                && let Some(sel) = &dec.selected
            {
                locked.insert(dec.title.clone(), sel.clone());
            }
            if let Some(veto) = &dec.veto_condition {
                vetoes.push(veto.clone());
            }
            if dec.status == DecisionStatus::DeferredToSpike {
                spikes.push(SpikeTask {
                    source_id: dec.id.clone(),
                    question: format!("Resolve deferred decision: {}", dec.title),
                    blocking_modules: vec![module.id.clone()],
                });
            }
        }

        let seam_contracts = graph
            .seams
            .iter()
            .filter(|s| s.source_module_id == module.id || s.target_module_id == module.id)
            .map(|s| {
                format!(
                    "[{} <-> {}] {}",
                    s.source_module_id, s.target_module_id, s.interface_contract
                )
            })
            .collect();

        let acceptance_scenarios: Vec<ScenarioTest> = graph
            .scenarios
            .iter()
            .filter(|sc| sc.module_id.as_deref().is_none_or(|m| m == module.id))
            .cloned()
            .collect();

        for sc in &acceptance_scenarios {
            if sc.is_veto_invariant {
                vetoes.push(format!(
                    "Scenario '{}': {} => {}",
                    sc.id, sc.stimulus, sc.expected_outcome
                ));
            }
        }

        let resource_allocations = module
            .resource_draws
            .iter()
            .map(|(k, v)| (k.clone(), (v.lower, v.upper, v.unit.clone())))
            .collect();

        module_tasks.push(AgentModuleTask {
            module_id: module.id.clone(),
            module_name: module.name.clone(),
            purpose: module.purpose.clone(),
            aggregate_interface_contract: module.aggregate_summary.clone(),
            locked_decisions: locked,
            neighbor_seam_contracts: seam_contracts,
            veto_invariants: vetoes,
            resource_allocations,
            acceptance_scenarios,
        });
    }

    for resp in &graph.probe_history {
        if resp.choice == ExpandedChoice::DeferToSpike
            && let Some(q) = &resp.spike_question
        {
            spikes.push(SpikeTask {
                source_id: resp.probe_id.clone(),
                question: q.clone(),
                blocking_modules: resp.target_node_ids.clone(),
            });
        }
    }

    AgentExecutionBundle {
        workspace_id: graph.id.clone(),
        title: graph.title.clone(),
        domain_id: graph.domain_id.clone(),
        vision_statement: graph.vision_statement.clone(),
        non_goals: graph.non_goals.clone(),
        border_warnings: graph.check_resource_borders(),
        module_tasks,
        morphology_commitments: graph.morphology_commitments.locked.clone(),
        research_spikes: spikes,
    }
}

pub fn compile_human_report(graph: &ProspectGraph) -> String {
    let mut lines = vec![
        format!("# {}", graph.title),
        String::new(),
        format!("- **Domain:** `{}` | **Phase:** `{:?}`", graph.domain_id, graph.phase),
    ];

    if !graph.vision_statement.is_empty() {
        lines.push(String::new());
        lines.push("## Vision & Governing Intent".to_string());
        lines.push(String::new());
        lines.push(graph.vision_statement.clone());
    }

    if !graph.non_goals.is_empty() {
        lines.push(String::new());
        lines.push("## Explicit Non-Goals".to_string());
        lines.push(String::new());
        for ng in &graph.non_goals {
            lines.push(format!("- {ng}"));
        }
    }

    let warnings = graph.check_resource_borders();
    if !graph.resource_borders.is_empty() {
        lines.push(String::new());
        lines.push("## Global Resource Borders".to_string());
        lines.push(String::new());
        for b in &graph.resource_borders {
            let kind = if b.hard_limit { "Hard Cap" } else { "Elastic Target" };
            lines.push(format!("- **{}:** <= {} {} (*{}*)", b.label, b.ceiling, b.unit, kind));
        }
        for w in warnings {
            lines.push(format!("  - WARNING: {w}"));
        }
    }

    if let Some(morph) = &graph.morphology {
        // Honour locks + n-ary eliminations: locked/eliminated options must
        // not be reported as viable (they are commitments, not possibilities).
        let feas = morph.propagate_with(
            &graph.morphology_commitments.locked,
            false,
            &graph.morphology_commitments.nogoods,
        );
        lines.push(String::new());
        lines.push("## Morphological Solution Space (Feasibility-First CCA)".to_string());
        lines.push(String::new());
        let surviving_txt = if feas.count_capped {
            "not enumerated (bounded; field too large to census)".to_string()
        } else {
            feas.surviving_count.to_string()
        };
        lines.push(format!(
            "- **Surviving Feasible Configurations:** {} / {}",
            surviving_txt, feas.total_formal_configurations
        ));
        for dim in &morph.dimensions {
            let viable = feas.brave_viable_options.get(&dim.id).map(|v| v.join(", ")).unwrap_or_default();
            let forced = feas.cautious_forced_options.get(&dim.id).filter(|v| !v.is_empty());
            let locked = graph.morphology_commitments.locked.get(&dim.id);
            lines.push(format!(
                "- **{}** (`{}`): viable [{}]{}{}",
                dim.label,
                dim.id,
                viable,
                forced.map_or(String::new(), |f| format!(" FORCED [{}]", f.join(", "))),
                locked.map_or(String::new(), |o| format!(" locked={}={}", dim.id, o)),
            ));
        }
    }

    if !graph.modules.is_empty() {
        lines.push(String::new());
        lines.push("## Simonian Sub-Assemblies (Modules)".to_string());
        lines.push(String::new());
        for module in &graph.modules {
            lines.push(format!("### {} (`{}`)", module.name, module.id));
            lines.push(format!("*{}*", module.purpose));
            if !module.aggregate_summary.is_empty() {
                lines.push(format!("- **Interface Summary:** {}", module.aggregate_summary));
            }
            for dec in &module.decisions {
                let sel = dec.selected.as_deref().unwrap_or("UNRESOLVED");
                lines.push(format!("- **Decision [{:?}] {}:** `{sel}`", dec.status, dec.title));
            }
            for arg in &module.arguments {
                lines.push(format!("- **Assertion:** {}", arg.claim));
                if !arg.warrant.is_empty() {
                    lines.push(format!("  - *Warrant:* {}", arg.warrant));
                }
                for u in &arg.undercutters {
                    lines.push(format!("  - *Undercutter / Backup Check:* {u}"));
                }
            }
            lines.push(String::new());
        }
    }

    if !graph.scenarios.is_empty() {
        lines.push("## Scenario Acceptance Tests".to_string());
        lines.push(String::new());
        for sc in &graph.scenarios {
            let tag = if sc.is_veto_invariant { " [VETO INVARIANT]" } else { "" };
            lines.push(format!(
                "- **`{}`{tag}:** When *{}* -> **{}**",
                sc.id, sc.stimulus, sc.expected_outcome
            ));
        }
    }

    lines.join("\n").trim().to_string() + "\n"
}
