//! Shared native executable discovery and read-only installation diagnostics.
use crate::decision_store::Store;
use serde_json::json;
use std::{
    env,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

pub(crate) fn provider(name: &'static str) -> Option<Command> {
    let search = search_dirs();
    for dir in &search {
        let path = dir.join(format!("{name}{}", env::consts::EXE_SUFFIX));
        if executable(&path) {
            return Some(Command::new(path));
        }
        // Only known npm entrypoints. Never run a batch file or shell, or
        // treat a model ID or anything from the request as a program path.
        #[cfg(windows)]
        if dir.join(format!("{name}.cmd")).is_file() {
            let scripts: &[&str] = match name {
                "codex" => &["node_modules/@openai/codex/bin/codex.js"],
                "pi" => &[
                    "pi-launcher.js",
                    "node_modules/@earendil-works/pi-coding-agent/dist/cli.js",
                    "node_modules/@mariozechner/pi-coding-agent/dist/cli.js",
                ],
                "claude" => &["node_modules/@anthropic-ai/claude-code/cli.js"],
                "gemini" => &["node_modules/@google/gemini-cli/bundle/gemini.js"],
                "agy" => &[
                    "node_modules/@google/antigravity-cli/dist/index.js",
                    "node_modules/@google/antigravity-cli/bin/agy.js",
                ],
                _ => continue,
            };
            if let Some(script) = scripts.iter().map(|s| dir.join(s)).find(|p| p.is_file())
                && let Some(node) = native_binary("node")
            {
                let mut command = Command::new(node);
                command.arg(script);
                return Some(command);
            }
        }
    }
    None
}

fn search_dirs() -> Vec<PathBuf> {
    let spec = env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = env::split_paths(&spec)
        .filter(|p| p.is_absolute())
        .collect();
    // Add common installation locations for desktop launchers without
    // broadening explicitly restricted paths used in offline tests.
    #[cfg(unix)]
    if dirs.iter().any(|p| p == Path::new("/usr/bin")) {
        let mut extras = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ];
        if let Some(home) = env::home_dir().filter(|p| p.is_absolute()) {
            extras.extend([".local/bin", ".npm-global/bin", ".volta/bin"].map(|p| home.join(p)));
        }
        for dir in extras {
            if dir.is_dir() && !dirs.contains(&dir) {
                dirs.push(dir)
            }
        }
    }
    dirs.dedup();
    dirs
}

pub(crate) fn set_search_path(cmd: &mut Command) {
    if let Ok(paths) = env::join_paths(search_dirs()) {
        cmd.env("PATH", paths);
    }
}

fn executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(p) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: p is NUL-terminated and alive through this call.
        unsafe { libc::access(p.as_ptr(), libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub(crate) fn native_binary(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    search_dirs()
        .into_iter()
        .map(|d| d.join(&file))
        .find(|p| executable(p))
}

pub(crate) fn resolve_binary(name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for dir in search_dirs() {
            for ext in [".exe", ".cmd", ".bat", ".com"] {
                let path = dir.join(format!("{name}{ext}"));
                if executable(&path) {
                    return Some(path);
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        native_binary(name)
    }
}

fn opener() -> Option<Command> {
    #[cfg(windows)]
    {
        let root = PathBuf::from(env::var_os("SystemRoot")?);
        if !root.is_absolute() {
            return None;
        }
        let mut cmd = Command::new(root.join("System32/rundll32.exe"));
        cmd.arg("url.dll,FileProtocolHandler");
        Some(cmd)
    }
    #[cfg(target_os = "macos")]
    {
        Some(Command::new("/usr/bin/open"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .all(|k| env::var_os(k).is_none_or(|v| v.is_empty()))
        {
            return None;
        }
        native_binary("xdg-open").map(Command::new).or_else(|| {
            let mut cmd = Command::new(native_binary("gio")?);
            cmd.arg("open");
            Some(cmd)
        })
    }
}

pub(crate) fn open_studio(addr: SocketAddr) {
    // Only the loopback listener's actual address can reach a launcher.
    if !addr.ip().is_loopback() {
        return;
    }
    let url = format!("http://{addr}/");
    let fallback = format!("Could not open a browser. Visit {url} on this machine.");
    let Some(mut cmd) = opener() else {
        eprintln!("{fallback}");
        return;
    };
    match cmd
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || {
                if !child.wait().is_ok_and(|status| status.success()) {
                    eprintln!("{fallback}");
                }
            });
        }
        Err(_) => eprintln!("{fallback}"),
    }
}

pub(crate) fn doctor(args: &[String]) -> ExitCode {
    let usage = "prospector doctor [--json]";
    let as_json = match args {
        [] => false,
        [arg] if arg == "--json" => true,
        [arg] if arg == "--help" || arg == "-h" => {
            println!(
                "{usage}\nCheck local paths without calling providers or running experiments."
            );
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("Usage: {usage}");
            return ExitCode::FAILURE;
        }
    };
    let version = env!("CARGO_PKG_VERSION");
    let os = env::consts::OS;
    let arch = env::consts::ARCH;
    let (root, access) = match Store::local() {
        Ok(store) => {
            let root = store.root().to_string_lossy().into_owned();
            let access = match store.list() {
                Err(_) => "unreadable",
                Ok(_) if store.root().is_dir() => "readable",
                Ok(_) => "not_created",
            };
            (Some(root), access)
        }
        Err(_) => (None, "invalid"),
    };
    let ok = matches!(access, "readable" | "not_created");
    let hosts = ["codex", "claude", "pi", "gemini", "agy"].map(|name| {
        let installed = provider(name).is_some();
        let prefix = match name {
            "claude" => ".claude",
            "gemini" => ".gemini",
            _ => ".agents",
        };
        let skill = Path::new(prefix).join("skills/prospector/SKILL.md");
        (name, installed, skill.is_file())
    });
    let docker = crate::container_runner::docker_configured();
    let browser = opener().is_some();
    if as_json {
        let providers = hosts
            .into_iter()
            .map(|(name, installed, skill)| {
                (name, json!({"found":installed,"project_skill":skill}))
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        println!(
            "{}",
            json!({"ok":ok,"version":version,"os":os,"arch":arch,"workspace":{"path":root,"access":access},"providers":providers,"browser_launcher":browser,"numerical":true,"docker_configured":docker,"probe":"local discovery only"})
        );
    } else {
        println!("Prospector {version} · {os} {arch}");
        println!(
            "Workspace · {} · {access}",
            root.as_deref().unwrap_or("invalid path")
        );
        if !ok {
            println!("Set PROSPECTOR_WORKSPACES to a private, accessible absolute directory.");
        }
        for (name, found, skill) in hosts {
            let availability = if found {
                "found"
            } else {
                "missing from search path"
            };
            let integration = if skill {
                "project skill found".into()
            } else {
                format!("install with prospector skill install {name} .")
            };
            println!("{name} · {availability} · {integration}");
        }
        println!("Browser launcher found · {browser}");
        println!(
            "Built-in numerical experiments available · optional Docker configured · {docker}"
        );
        println!(
            "Read-only discovery. Sign-in, write access, browser launch and Docker execution are untested."
        );
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
