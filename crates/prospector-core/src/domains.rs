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
    #[serde(default)]
    pub scouts: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub compilers: BTreeMap<String, String>,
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
