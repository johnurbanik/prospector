//! Phase 2.2 hierarchical Personal Brain (`~/.prospector/brain/`).
//!
//! Ancestor-only scoped memory: resolving `side-projects/hardware`
//! loads `root` -> `side-projects` -> `side-projects/hardware` and
//! never sibling branches (`life/food-dinner`, `work/engineering`).
//! Mining never writes here directly; candidates stage in `inbox.toml`
//! until a human approves them (see [`BrainStore::inbox_approve`]).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Kind of a memory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    #[default]
    SoftPrior,
    HardVeto,
    Capability,
    DefaultBorder,
    CalibrationPrior,
    InteractionStyle,
}

impl MemoryKind {
    pub fn slug(self) -> &'static str {
        match self {
            Self::SoftPrior => "soft_prior",
            Self::HardVeto => "hard_veto",
            Self::Capability => "capability",
            Self::DefaultBorder => "default_border",
            Self::CalibrationPrior => "calibration_prior",
            Self::InteractionStyle => "interaction_style",
        }
    }

    pub fn as_str(self) -> &'static str {
        self.slug()
    }

    /// Parse CLI/LLM spellings (`soft-prior`, `veto`, `border`, `style`, ...).
    pub fn parse(raw: &str) -> Result<Self, String> {
        let key = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        match key.as_str() {
            "soft_prior" | "softprior" | "prior" | "soft" => Ok(Self::SoftPrior),
            "hard_veto" | "hardveto" | "veto" | "hard" => Ok(Self::HardVeto),
            "capability" | "capabilities" => Ok(Self::Capability),
            "default_border" | "border" | "defaultborder" => Ok(Self::DefaultBorder),
            "calibration_prior" | "calibrationprior" | "calibration" => Ok(Self::CalibrationPrior),
            "interaction_style" | "interactionstyle" | "style" => Ok(Self::InteractionStyle),
            other => Err(format!(
                "unknown memory kind '{other}' (expected soft_prior|hard_veto|capability|default_border|calibration_prior|interaction_style)"
            )),
        }
    }
}

impl std::fmt::Display for MemoryKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.slug())
    }
}

/// How a memory entry was learned. Mined entries must stay in the
/// triage inbox until explicitly approved into the Brain.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryProvenance {
    #[default]
    Stated,
    Revealed,
    Mined { source: String },
}

impl MemoryProvenance {
    pub fn label(&self) -> String {
        match self {
            Self::Stated => "stated".to_string(),
            Self::Revealed => "revealed".to_string(),
            Self::Mined { source } => format!("mined:{source}"),
        }
    }
    pub fn source(&self) -> Option<&str> {
        match self {
            Self::Mined { source } => Some(source),
            _ => None,
        }
    }
    pub fn is_mined(&self) -> bool {
        matches!(self, Self::Mined { .. })
    }
}

/// Optional numeric border hint carried by a memory (e.g. BOM <= $50).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BorderHint {
    #[serde(default)]
    pub border_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<f64>,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub hard_limit: bool,
}

impl BorderHint {
    pub fn new(border_id: impl Into<String>, ceiling: f64, unit: impl Into<String>) -> Self {
        Self { border_id: border_id.into(), label: String::new(), ceiling: Some(ceiling), unit: unit.into(), hard_limit: false }
    }
    pub fn describe(&self) -> String {
        let name = if !self.label.trim().is_empty() { self.label.trim() } else { self.border_id.trim() };
        match self.ceiling {
            Some(c) if !self.unit.trim().is_empty() => format!("{name} <= {c} {}", self.unit.trim()),
            Some(c) => format!("{name} <= {c}"),
            None if !name.is_empty() => name.to_string(),
            None => self.unit.trim().to_string(),
        }
    }
}

fn default_active() -> bool { true }
fn default_scope() -> String { "root".to_string() }

/// One personal-memory entry in a scope file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryEntry {
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_scope")]
    pub scope: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub kind: MemoryKind,
    #[serde(default)]
    pub provenance: MemoryProvenance,
    #[serde(default = "default_active")]
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_hint: Option<BorderHint>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default)]
    pub updated_at: String,
}

impl Default for MemoryEntry {
    fn default() -> Self {
        Self { id: String::new(), scope: default_scope(), text: String::new(), kind: MemoryKind::default(), provenance: MemoryProvenance::default(), active: true, border_hint: None, notes: String::new(), updated_at: String::new() }
    }
}

impl MemoryEntry {
    pub fn new(scope: impl Into<String>, text: impl Into<String>, kind: MemoryKind) -> Self {
        Self { scope: scope.into(), text: text.into(), kind, ..Self::default() }
    }
    pub fn with_id(mut self, id: impl Into<String>) -> Self { self.id = id.into(); self }
    pub fn with_provenance(mut self, provenance: MemoryProvenance) -> Self { self.provenance = provenance; self }
    pub fn with_notes(mut self, notes: impl Into<String>) -> Self { self.notes = notes.into(); self }
    pub fn with_border_hint(mut self, hint: BorderHint) -> Self { self.border_hint = Some(hint); self }
    pub fn with_updated_at(mut self, updated_at: impl Into<String>) -> Self { self.updated_at = updated_at.into(); self }
    pub fn inactive(mut self) -> Self { self.active = false; self }
}

/// On-disk contents of one scope node (`root.toml`, `life/food-dinner.toml`, ...).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ScopeFile {
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub entries: Vec<MemoryEntry>,
}

/// Human Triage Inbox: mined candidates awaiting explicit approval.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TriageInbox {
    #[serde(default)]
    pub candidates: Vec<MemoryEntry>,
}

/// Visible Turn-0 chip for an active memory in a session. Ignoring a
/// chip is session-only and never deletes the Brain entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryChip {
    pub memory_id: String,
    pub scope: String,
    pub text: String,
    #[serde(default)]
    pub kind: MemoryKind,
    #[serde(default)]
    pub label: String,
}

/// Patch for [`BrainStore::edit`]; `Some` fields replace stored values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemoryPatch {
    pub text: Option<String>,
    pub kind: Option<MemoryKind>,
    pub active: Option<bool>,
    pub notes: Option<String>,
    pub border_hint: Option<Option<BorderHint>>,
    pub updated_at: Option<String>,
}

