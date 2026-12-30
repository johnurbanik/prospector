//! One-shot subscription CLIs. Prompts only go over stdin. Never put a
//! provider response, stderr, prompt or local path into a diagnostic.

use super::MAX_REPLY;
use serde_json::Value;
use std::env;
use std::fs::{self, DirBuilder};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

const MAX_WIRE: usize = 4 * MAX_REPLY;
const TIMEOUT: &str = "The decision provider timed out.";
const IO_ERROR: &str = "Could not exchange a message with the decision provider.";

pub(super) struct Cli<'a> {
    name: &'static str,
    args: Vec<&'a str>,
}

impl<'a> Cli<'a> {
    pub(super) fn new(provider: &str, model: Option<&'a str>) -> Result<Self, String> {
        let (name, mut args) = match provider {
            "pi" => (
                "pi",
                vec![
                    "--print",
                    "--no-session",
                    "--no-tools",
                    "--no-mcp",
                    "--no-extensions",
                    "--no-context-files",
                    "--no-skills",
                    "--no-prompt-templates",
                    "--no-approve",
                    "--offline",
                ],
            ),
            // --bare would disable subscription authentication as well.
            "claude" => (
                "claude",
                vec![
                    "--print",
                    "--safe-mode",
                    "--tools",
                    "",
                    "--strict-mcp-config",
                    "--disable-slash-commands",
                    "--permission-mode",
                    "dontAsk",
                    "--no-session-persistence",
                    "--output-format",
                    "text",
                ],
            ),
            "codex" => {
                let mut args = vec![
                    "exec",
                    "--ephemeral",
                    "--ignore-user-config",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                    "--web-search",
                    "disabled",
                    "--no-subagents",
                    "--no-read-memories",
                    "--json",
                    "-c",
                    "approval_policy=\"never\"",
                    "-c",
                    "project_doc_max_bytes=0",
                    "--enable",
                    "skip_host_skill_discovery",
                ];
                for feature in [
                    "shell_tool",
                    "unified_exec",
                    "view_image",
                    "image_generation",
                    "apps",
                    "hooks",
                    "plugins",
                    "browser_use",
                    "computer_use",
                    "code_mode_host",
                    "memories",
                    "tool_suggest",
                    "goals",
                    "sleep_tool",
                ] {
                    args.extend(["--disable", feature]);
                }
                ("codex", args)
            }
            _ => return Err("Choose codex, claude, pi or mock for decisions.".into()),
        };
        if let Some(model) = model.filter(|s| !s.is_empty()) {
            if model.len() > 160
                || !model.as_bytes()[0].is_ascii_alphanumeric()
                || model.contains("..")
                || model.contains(":/")
                || !model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:/+".contains(&b))
            {
                return Err("Supply a model ID without flags, paths or whitespace.".into());
            }
            args.extend(["--model", model]);
        }
        if name == "codex" {
            args.push("-");
        }
        Ok(Self { name, args })
    }

    pub(super) fn complete(&self, prompt: String, deadline: Instant) -> Result<String, String> {
        let scratch = Scratch::new()?;
        let mut command = executable(self.name).ok_or_else(|| {
            format!(
                "Install {} on PATH and sign in to use it for decisions.",
                self.name
            )
        })?;
        command.args(&self.args).env_clear().current_dir(&scratch.0);
        // Keep local subscription profiles and OS paths, excluding parent
        // thread IDs, project context, debug logging and shell startup hooks.
        for key in [
            "PATH",
            "PATHEXT",
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LANG",
            "LC_ALL",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
            "SSL_CERT_FILE",
            match self.name {
                "pi" => "PI_CODING_AGENT_DIR",
                "claude" => "CLAUDE_CONFIG_DIR",
                _ => "CODEX_HOME",
            },
        ] {
            if let Some(value) = env::var_os(key) {
                command.env(key, value);
            }
        }
        let (status, bytes) = run(command, prompt, deadline)?;
        if !status.success() {
            return Err(format!(
                "{} failed. Check the CLI version, sign-in and selected model.",
                self.name
            ));
        }
        let output = String::from_utf8(bytes).map_err(|_| IO_ERROR)?;
        if self.name == "codex" {
            codex_message(&output)
        } else {
            Ok(output)
        }
    }
}

