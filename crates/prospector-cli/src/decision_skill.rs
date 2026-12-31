//! One portable skill + universal MCP configuration helper. Install only into a
//! directory explicitly selected by the caller. A different existing skill or
//! MCP server entry is never overwritten.
use serde_json::{Value, json};
use std::{env, fs, io::Write, path::Path, process::ExitCode};

const SKILL: &str = include_str!("../../../skills/prospector/SKILL.md");
const MODELS: &str = include_str!("../../../skills/prospector/MODELS.md");

pub(crate) fn command(args: &[String]) -> ExitCode {
    match args {
        [name] if name == "models" => {
            print!("{MODELS}");
            ExitCode::SUCCESS
        }
        [name] if name == "mcp-config" => {
            println!("{}", mcp_config_json(None));
            ExitCode::SUCCESS
        }
        [name, host] if name == "mcp-config" => {
            println!("{}", mcp_config_json(Some(host)));
            ExitCode::SUCCESS
        }
        [] => {
            print!("{SKILL}");
            ExitCode::SUCCESS
        }
        [action, host, dir] if action == "install" => match install(host, Path::new(dir)) {
            Ok(path) => {
                println!("{}", path.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        _ => {
            println!(
                "prospector skill\n\
                 prospector skill models\n\
                 prospector skill mcp-config [agy|gemini|claude|codex]\n\
                 prospector skill install <codex|pi|claude|gemini|agy|mcp> <project-directory>"
            );
            if matches!(args, [h] if h == "-h" || h == "--help") {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn current_binary_command() -> String {
    env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok().or(Some(p)))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "prospector".into())
}

fn mcp_server_entry() -> Value {
    json!({
        "command": current_binary_command(),
        "args": ["mcp"]
    })
}

fn mcp_config_json(host: Option<&str>) -> String {
    let entry = mcp_server_entry();
    let doc = match host {
        Some("codex") => json!({
            "mcp_servers": {
                "prospector": entry
            }
        }),
        _ => json!({
            "mcpServers": {
                "prospector": entry
            }
        }),
    };
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| doc.to_string())
}

fn install_mcp_project(project: &Path) -> Result<std::path::PathBuf, String> {
    let root = project.canonicalize().map_err(|e| e.to_string())?;
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(format!("Refusing non-directory '{}'.", root.display()));
    }
    let mcp_file = root.join(".mcp.json");
    let desired = mcp_server_entry();
    if let Ok(meta) = mcp_file.symlink_metadata() {
        if !meta.is_file() {
            return Err(format!("Refusing linked or non-regular '{}'.", mcp_file.display()));
        }
        let existing_raw = fs::read_to_string(&mcp_file).map_err(|e| e.to_string())?;
        let mut parsed: Value = serde_json::from_str(&existing_raw)
            .map_err(|e| format!("Existing '{}' is not valid JSON: {e}", mcp_file.display()))?;
        let Some(root_obj) = parsed.as_object_mut() else {
            return Err(format!("Existing '{}' must be a JSON object.", mcp_file.display()));
        };
        let servers = root_obj
            .entry("mcpServers".to_string())
            .or_insert_with(|| json!({}));
        let Some(srv_obj) = servers.as_object_mut() else {
            return Err(format!("'mcpServers' in '{}' must be an object.", mcp_file.display()));
        };
        if let Some(prev) = srv_obj.get("prospector")
            && prev != &desired
        {
            return Err(format!(
                "Refusing to overwrite different existing 'prospector' MCP server in '{}'.",
                mcp_file.display()
            ));
        }
        srv_obj.insert("prospector".into(), desired);
        let text = serde_json::to_string_pretty(&parsed).map_err(|e| e.to_string())? + "\n";
        fs::write(&mcp_file, text).map_err(|e| e.to_string())?;
        return Ok(mcp_file);
    }
    let doc = json!({
        "mcpServers": {
            "prospector": desired
        }
    });
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())? + "\n";
    write_skill(&mcp_file, &text)?;
    Ok(mcp_file)
}

fn install(host: &str, project: &Path) -> Result<std::path::PathBuf, String> {
    if host == "mcp" {
        return install_mcp_project(project);
    }
    let prefix = match host {
        "codex" | "pi" | "agy" | "antigravity" => ".agents",
        "claude" => ".claude",
        "gemini" => ".gemini",
        _ => return Err("Choose codex, pi, claude, gemini, agy, or mcp.".into()),
    };
    let mut dir = project.canonicalize().map_err(|e| e.to_string())?;
    for component in [prefix, "skills", "prospector"] {
        dir.push(component);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            || !dir.canonicalize().is_ok_and(|p| p == dir)
        {
            return Err(format!(
                "Refusing linked skill directory '{}'.",
                dir.display()
            ));
        }
    }
    let file = dir.join("SKILL.md");
    let models = dir.join("MODELS.md");
    for (path, text) in [(&file, SKILL), (&models, MODELS)] {
        match path.symlink_metadata() {
            Ok(m) if m.is_file() && fs::read_to_string(path).is_ok_and(|s| s == text) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(format!("Refusing to replace existing {}", path.display())),
        }
    }
    write_skill(&models, MODELS)?;
    write_skill(&file, SKILL)?;
    Ok(file)
}
fn write_skill(file: &Path, text: &str) -> Result<(), String> {
    match fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(file)
    {
        Ok(mut f) => f.write_all(text.as_bytes()).map_err(|e| e.to_string())?,
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && file.symlink_metadata().is_ok_and(|m| m.is_file())
                && fs::read_to_string(file).is_ok_and(|s| s == text) => {}
        Err(e) => return Err(format!("Cannot install '{}'. {e}", file.display())),
    }
    Ok(())
}