/// Validate and normalise a scope path. Rejects traversal (`..`), absolute
/// paths, backslashes, drive letters, empty segments and invalid chars,
/// so a scope can never escape the brain directory on any OS.
/// Empty input normalises to `root`; case is folded to lowercase.
pub fn validate_scope(scope: &str) -> Result<String, String> {
    let trimmed = scope.trim();
    if trimmed.is_empty() { return Ok("root".to_string()); }
    if trimmed.contains('\\') {
        return Err(format!("invalid scope '{scope}': backslashes are not allowed (use '/' separators)"));
    }
    if trimmed.contains(':') || trimmed.contains('\0') {
        return Err(format!("invalid scope '{scope}': ':' and NUL are not allowed"));
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(format!("invalid scope '{scope}': absolute paths are not allowed"));
    }
    if trimmed.len() > 256 {
        return Err(format!("invalid scope '{scope}': too long (max 256 chars)"));
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.len() > 16 {
        return Err(format!("invalid scope '{scope}': too deep (max 16 segments)"));
    }
    if parts.len() > 1 && parts[0].eq_ignore_ascii_case("root") {
        return Err(format!("invalid scope '{scope}': 'root/...' sub-scopes are not allowed (only bare 'root' is valid for the root scope)"));
    }
    for part in &parts {
        let lower_part = part.to_ascii_lowercase();
        if lower_part == "inbox" || lower_part == "_scope" {
            return Err(format!("invalid scope '{scope}': '{lower_part}' is a reserved scope name"));
        }
        if part.is_empty() || *part == "." || *part == ".." {
            return Err(format!("invalid scope '{scope}': empty, '.' and '..' segments are not allowed"));
        }
        if part.len() > 64 {
            return Err(format!("invalid scope segment '{part}': too long (max 64 chars)"));
        }
        let mut chars = part.chars();
        let first = chars.next().unwrap_or_default();
        if !first.is_ascii_alphanumeric() {
            return Err(format!("invalid scope segment '{part}': must start with a letter or digit"));
        }
        if !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
            return Err(format!("invalid scope segment '{part}': only letters, digits, '-', '_' and '.' are allowed"));
        }
        if part.contains("..") || part.ends_with('.') {
            return Err(format!("invalid scope segment '{part}': '..' and trailing '.' are not allowed"));
        }
        let upper = part.to_ascii_uppercase();
        let stem = upper.split('.').next().unwrap_or_default();
        if matches!(stem, "CON" | "PRN" | "AUX" | "NUL") || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem[3..].chars().all(|c| c.is_ascii_digit())) {
            return Err(format!("invalid scope segment '{part}': Windows reserved device names are not allowed (with or without extensions)"));
        }
    }
    Ok(parts.iter().map(|p| p.to_ascii_lowercase()).collect::<Vec<_>>().join("/"))
}

/// Alias for [`validate_scope`] (normalises case and empty -> `root`).
pub fn normalize_scope(scope: &str) -> Result<String, String> { validate_scope(scope) }

pub fn is_valid_scope(scope: &str) -> bool { validate_scope(scope).is_ok() }

/// Strict ancestor chain for a scope: `side-projects/hardware` ->
/// `[root, side-projects, side-projects/hardware]`. No siblings, ever.
pub fn ancestor_scopes(scope: &str) -> Result<Vec<String>, String> {
    let normalized = validate_scope(scope)?;
    if normalized == "root" { return Ok(vec!["root".to_string()]); }
    let mut raw_parts: Vec<String> = normalized.split('/').map(str::to_string).collect();
    if raw_parts.first().map(|s| s.as_str()) == Some("root") && raw_parts.len() > 1 {
        raw_parts.remove(0);
    }
    let mut chain = vec!["root".to_string()];
    let mut cur = String::new();
    for part in raw_parts {
        cur = if cur.is_empty() { part } else { format!("{cur}/{part}") };
        chain.push(cur.clone());
    }
    Ok(chain)
}

/// Relative file for a validated scope: `root`->`root.toml`,
/// `a/b`->`a/b.toml`.
pub fn scope_relative_path(scope: &str) -> Result<PathBuf, String> {
    let normalized = validate_scope(scope)?;
    let chain_parts: Vec<String> = if normalized == "root" {
        vec!["root".to_string()]
    } else {
        let mut parts: Vec<String> = normalized.split('/').map(str::to_string).collect();
        if parts.first().map(|s| s.as_str()) == Some("root") && parts.len() > 1 { parts.remove(0); }
        parts
    };
    let mut path = PathBuf::new();
    for (i, part) in chain_parts.iter().enumerate() {
        if i + 1 == chain_parts.len() { path.push(format!("{part}.toml")); } else { path.push(part); }
    }
    Ok(path)
}

fn scope_from_relative_path(rel: &Path) -> Option<String> {
    let file = rel.file_name()?.to_str()?.to_string();
    let stem = file.strip_suffix(".toml")?;
    let mut parts: Vec<String> = Vec::new();
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            if let std::path::Component::Normal(os) = comp {
                parts.push(os.to_string_lossy().into_owned());
            } else { return None; }
        }
    }
    if stem != "_scope" { parts.push(stem.to_string()); }
    if parts.is_empty() { parts.push("root".to_string()); }
    let joined = parts.join("/");
    validate_scope(&joined).ok()
}

fn slugify_local(raw: &str) -> String {
    let mut out = String::new();
    let mut last_us = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() { out.push(ch.to_ascii_lowercase()); last_us = false; }
        else if !last_us { out.push('_'); last_us = true; }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() { "memory".to_string() } else { trimmed.to_string() }
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 128 {
        return Err(format!("invalid memory id '{id}': must be 1-128 chars"));
    }
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
        return Err(format!("invalid memory id '{id}': only letters, digits, '-', '_' and '.' are allowed"));
    }
    Ok(())
}

fn one_line(s: &str) -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") }
fn truncate_chars(s: &str, max: usize) -> String {
    let flat = one_line(s);
    if flat.chars().count() <= max { flat } else { format!("{}…", flat.chars().take(max.saturating_sub(1)).collect::<String>()) }
}