// Read only final text, fail closed on unexpected events, including any
// tool activity. No thinking summaries or intermediate messages are used.
fn codex_message(output: &str) -> Result<String, String> {
    const INVALID: &str = "Codex did not return a tool-free decision response.";
    let mut message = None;
    let mut completed = false;
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let event: Value = serde_json::from_str(line).map_err(|_| INVALID)?;
        match event["type"].as_str() {
            Some("thread.started" | "turn.started") => {}
            Some("turn.completed") => completed = true,
            Some("item.started" | "item.updated" | "item.completed") => {
                let item = &event["item"];
                match item["type"].as_str() {
                    // Codex reports non-fatal startup configuration warnings
                    // as completed error items, including disabled tools.
                    Some("error")
                        if event["type"] == "item.completed" && item["severity"] == "warning" => {}
                    Some("reasoning") => {}
                    Some("agent_message") => {
                        if event["type"] == "item.completed" {
                            message = item["text"].as_str().map(str::to_owned);
                        }
                    }
                    _ => return Err(INVALID.into()),
                }
            }
            _ => return Err(INVALID.into()),
        }
    }
    message.filter(|_| completed).ok_or_else(|| INVALID.into())
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        const ERROR: &str = "Cannot create an isolated working directory for the provider.";
        let base = env::temp_dir().canonicalize().map_err(|_| ERROR)?;
        if base.ancestors().any(|dir| dir.join(".git").exists()) {
            return Err(ERROR.into());
        }
        #[cfg(unix)]
        let mut builder = DirBuilder::new();
        #[cfg(not(unix))]
        let builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        for _ in 0..8 {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("prospector-decision-{}-{n}", std::process::id()));
            match builder.create(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }
        Err(ERROR.into())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn executable(name: &'static str) -> Option<Command> {
    let path = env::var_os("PATH")?;
    let dirs = || env::split_paths(&path).filter(|dir| dir.is_absolute());
    for dir in dirs() {
        let path = dir.join(format!("{name}{}", env::consts::EXE_SUFFIX));
        if path.is_file() {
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
                _ => return None,
            };
            if let Some(script) = scripts.iter().map(|s| dir.join(s)).find(|p| p.is_file())
                && let Some(node) = dirs().map(|d| d.join("node.exe")).find(|p| p.is_file())
            {
                let mut command = Command::new(node);
                command.arg(script);
                return Some(command);
            }
        }
    }
    None
}

fn run(
    mut command: Command,
    prompt: String,
    deadline: Instant,
) -> Result<(ExitStatus, Vec<u8>), String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    if Instant::now() >= deadline {
        return Err(TIMEOUT.into());
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Failed to launch decision provider.")?;
    #[cfg(windows)]
    let job = match attach_job(&child) {
        Some(job) => job,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cannot contain the provider in a Windows job.".into());
        }
    };
    let result = exchange(&mut child, prompt, deadline);
    if result.is_err() {
        // Include launcher children that may still hold stdin or stdout.
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::TerminateJobObject;
            // SAFETY: the job handle stays open until the end of run.
            unsafe {
                TerminateJobObject(job.as_raw_handle(), 1);
            }
        }
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn kill(pid: i32, signal: i32) -> i32;
            }
            // SAFETY: process_group(0) created this group, and exchange
            // only reaps the leader when returning a successful result.
            unsafe {
                kill(-(child.id() as i32), 9);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(windows)]
fn attach_job(child: &Child) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
    // SAFETY: anonymous job, default security. The non-null return is an
    // owned handle and the child remains live throughout assignment.
    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(handle);
        (AssignProcessToJobObject(handle, child.as_raw_handle()) != 0).then_some(job)
    }
}

