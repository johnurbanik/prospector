//! Exercise the same native binary that the user runs, with isolated paths.
use serde_json::Value;
use std::{env, path::PathBuf, process::Command};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_prospector"))
}
fn temp(label: &str) -> PathBuf {
    env::temp_dir().join(format!(
        "prospector {label} café {} {}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn doctor_does_not_require_providers_or_create_a_workspace() {
    let root = temp("absent");
    let output = cli()
        .args(["doctor", "--json"])
        .env("PROSPECTOR_WORKSPACES", &root)
        .env("PATH", &root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let info: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(info["ok"], true);
    assert_eq!(info["workspace"]["access"], "not_created");
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(info["arch"], env::consts::ARCH);
    assert_eq!(info["os"], env::consts::OS);
    for name in ["codex", "claude", "pi"] {
        assert_eq!(info["providers"][name]["found"], false);
    }
    assert!(!root.exists());
}

#[test]
fn doctor_reports_relative_storage_as_an_error() {
    let output = cli()
        .args(["doctor", "--json"])
        .env("PROSPECTOR_WORKSPACES", "local-store")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let info: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(info["ok"], false);
    assert_eq!(info["workspace"]["access"], "invalid");
}

#[test]
fn version_and_private_studio_help_work_without_starting_a_server() {
    let version = cli().arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        concat!("prospector ", env!("CARGO_PKG_VERSION"))
    );
    let help = cli().args(["studio", "--help"]).output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8(help.stdout).unwrap().contains("--open"));
    for args in [
        ["studio", "--open", "--open"],
        ["studio", "--open", "--port=bogus"],
        ["studio", "--open", "--host=0.0.0.0"],
    ] {
        assert!(!cli().args(args).output().unwrap().status.success());
    }
}

#[cfg(unix)]
#[test]
fn discovery_checks_executable_permissions_and_skips_relative_dirs() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let root = temp("executable");
    fs::create_dir(&root).unwrap();
    let relative = root.join("bin");
    fs::create_dir(&relative).unwrap();
    for (file, mode) in [
        (root.join("codex"), 0o600),
        (root.join("pi"), 0o700),
        (relative.join("claude"), 0o700),
    ] {
        fs::write(&file, "#!/bin/sh\nexit 8\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    }
    let paths = env::join_paths([PathBuf::from("bin"), root.clone()]).unwrap();
    let output = cli()
        .args(["doctor", "--json"])
        .env("PATH", paths)
        .env("PROSPECTOR_WORKSPACES", &root)
        .current_dir(&root)
        .output()
        .unwrap();
    let info: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(info["providers"]["pi"]["found"], true);
    assert_eq!(info["providers"]["codex"]["found"], false);
    assert_eq!(info["providers"]["claude"]["found"], false);
    assert_eq!(info["workspace"]["access"], "readable");
    fs::remove_dir_all(&root).unwrap();
}