/// Current time as `YYYY-MM-DDTHH:MM:SSZ` without any date crate.
pub fn now_iso8601() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (hour, minute, second) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Default brain directory for a person: `~/.prospector/brain/<person>`.
/// Falls back to `.prospector/brain/<person>` when no home dir is found.
pub fn default_brain_dir(person: Option<&str>) -> PathBuf {
    let person_slug = person.map(slugify_local).filter(|s| !s.is_empty()).unwrap_or_else(|| "default".to_string());
    let home = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()));
    match home {
        Some(h) => PathBuf::from(h).join(".prospector").join("brain").join(person_slug),
        None => PathBuf::from(".prospector").join("brain").join(person_slug),
    }
}

fn entry_line(e: &MemoryEntry) -> String {
    let mut line = format!("- [{}] ({}) {}", e.scope, e.kind.slug(), truncate_chars(&e.text, 240));
    if let Some(hint) = &e.border_hint {
        let desc = hint.describe();
        if !desc.trim().is_empty() { let _ = write!(line, " [border: {desc}]"); }
    }
    if !e.id.trim().is_empty() { let _ = write!(line, " [id={}]", e.id); }
    line
}

/// Visible chips for the active (and only active) entries.
pub fn chips_from_entries(entries: &[MemoryEntry]) -> Vec<MemoryChip> {
    entries.iter().filter(|e| e.active).map(|e| MemoryChip {
        memory_id: e.id.clone(),
        scope: e.scope.clone(),
        text: e.text.clone(),
        kind: e.kind,
        label: format!("Using {} prior: {}", e.scope, truncate_chars(&e.text, 90)),
    }).collect()
}

/// Alias kept for call-site readability.
pub fn memory_chips_from_entries(entries: &[MemoryEntry]) -> Vec<MemoryChip> { chips_from_entries(entries) }

fn priors_block(lines: Vec<String>) -> String {
    if lines.is_empty() { return String::new(); }
    let mut out = String::from("PERSONAL BRAIN PRIORS (ancestor-resolved; soft priors seed defaults but never silently lock a decision; hard vetoes are constraints to transcribe into structured fields; the user may ignore any chip for this session):\n");
    for line in lines { out.push_str(&line); out.push('\n'); }
    out.trim_end().to_string()
}

/// Compact Turn-0 prompt block for active entries (empty when none).
pub fn format_priors_for_turn0(entries: &[MemoryEntry]) -> String {
    let lines: Vec<String> = entries.iter().filter(|e| e.active).map(entry_line).collect();
    priors_block(lines)
}

/// Same block rendered from already-built chips.
pub fn format_chips_for_turn0(chips: &[MemoryChip]) -> String {
    let lines: Vec<String> = chips.iter().map(|c| {
        let mut line = format!("- [{}] ({}) {}", c.scope, c.kind.slug(), truncate_chars(&c.text, 240));
        if !c.memory_id.trim().is_empty() { let _ = write!(line, " [id={}]", c.memory_id); }
        line
    }).collect();
    priors_block(lines)
}

/// Convenience returning both the Turn-0 block and its chip list.
pub fn format_priors_for_turn0_with_chips(entries: &[MemoryEntry]) -> (String, Vec<MemoryChip>) {
    (format_priors_for_turn0(entries), chips_from_entries(entries))
}

impl BrainStore {
    /// Associated convenience: Turn-0 prompt block + MemoryChip list
    /// for `entries` (see [`format_priors_for_turn0_with_chips`]).
    pub fn format_priors_for_turn0(entries: &[MemoryEntry]) -> (String, Vec<MemoryChip>) {
        format_priors_for_turn0_with_chips(entries)
    }
}

/// Store rooted at one brain directory (a person's tree, or a temp
/// dir in tests). All writes go through validated scope paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrainStore {
    root: PathBuf,
}

impl BrainStore {
    pub fn new(root: impl Into<PathBuf>) -> Self { Self { root: root.into() } }
    pub fn with_root(root: impl Into<PathBuf>) -> Self { Self::new(root) }
    pub fn root(&self) -> &Path { &self.root }
    pub fn path(&self) -> &Path { &self.root }

    pub fn inbox_path(&self) -> PathBuf { self.root.join("inbox.toml") }

    pub fn scope_file_path(&self, scope: &str) -> Result<PathBuf, String> {
        Ok(self.root.join(scope_relative_path(scope)?))
    }

    /// `_scope.toml` fallback used by the doc layout
    /// (`side-projects/_scope.toml` for scope `side-projects`).
    fn alt_scope_path(&self, normalized: &str) -> PathBuf {
        if normalized == "root" { return self.root.join("_scope.toml"); }
        let parts: Vec<String> = normalized.split('/').map(str::to_string).collect();
        let mut p = self.root.clone();
        for part in &parts { p.push(part); }
        p.push("_scope.toml");
        p
    }