// Bound both directions and the subsequent process exit by the same
// deadline. Either pipe can block even before a provider reads the prompt.
fn exchange(
    child: &mut Child,
    prompt: String,
    deadline: Instant,
) -> Result<(ExitStatus, Vec<u8>), String> {
    let mut stdin = child.stdin.take().ok_or(IO_ERROR)?;
    let stdout = child.stdout.take().ok_or(IO_ERROR)?;
    let (tx, rx) = mpsc::channel();
    let writer = tx.clone();
    let _writer = thread::Builder::new()
        .spawn(move || {
            let result = stdin
                .write_all(prompt.as_bytes())
                .map(|_| None)
                .map_err(|_| IO_ERROR);
            let _ = writer.send(result);
        })
        .map_err(|_| IO_ERROR)?;
    let _reader = thread::Builder::new()
        .spawn(move || {
            let mut bytes = Vec::new();
            let result = match stdout.take(MAX_WIRE as u64 + 1).read_to_end(&mut bytes) {
                Ok(n) if n <= MAX_WIRE => Ok(Some(bytes)),
                Ok(_) => Err("The decision provider exceeded its output limit."),
                Err(_) => Err(IO_ERROR),
            };
            let _ = tx.send(result);
        })
        .map_err(|_| IO_ERROR)?;
    let mut bytes = None;
    for _ in 0..2 {
        let result = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => TIMEOUT,
                mpsc::RecvTimeoutError::Disconnected => IO_ERROR,
            })??;
        bytes = bytes.or(result);
    }
    let bytes = bytes.ok_or(IO_ERROR)?;
    loop {
        if Instant::now() >= deadline {
            return Err(TIMEOUT.into());
        }
        if let Some(status) = child.try_wait().map_err(|_| IO_ERROR)? {
            return Ok((status, bytes));
        }
        thread::park_timeout(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_providers_and_model_identifiers_reach_the_launcher() {
        for provider in [
            "unknown",
            "cmd.exe",
            "codex --help",
            "./pi",
            "openai-compat",
        ] {
            assert!(Cli::new(provider, None).is_err());
        }
        for model in [
            "--tools",
            "@file",
            "some id",
            "with\nnewline",
            "a/../b",
            "a|b",
            "http://host",
        ] {
            assert!(Cli::new("pi", Some(model)).is_err());
        }
        let pi = Cli::new("pi", Some("openrouter/meta/example-1.1:free")).unwrap();
        assert!(
            pi.args
                .ends_with(&["--model", "openrouter/meta/example-1.1:free"])
        );
        for flag in [
            "--no-tools",
            "--no-context-files",
            "--no-extensions",
            "--no-mcp",
            "--no-session",
        ] {
            assert!(pi.args.contains(&flag));
        }
        let claude = Cli::new("claude", None).unwrap();
        assert!(claude.args.windows(2).any(|a| a == ["--tools", ""]));
        for flag in [
            "--strict-mcp-config",
            "--safe-mode",
            "--no-session-persistence",
        ] {
            assert!(claude.args.contains(&flag));
        }
        let codex = Cli::new("codex", Some("gpt-5")).unwrap();
        assert!(codex.args.ends_with(&["--model", "gpt-5", "-"]));
        for pair in [
            ["--sandbox", "read-only"],
            ["--web-search", "disabled"],
            ["--disable", "shell_tool"],
            ["--disable", "unified_exec"],
            ["--disable", "apps"],
            ["--disable", "plugins"],
            ["--disable", "view_image"],
        ] {
            assert!(codex.args.windows(2).any(|a| a == pair));
        }
        for flag in [
            "--ephemeral",
            "--ignore-user-config",
            "--no-subagents",
            "--no-read-memories",
        ] {
            assert!(codex.args.contains(&flag));
        }
    }

    #[test]
    fn codex_accepts_only_a_complete_message_without_tool_events() {
        let reply = r#"{"type":"thread.started"}
{"type":"item.completed","item":{"type":"error","severity":"warning","message":"configuration warning"}}
{"type":"item.completed","item":{"type":"error","severity":"warning","message":"disabled tool warning"}}
{"type":"turn.started"}
{"type":"item.completed","item":{"type":"reasoning","text":"ignored"}}
{"type":"item.completed","item":{"type":"agent_message","text":"final text"}}
{"type":"turn.completed"}"#;
        assert_eq!(codex_message(reply).unwrap(), "final text");
        assert!(codex_message(&reply.replace("warning", "error")).is_err());
        assert!(codex_message(&reply.replace("severity", "unknown")).is_err());
        for kind in [
            "command_execution",
            "mcp_tool_call",
            "web_search",
            "file_change",
        ] {
            assert!(codex_message(&reply.replace("reasoning", kind)).is_err());
        }
        assert!(codex_message(&reply.replace("turn.completed", "turn.failed")).is_err());
        assert!(codex_message(&reply.replace("agent_message", "reasoning")).is_err());
    }

    #[test]
    fn scratch_is_unique_empty_and_removed_on_drop() {
        let a = Scratch::new().unwrap();
        let b = Scratch::new().unwrap();
        let path = a.0.clone();
        assert_ne!(path, b.0);
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
        drop(a);
        assert!(!path.exists());
    }

    // A child copy of this test acts as a fake CLI. No installed provider,
    // account or network is necessary to exercise both pipes.
    #[test]
    fn bounded_exchange() {
        const MODE: &str = "PROSPECTOR_TEST_DECISION_PIPE";
        if let Ok(mode) = env::var(MODE) {
            match mode.as_str() {
                "echo" => {
                    let mut input = String::new();
                    std::io::stdin().read_to_string(&mut input).unwrap();
                    print!("{input}");
                }
                "flood" => print!("{}", "z".repeat(MAX_WIRE + 1)),
                "stall" => thread::park_timeout(Duration::from_secs(10)),
                _ => panic!("unknown pipe test mode"),
            }
            return;
        }
        let helper = |mode: &str, prompt: String, millis| {
            let mut command = Command::new(env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "decision_provider::subscription::tests::bounded_exchange",
                    "--nocapture",
                ])
                .env(MODE, mode);
            run(
                command,
                prompt,
                Instant::now() + Duration::from_millis(millis),
            )
        };
        let text = "a multiline\nmessage & | \"here\" µs";
        let (status, bytes) = helper("echo", text.into(), 5000).unwrap();
        assert!(status.success());
        assert!(String::from_utf8(bytes).unwrap().contains(text));
        assert!(
            helper("flood", String::new(), 5000)
                .unwrap_err()
                .contains("output limit")
        );
        assert_eq!(
            helper("stall", "x".repeat(192 * 1024), 350).unwrap_err(),
            TIMEOUT
        );
    }
}
