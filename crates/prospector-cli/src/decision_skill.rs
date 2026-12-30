//! One portable skill. Install only into a directory explicitly selected
//! by the caller. A different existing skill is never overwritten.
use std::{fs, io::Write, path::Path, process::ExitCode};
const SKILL: &str = include_str!("../../../skills/prospector/SKILL.md");

pub(crate) fn command(args: &[String]) -> ExitCode {
    match args {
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
                "prospector skill\nprospector skill install <codex|pi|claude> <project-directory>"
            );
            if matches!(args,[h] if h=="-h"||h=="--help") {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn install(host: &str, project: &Path) -> Result<std::path::PathBuf, String> {
    let prefix = match host {
        "codex" | "pi" => ".agents",
        "claude" => ".claude",
        _ => return Err("Choose codex, pi or claude.".into()),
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
    match fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&file)
    {
        Ok(mut f) => f.write_all(SKILL.as_bytes()).map_err(|e| e.to_string())?,
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && file.symlink_metadata().is_ok_and(|m| m.is_file())
                && fs::read_to_string(&file).is_ok_and(|s| s == SKILL) => {}
        Err(e) => return Err(format!("Cannot install '{}'. {e}", file.display())),
    }
    Ok(file)
}