    fn ensure_root(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.root).map_err(|e| format!("creating brain dir '{}': {e}", self.root.display()))
    }

    /// Load the actual on-disk file for a scope: primary path first,
    /// then the `_scope.toml` layout. Missing file -> empty ScopeFile.
    fn load_scope_at(&self, scope: &str) -> Result<(ScopeFile, PathBuf), String> {
        let normalized = validate_scope(scope)?;
        let primary = self.scope_file_path(&normalized)?;
        let alt = self.alt_scope_path(&normalized);
        let (path, _is_alt) = if primary.is_file() { (primary.clone(), false) } else if alt.is_file() { (alt, true) } else { (primary.clone(), false) };
        if !path.is_file() {
            return Ok((ScopeFile { scope: normalized, entries: vec![] }, path));
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("reading scope file '{}': {e}", path.display()))?;
        let mut file: ScopeFile = if text.trim().is_empty() { ScopeFile::default() } else { toml::from_str(&text).map_err(|e| format!("parsing scope file '{}': {e}", path.display()))? };
        file.scope = normalized.clone();
        for entry in &mut file.entries {
            if entry.scope.trim().is_empty() || validate_scope(&entry.scope).map(|s| s != normalized).unwrap_or(true) {
                entry.scope = normalized.clone();
            } else {
                entry.scope = validate_scope(&entry.scope).unwrap_or_else(|_| normalized.clone());
            }
        }
        Ok((file, path))
    }

    pub fn load_scope(&self, scope: &str) -> Result<ScopeFile, String> {
        Ok(self.load_scope_at(scope)?.0)
    }

    fn save_scope_at(&self, path: &Path, file: &ScopeFile) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("creating brain scope dir '{}': {e}", parent.display()))?;
        }
        let text = toml::to_string_pretty(file).map_err(|e| format!("serialising scope file: {e}"))?;
        std::fs::write(path, text).map_err(|e| format!("writing scope file '{}': {e}", path.display()))
    }

    pub fn save_scope(&self, file: &ScopeFile) -> Result<(), String> {
        let path = self.scope_file_path(&file.scope)?;
        self.save_scope_at(&path, file)
    }

    /// Discover scope files on disk (primary layout wins over `_scope.toml`).
    fn discover_scope_files(&self) -> BTreeMap<String, PathBuf> {
        let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
        if !self.root.is_dir() { return found; }
        let mut stack = vec![self.root.clone()];
        let mut paths: Vec<PathBuf> = Vec::new();
        while let Some(dir) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else { continue };
            for entry in read.flatten() {
                // DirEntry::file_type does not follow symlinks: symlinked
                // dirs/files are skipped so symlink cycles cannot loop.
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() { continue; }
                let path = entry.path();
                if ft.is_dir() { stack.push(path); }
                else if ft.is_file() && path.extension().and_then(|e| e.to_str()) == Some("toml") { paths.push(path); }
            }
        }
        paths.sort();
        for path in paths {
            let Ok(rel) = path.strip_prefix(&self.root) else { continue };
            if rel == Path::new("inbox.toml") { continue; }
            let Some(scope) = scope_from_relative_path(rel) else { continue };
            let primary = self.scope_file_path(&scope).unwrap_or_default();
            match found.get(&scope) {
                None => { found.insert(scope, path); }
                Some(existing) => {
                    if *existing != primary && path == primary { found.insert(scope, path); }
                }
            }
        }
        found
    }

    fn load_discovered(&self, scope: &str, path: &Path) -> Result<ScopeFile, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("reading scope file '{}': {e}", path.display()))?;
        let mut file: ScopeFile = if text.trim().is_empty() { ScopeFile::default() } else { toml::from_str(&text).map_err(|e| format!("parsing scope file '{}': {e}", path.display()))? };
        file.scope = scope.to_string();
        for entry in &mut file.entries {
            entry.scope = scope.to_string();
        }
        Ok(file)
    }

    /// List entries. `Some(scope)` filters to exactly that scope node;
    /// `None` lists every scope (root first, then alphabetical).
    pub fn list(&self, scope_filter: Option<&str>) -> Result<Vec<MemoryEntry>, String> {
        if let Some(scope) = scope_filter {
            let normalized = validate_scope(scope)?;
            let file = self.load_scope(&normalized)?;
            return Ok(file.entries.into_iter().filter(|e| validate_scope(&e.scope).ok().as_deref() == Some(normalized.as_str())).collect());
        }
        self.list_all()
    }

    pub fn list_all(&self) -> Result<Vec<MemoryEntry>, String> {
        let mut out = Vec::new();
        for (scope, path) in self.discover_scope_files() {
            // Corrupt/unparseable scope files are a hard error: silently
            // skipping them could hide entries (and duplicate-id risks).
            let file = self.load_discovered(&scope, &path)?;
            out.extend(file.entries);
        }
        // Root first regardless of map ordering details.
        out.sort_by(|a, b| {
            let rank = |s: &str| if s == "root" { 0 } else { 1 };
            rank(&a.scope).cmp(&rank(&b.scope)).then_with(|| a.scope.cmp(&b.scope))
        });
        Ok(out)
    }

    /// Ancestor-only resolution: active entries from
    /// root -> ... -> scope, in that order. Sibling branches never load.
    pub fn resolve_ancestors(&self, scope: &str) -> Result<Vec<MemoryEntry>, String> {
        let chain = ancestor_scopes(scope)?;
        let mut out = Vec::new();
        for ancestor in &chain {
            let file = self.load_scope(ancestor)?;
            for entry in file.entries {
                if entry.active { out.push(entry); }
            }
        }
        Ok(out)
    }

    /// Short alias for [`Self::resolve_ancestors`].
    pub fn resolve(&self, scope: &str) -> Result<Vec<MemoryEntry>, String> { self.resolve_ancestors(scope) }

    pub fn find(&self, id: &str) -> Result<Option<MemoryEntry>, String> {
        Ok(self.list_all()?.into_iter().find(|e| e.id == id))
    }

    fn locate(&self, id: &str) -> Result<Option<(String, PathBuf, ScopeFile, usize)>, String> {
        for (scope, path) in self.discover_scope_files() {
            let file = self.load_discovered(&scope, &path)?;
            if let Some(idx) = file.entries.iter().position(|e| e.id == id) {
                return Ok(Some((scope, path, file, idx)));
            }
        }
        Ok(None)
    }

    fn unique_id(&self, base_raw: &str, extra_taken: &[String]) -> Result<String, String> {
        let mut base = slugify_local(base_raw);
        if base.chars().count() > 48 { base = base.chars().take(48).collect::<String>().trim_matches('_').to_string(); }
        if base.is_empty() { base = "memory".to_string(); }
        let taken: Vec<String> = self.list_all()?.into_iter().map(|e| e.id).collect();
        let is_free = |cand: &str| !taken.iter().any(|t| t == cand) && !extra_taken.iter().any(|t| t == cand);
        if validate_id(&base).is_ok() && is_free(&base) { return Ok(base); }
        for n in 2..10000 {
            let cand = format!("{base}-{n}");
            if is_free(&cand) { return Ok(cand); }
        }
        Ok(format!("{base}-{}", now_iso8601().replace(['-', ':', 'T', 'Z'], "")))
    }

    /// Add an entry to its scope file. Empty ids are generated;
    /// a duplicate explicit id anywhere in the Brain is an error.
    pub fn add(&self, mut entry: MemoryEntry) -> Result<MemoryEntry, String> {
        entry.scope = validate_scope(&entry.scope)?;
        if entry.text.trim().is_empty() { return Err("memory text must not be empty".to_string()); }
        entry.text = entry.text.trim().to_string();
        if entry.id.trim().is_empty() {
            entry.id = self.unique_id(&entry.text, &[])?;
        } else {
            validate_id(entry.id.trim())?;
            entry.id = entry.id.trim().to_string();
            if self.find(&entry.id)?.is_some() {
                return Err(format!("duplicate memory id '{}' already exists in the Brain", entry.id));
            }
        }
        if entry.updated_at.trim().is_empty() { entry.updated_at = now_iso8601(); }
        self.ensure_root()?;
        let (mut file, path) = self.load_scope_at(&entry.scope)?;
        if file.entries.iter().any(|e| e.id == entry.id) {
            return Err(format!("duplicate memory id '{}' already exists in scope '{}'", entry.id, entry.scope));
        }
        file.scope = entry.scope.clone();
        file.entries.push(entry.clone());
        self.save_scope_at(&path, &file)?;
        Ok(entry)
    }

    /// Patch one entry by id (found across all scopes).
    pub fn edit(&self, id: &str, patch: MemoryPatch) -> Result<MemoryEntry, String> {
        let Some((scope, path, mut file, idx)) = self.locate(id)? else {
            return Err(format!("memory id '{id}' not found in the Brain"));
        };
        let entry = &mut file.entries[idx];
        if let Some(text) = patch.text {
            if text.trim().is_empty() { return Err("memory text must not be empty".to_string()); }
            entry.text = text.trim().to_string();
        }
        if let Some(kind) = patch.kind { entry.kind = kind; }
        if let Some(active) = patch.active { entry.active = active; }
        if let Some(notes) = patch.notes { entry.notes = notes; }
        if let Some(hint) = patch.border_hint { entry.border_hint = hint; }
        entry.updated_at = patch.updated_at.unwrap_or_else(now_iso8601);
        entry.scope = scope;
        let updated = entry.clone();
        self.save_scope_at(&path, &file)?;
        Ok(updated)
    }

    /// Move an entry to another scope (drag-to-rescope semantics).
    pub fn move_scope(&self, id: &str, new_scope: &str) -> Result<MemoryEntry, String> {
        let target = validate_scope(new_scope)?;
        let Some((source_scope, source_path, mut source_file, idx)) = self.locate(id)? else {
            return Err(format!("memory id '{id}' not found in the Brain"));
        };
        if source_scope == target {
            return Ok(source_file.entries[idx].clone());
        }
        // Validate the target before mutating anything.
        let (mut target_file, target_path) = self.load_scope_at(&target)?;
        if target_file.entries.iter().any(|e| e.id == id) {
            return Err(format!("memory id '{id}' already exists in scope '{target}'"));
        }
        let mut entry = source_file.entries.remove(idx);
        entry.scope = target.clone();
        entry.updated_at = now_iso8601();
        target_file.scope = target.clone();
        target_file.entries.push(entry.clone());
        self.save_scope_at(&source_path, &source_file)?;
        self.save_scope_at(&target_path, &target_file)?;
        Ok(entry)
    }

    /// Permanently delete an entry from the Brain.
    pub fn forget(&self, id: &str) -> Result<MemoryEntry, String> {
        let Some((_, path, mut file, idx)) = self.locate(id)? else {
            return Err(format!("memory id '{id}' not found in the Brain"));
        };
        let removed = file.entries.remove(idx);
        self.save_scope_at(&path, &file)?;
        Ok(removed)
    }

    pub fn load_inbox(&self) -> Result<TriageInbox, String> {
        let path = self.inbox_path();
        if !path.is_file() { return Ok(TriageInbox::default()); }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("reading inbox '{}': {e}", path.display()))?;
        if text.trim().is_empty() { return Ok(TriageInbox::default()); }
        toml::from_str(&text).map_err(|e| format!("parsing inbox '{}': {e}", path.display()))
    }

    fn save_inbox(&self, inbox: &TriageInbox) -> Result<(), String> {
        self.ensure_root()?;
        let text = toml::to_string_pretty(inbox).map_err(|e| format!("serialising inbox: {e}"))?;
        std::fs::write(self.inbox_path(), text).map_err(|e| format!("writing inbox '{}': {e}", self.inbox_path().display()))
    }

    /// Stage candidates in the triage inbox ONLY. Never writes Brain
    /// scope files. Exact (scope,text,kind) duplicates already staged
    /// are skipped; returned vec is what was actually added.
    pub fn inbox_add(&self, candidates: Vec<MemoryEntry>) -> Result<Vec<MemoryEntry>, String> {
        let mut inbox = self.load_inbox()?;
        let brain_entries = self.list_all()?;
        let input_nonempty = !candidates.is_empty();
        let mut added = Vec::new();
        for mut cand in candidates {
            if cand.text.trim().is_empty() { continue; }
            cand.text = cand.text.trim().to_string();
            // Invalid or missing LLM-emitted scopes are remapped to the
            // narrow `unsorted` scope for human triage -- never silently
            // widened to `root` (which would bleed into every session).
            cand.scope = if cand.scope.trim().is_empty() {
                "unsorted".to_string()
            } else {
                match validate_scope(&cand.scope) {
                    Ok(s) => s,
                    Err(_) => {
                        let original = cand.scope.trim().to_string();
                        let note = format!("original invalid scope '{original}' remapped to unsorted");
                        cand.notes = if cand.notes.trim().is_empty() { note } else { format!("{}; {note}", cand.notes.trim()) };
                        "unsorted".to_string()
                    }
                }
            };
            let same = |e: &MemoryEntry| e.scope == cand.scope && e.kind == cand.kind && one_line(&e.text).eq_ignore_ascii_case(&one_line(&cand.text));
            let dup = inbox.candidates.iter().any(&same) || brain_entries.iter().any(&same);
            if dup { continue; }
            let taken: Vec<String> = inbox.candidates.iter().map(|e| e.id.clone()).collect();
            if cand.id.trim().is_empty() || validate_id(cand.id.trim()).is_err() || taken.iter().any(|t| t == cand.id.trim()) {
                cand.id = self.unique_id(&format!("{} {}", cand.scope, cand.text), &taken)?;
            } else {
                cand.id = cand.id.trim().to_string();
            }
            if cand.updated_at.trim().is_empty() { cand.updated_at = now_iso8601(); }
            inbox.candidates.push(cand.clone());
            added.push(cand);
        }
        if !added.is_empty() || self.inbox_path().is_file() || input_nonempty {
            self.save_inbox(&inbox)?;
        }
        Ok(added)
    }

    pub fn inbox_list(&self) -> Result<Vec<MemoryEntry>, String> {
        Ok(self.load_inbox()?.candidates)
    }

    /// Approve one inbox candidate into the Brain (optionally into an
    /// override scope). The candidate leaves the inbox only on success
    /// of the Brain write validation.
    pub fn inbox_approve(&self, id: &str, target_scope: Option<&str>) -> Result<MemoryEntry, String> {
        let mut inbox = self.load_inbox()?;
        let Some(idx) = inbox.candidates.iter().position(|e| e.id == id) else {
            return Err(format!("inbox candidate '{id}' not found"));
        };
        let mut entry = inbox.candidates[idx].clone();
        let scope = validate_scope(target_scope.unwrap_or(&entry.scope))?;
        if self.find(id)?.is_some() {
            return Err(format!("memory id '{id}' already exists in the Brain; refusing to approve a duplicate"));
        }
        entry.scope = scope.clone();
        entry.active = true;
        entry.updated_at = now_iso8601();
        let (mut file, path) = self.load_scope_at(&scope)?;
        file.scope = scope.clone();
        file.entries.push(entry.clone());
        self.save_scope_at(&path, &file)?;
        inbox.candidates.remove(idx);
        self.save_inbox(&inbox)?;
        Ok(entry)
    }

    /// Reject (delete) one inbox candidate without touching the Brain.
    pub fn inbox_reject(&self, id: &str) -> Result<MemoryEntry, String> {
        let mut inbox = self.load_inbox()?;
        let Some(idx) = inbox.candidates.iter().position(|e| e.id == id) else {
            return Err(format!("inbox candidate '{id}' not found"));
        };
        let removed = inbox.candidates.remove(idx);
        self.save_inbox(&inbox)?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> (BrainStore, PathBuf) {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("prospector_brain_{}_{}_{}", std::process::id(), name, nanos));
        let _ = std::fs::remove_dir_all(&dir);
        (BrainStore::new(dir.clone()), dir)
    }

    fn entry(scope: &str, text: &str, kind: MemoryKind, id: &str) -> MemoryEntry {
        MemoryEntry { id: id.to_string(), scope: scope.to_string(), text: text.to_string(), kind, provenance: MemoryProvenance::Stated, active: true, border_hint: None, notes: String::new(), updated_at: "2026-01-01T00:00:00Z".to_string() }
    }

    fn cleanup(dir: &Path) { let _ = std::fs::remove_dir_all(dir); }

    #[test]
    fn scope_validation_rejects_traversal_and_absolute_paths() {
        for bad in ["../etc", "a/../b", "..", ".", "a/./b", "/abs/path", "a//b", "a\\b", "C:\\windows", "a:b", "a b", "-leading-dash", "_leading", "a/", "/a", "a\0b", "con", "aux", "com1", "lpt9", "life./food", "inbox", "INBOX", "life/inbox", "_scope", "x/_scope", "root/life", "root/evil", "con.txt", "COM1.log", "aux.toml", "nul.md"] {
            assert!(validate_scope(bad).is_err(), "expected reject: {bad:?} -> {:?}", validate_scope(bad));
        }
        assert_eq!(validate_scope("").unwrap(), "root");
        assert_eq!(validate_scope("root").unwrap(), "root");
        assert_eq!(validate_scope("Side-Projects/Hardware").unwrap(), "side-projects/hardware");
        assert_eq!(validate_scope("life/food-dinner").unwrap(), "life/food-dinner");
        assert!(!is_valid_scope("../evil"));
    }

    #[test]
    fn ancestor_scopes_are_strict_chain_only() {
        assert_eq!(ancestor_scopes("root").unwrap(), vec!["root"]);
        assert_eq!(ancestor_scopes("side-projects/hardware").unwrap(), vec!["root", "side-projects", "side-projects/hardware"]);
        assert_eq!(ancestor_scopes("life").unwrap(), vec!["root", "life"]);
        assert_eq!(ancestor_scopes("").unwrap(), vec!["root"]);
    }

    #[test]
    fn resolve_ancestors_never_loads_siblings_and_skips_inactive() {
        let (store, dir) = temp_store("ancestors");
        store.add(entry("root", "prefers concise probes", MemoryKind::InteractionStyle, "root-style")).unwrap();
        store.add(entry("side-projects", "weekend projects only", MemoryKind::SoftPrior, "sp-general")).unwrap();
        store.add(entry("side-projects/hardware", "BOM <= $50", MemoryKind::DefaultBorder, "hw-bom")).unwrap();
        store.add(entry("life/food-dinner", "peanut allergy - never peanut oil", MemoryKind::HardVeto, "food-peanut")).unwrap();
        store.add(entry("work/engineering", "no cloud SaaS lock-in", MemoryKind::HardVeto, "work-saas")).unwrap();
        store.add(MemoryEntry { active: false, ..entry("side-projects/hardware", "stale inactive prior", MemoryKind::SoftPrior, "hw-stale") }).unwrap();
        let resolved = store.resolve_ancestors("side-projects/hardware").unwrap();
        let ids: Vec<&str> = resolved.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["root-style", "sp-general", "hw-bom"], "{resolved:?}");
        assert!(resolved.iter().all(|e| e.active));
        let dinner = store.resolve_ancestors("life/food-dinner").unwrap();
        assert_eq!(dinner.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["root-style", "food-peanut"]);
        cleanup(&dir);
    }

    #[test]
    fn add_edit_move_forget_roundtrip() {
        let (store, dir) = temp_store("crud");
        let added = store.add(entry("life", "weeknight dinners <= 30 min", MemoryKind::DefaultBorder, "dinner-time")).unwrap();
        assert_eq!(added.scope, "life");
        assert!(dir.join("life.toml").is_file(), "scope file written");
        // Duplicate explicit id rejected.
        assert!(store.add(entry("root", "dup", MemoryKind::SoftPrior, "dinner-time")).is_err());
        // Traversal scope rejected and nothing escapes.
        assert!(store.add(entry("../evil", "escape", MemoryKind::SoftPrior, "evil1")).is_err());
        assert!(!dir.parent().unwrap().join("evil.toml").exists());
        // Edit text/kind/active.
        let edited = store.edit("dinner-time", MemoryPatch { text: Some("weeknight dinners <= 25 min".to_string()), kind: Some(MemoryKind::SoftPrior), active: Some(true), updated_at: Some("2026-02-02T00:00:00Z".to_string()), ..MemoryPatch::default() }).unwrap();
        assert_eq!(edited.text, "weeknight dinners <= 25 min");
        assert_eq!(edited.kind, MemoryKind::SoftPrior);
        assert_eq!(edited.updated_at, "2026-02-02T00:00:00Z");
        // Move across branches.
        let moved = store.move_scope("dinner-time", "life/food-dinner").unwrap();
        assert_eq!(moved.scope, "life/food-dinner");
        assert!(store.list(Some("life")).unwrap().is_empty());
        assert_eq!(store.list(Some("life/food-dinner")).unwrap().len(), 1);
        // Move to same scope is a no-op success.
        assert!(store.move_scope("dinner-time", "life/food-dinner").is_ok());
        // Invalid move target rejected, entry stays put.
        assert!(store.move_scope("dinner-time", "../evil").is_err());
        assert_eq!(store.list_all().unwrap().len(), 1);
        // Forget removes permanently.
        let forgotten = store.forget("dinner-time").unwrap();
        assert_eq!(forgotten.id, "dinner-time");
        assert!(store.list_all().unwrap().is_empty());
        assert!(store.forget("dinner-time").is_err());
        assert!(store.edit("dinner-time", MemoryPatch::default()).is_err());
        cleanup(&dir);
    }

    #[test]
    fn generated_ids_and_empty_id_add() {
        let (store, dir) = temp_store("genid");
        let a = store.add(entry("root", "prefers visual buckets over quizzes", MemoryKind::InteractionStyle, "")).unwrap();
        assert!(!a.id.is_empty(), "{a:?}");
        let b = store.add(entry("root", "prefers visual buckets over quizzes", MemoryKind::InteractionStyle, "")).unwrap();
        assert_ne!(a.id, b.id);
        assert!(store.add(entry("root", "   ", MemoryKind::SoftPrior, "blank")).is_err());
        cleanup(&dir);
    }

    #[test]
    fn inbox_staging_never_touches_brain_until_approved() {
        let (store, dir) = temp_store("inbox");
        let cand = MemoryEntry { provenance: MemoryProvenance::Mined { source: "claude:session1.jsonl".to_string() }, ..entry("side-projects/hardware", "owns a 3D printer", MemoryKind::Capability, "mined-printer") };
        let added = store.inbox_add(vec![cand]).unwrap();
        assert_eq!(added.len(), 1);
        assert!(dir.join("inbox.toml").is_file());
        assert!(store.list_all().unwrap().is_empty(), "mining must not auto-mutate the Brain");
        assert!(store.resolve_ancestors("side-projects/hardware").unwrap().is_empty());
        assert_eq!(store.inbox_list().unwrap().len(), 1);
        // Duplicate staging is skipped.
        let dup = MemoryEntry { id: "mined-printer-2".to_string(), ..entry("side-projects/hardware", "owns a 3D printer", MemoryKind::Capability, "mined-printer-2") };
        assert!(store.inbox_add(vec![dup]).unwrap().is_empty());
        // Approve with scope override.
        let approved = store.inbox_approve("mined-printer", Some("work/engineering")).unwrap();
        assert_eq!(approved.scope, "work/engineering");
        assert!(approved.active);
        assert!(store.inbox_list().unwrap().is_empty());
        assert_eq!(store.list(Some("work/engineering")).unwrap().len(), 1);
        // Reject path.
        store.inbox_add(vec![entry("root", "maybe prefer tea", MemoryKind::SoftPrior, "mined-tea")]).unwrap();
        let rejected = store.inbox_reject("mined-tea").unwrap();
        assert_eq!(rejected.id, "mined-tea");
        assert!(store.find("mined-tea").unwrap().is_none());
        assert!(store.inbox_reject("mined-tea").is_err());
        assert!(store.inbox_approve("nope", None).is_err());
        cleanup(&dir);
    }

    #[test]
    fn format_priors_and_chips_only_active() {
        let entries = vec![
            entry("root", "prefers concise probes", MemoryKind::InteractionStyle, "s1"),
            MemoryEntry { active: false, ..entry("root", "inactive thing", MemoryKind::SoftPrior, "s2") },
            entry("side-projects/hardware", "BOM <= $50", MemoryKind::DefaultBorder, "hw1"),
        ];
        let block = format_priors_for_turn0(&entries);
        assert!(block.contains("PERSONAL BRAIN PRIORS"), "{block}");
        assert!(block.contains("concise probes"));
        assert!(block.contains("BOM <= $50"));
        assert!(block.contains("id=hw1"));
        assert!(!block.contains("inactive thing"), "{block}");
        assert!(format_priors_for_turn0(&[]).is_empty());
        let chips = chips_from_entries(&entries);
        assert_eq!(chips.len(), 2);
        assert_eq!(chips[0].memory_id, "s1");
        assert!(chips[0].label.contains("root"));
        let (block2, chips2) = format_priors_for_turn0_with_chips(&entries);
        assert_eq!(block2, block);
        assert_eq!(chips2.len(), 2);
    }

    #[test]
    fn handwritten_toml_and_scope_layout_fallback_load() {
        let (store, dir) = temp_store("handwritten");
        std::fs::create_dir_all(dir.join("side-projects")).unwrap();
        std::fs::write(dir.join("root.toml"), "scope = \"root\"\n[[entries]]\nid = \"hand-root\"\ntext = \"handwritten root prior\"\nkind = \"soft_prior\"\nactive = true\n").unwrap();
        std::fs::write(dir.join("side-projects/_scope.toml"), "[[entries]]\nid = \"hand-sp\"\ntext = \"handwritten side-projects prior\"\nkind = \"soft_prior\"\n").unwrap();
        std::fs::write(dir.join("side-projects/hardware.toml"), "scope = \"side-projects/hardware\"\n[[entries]]\nid = \"hand-hw\"\ntext = \"handwritten hardware prior\"\nkind = \"capability\"\nprovenance = { mined = { source = \"claude:x\" } }\n").unwrap();
        let resolved = store.resolve_ancestors("side-projects/hardware").unwrap();
        assert_eq!(resolved.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["hand-root", "hand-sp", "hand-hw"], "{resolved:?}");
        assert_eq!(resolved[2].provenance, MemoryProvenance::Mined { source: "claude:x".to_string() });
        assert_eq!(resolved[1].scope, "side-projects");
        cleanup(&dir);
    }

    #[test]
    fn reserved_inbox_scope_cannot_overwrite_triage_and_invalid_inbox_scope_goes_unsorted() {
        let (store, dir) = temp_store("inbox-collision");
        store.inbox_add(vec![entry("side-projects/hardware", "owns a 3D printer", MemoryKind::Capability, "cand-1")]).unwrap();
        let inbox_before = std::fs::read_to_string(dir.join("inbox.toml")).unwrap();
        assert!(store.add(entry("inbox", "overwrite the triage queue", MemoryKind::SoftPrior, "evil-inbox")).is_err());
        assert!(store.add(entry("_scope", "overwrite scope fallback", MemoryKind::SoftPrior, "evil-scope")).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("inbox.toml")).unwrap(), inbox_before, "staged candidates must be untouched");
        assert_eq!(store.inbox_list().unwrap().len(), 1);
        // Invalid / missing scopes from an LLM remap to narrow `unsorted`, never `root`.
        let added = store.inbox_add(vec![
            entry("../evil", "traversal scope candidate", MemoryKind::SoftPrior, "cand-bad"),
            entry("", "missing scope candidate", MemoryKind::SoftPrior, "cand-empty"),
            entry("root/evil", "root sub-scope candidate", MemoryKind::SoftPrior, "cand-root-sub"),
        ]).unwrap();
        assert_eq!(added.len(), 3, "{added:?}");
        assert!(added.iter().all(|e| e.scope == "unsorted"), "{added:?}");
        assert!(added.iter().all(|e| e.notes.contains("remapped to unsorted") || e.id == "cand-empty"), "{added:?}");
        let approved = store.inbox_approve("cand-bad", None).unwrap();
        assert_eq!(approved.scope, "unsorted");
        assert!(store.list(Some("root")).unwrap().is_empty(), "invalid scope must not bleed into root");
        assert_eq!(store.list(Some("unsorted")).unwrap().len(), 1);
        cleanup(&dir);
    }

    #[test]
    fn corrupt_toml_scope_files_propagate_errors_everywhere() {
        let (store, dir) = temp_store("corrupt");
        store.add(entry("root", "valid root prior", MemoryKind::SoftPrior, "ok-1")).unwrap();
        std::fs::write(dir.join("life.toml"), "scope = \"life\"\n[[entries]]\nid = [broken\n").unwrap();
        let list_err = store.list_all().unwrap_err();
        assert!(list_err.contains("parsing scope file") && list_err.contains("life.toml"), "{list_err}");
        assert!(store.find("ok-1").is_err(), "find must not silently ignore corrupt files");
        assert!(store.add(entry("work", "new entry", MemoryKind::SoftPrior, "new-1")).is_err(), "add duplicate-id check must propagate corruption");
        assert!(store.add(entry("work", "generated id entry", MemoryKind::SoftPrior, "")).is_err(), "generated-id path must propagate corruption");
        assert!(store.edit("ok-1", MemoryPatch { text: Some("changed".to_string()), ..MemoryPatch::default() }).is_err(), "locate must propagate corruption");
        assert!(store.inbox_add(vec![entry("root", "staged", MemoryKind::SoftPrior, "cand-x")]).is_err(), "inbox dedupe vs corrupt brain must propagate");
        cleanup(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cycles_in_brain_walk_are_skipped() {
        let (store, dir) = temp_store("symlink");
        store.add(entry("root", "real root prior", MemoryKind::SoftPrior, "real-1")).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        let outside = std::env::temp_dir().join(format!("prospector_outside_{}.toml", std::process::id()));
        std::fs::write(&outside, "scope=\"evil\"\n[[entries]]\nid=\"evil-1\"\ntext=\"outside\"\nkind=\"soft_prior\"\n").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("linked.toml")).unwrap();
        let all = store.list_all().unwrap();
        assert_eq!(all.len(), 1, "symlinked files/dirs must be skipped: {all:?}");
        assert_eq!(all[0].id, "real-1");
        let _ = std::fs::remove_file(&outside);
        cleanup(&dir);
    }

    #[test]
    fn kind_parse_and_toml_roundtrip() {
        assert_eq!(MemoryKind::parse("hard-veto").unwrap(), MemoryKind::HardVeto);
        assert_eq!(MemoryKind::parse("veto").unwrap(), MemoryKind::HardVeto);
        assert_eq!(MemoryKind::parse("border").unwrap(), MemoryKind::DefaultBorder);
        assert!(MemoryKind::parse("bogus").is_err());
        let e = MemoryEntry { border_hint: Some(BorderHint::new("unit_bom_usd", 50.0, "USD")), ..entry("side-projects/hardware", "BOM comfort", MemoryKind::DefaultBorder, "hw-bom2") };
        let text = toml::to_string_pretty(&ScopeFile { scope: e.scope.clone(), entries: vec![e.clone()] }).unwrap();
        let back: ScopeFile = toml::from_str(&text).unwrap();
        assert_eq!(back.entries[0].border_hint.as_ref().unwrap().ceiling, Some(50.0));
        assert!(text.contains("border_hint"), "{text}");
        let ts = now_iso8601();
        assert_eq!(ts.len(), 20, "{ts}");
        assert!(ts.ends_with('Z'));
        let dir = default_brain_dir(Some("Jane Doe"));
        assert!(dir.to_string_lossy().contains("jane_doe"), "{}", dir.display());
    }
}
