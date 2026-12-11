//! Declarative Domain Pack loader (`domains/*.toml`).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainBorderSeed {
    pub id: String,
    pub label: String,
    pub unit: String,
    #[serde(default = "default_true")]
    pub hard_limit: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainDimensionSeed {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainPack {
    pub id: String,
    pub name: String,
    pub summary: String,
    #[serde(default)]
    pub local_only_default: bool,
    #[serde(default)]
    pub framing: BTreeMap<String, String>,
    #[serde(default)]
    pub default_borders: Vec<DomainBorderSeed>,
    #[serde(default)]
    pub morphological_seed_dimensions: Vec<DomainDimensionSeed>,
    /// Optional short, neutral, solution-free domain topic prompts
    /// (3-5 items naming topics to cover, never answers/solutions):
    /// unaddressed items surface in the five-line Solver Brief so small
    /// models only confirm/probe them.
    #[serde(default)]
    pub crux_checklist: Vec<String>,
    #[serde(default)]
    pub scouts: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub compilers: BTreeMap<String, String>,
}

/// General fallback crux checklist for domains without a pack-specific
/// `crux_checklist` (or no pack at all). Short, neutral, solution-free
/// topic prompts only — they name topics to cover, never answers.
pub const GENERAL_CRUX_CHECKLIST: [&str; 4] = [
    "Non-negotiable constraints & dealbreakers",
    "Time, budget & equipment limits",
    "Unspoken failure modes & assumptions",
    "Distinct viable approaches",
];

/// Effective checklist for a pack: its own `crux_checklist` when non-empty,
/// otherwise the general fallback. `None` pack also yields the fallback.
pub fn effective_crux_checklist(pack: Option<&DomainPack>) -> Vec<String> {
    match pack {
        Some(p) if !p.crux_checklist.is_empty() => p.crux_checklist.clone(),
        _ => GENERAL_CRUX_CHECKLIST.iter().map(|s| s.to_string()).collect(),
    }
}

pub fn parse_domain_pack(content: &str) -> Result<DomainPack, String> {
    toml::from_str(content).map_err(|e| format!("Failed parsing domain pack: {e}"))
}

pub fn load_domain_packs(domains_dir: &Path) -> Result<BTreeMap<String, DomainPack>, String> {
    let mut packs = BTreeMap::new();
    if !domains_dir.exists() {
        return Ok(packs);
    }
    let entries = fs::read_dir(domains_dir).map_err(|e| e.to_string())?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("toml") {
            let content = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let pack: DomainPack = toml::from_str(&content)
                .map_err(|e| format!("Failed parsing {}: {e}", path.display()))?;
            packs.insert(pack.id.clone(), pack);
        }
    }
    Ok(packs)
}
