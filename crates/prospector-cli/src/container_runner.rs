//! Opt-in local experiments. Only Docker receives host process arguments.
//! The caller owns policy, the trusted project root and approval of the snapshot.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_FILES: usize = 128;
const ONE_MIB: usize = 1024 * 1024;
const MAX_ARG_BYTES: usize = 16 * 1024;
const LOG_BYTES: usize = 32 * 1024;
const CONTROL_BYTES: usize = 256 * 1024;
const TMPFS: &str = "rw,nosuid,nodev,size=128m,mode=1777";
const USER: &str = "65534:65534";
const BAD_FILE: &str = "Input must be a regular, unlinked file inside the project root";
const BAD_ROOT: &str = "Choose an existing local project directory without links or reparse points";
const BAD_PATH: &str = "Use explicit, non-sensitive relative project filenames";
const BAD_TEMP: &str = "Cannot create a private local experiment directory";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ContainerPolicy {
    pub enabled: bool,
    pub allowed_images: Vec<String>,
    pub cpus: u32,
    pub memory_mib: u32,
    pub timeout_secs: u64,
}

impl Default for ContainerPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            allowed_images: Vec::new(),
            cpus: 2,
            memory_mib: 2048,
            timeout_secs: 120,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ContainerSpec {
    pub image: String,
    pub argv: Vec<String>,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContainerOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

fn full_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn image_id(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(full_id)
}

impl ContainerPolicy {
    fn check(&self, image: &str) -> Result<(), String> {
        if !self.enabled {
            return Err("Local container experiments are disabled".into());
        }
        if !image_id(image)
            || self.allowed_images.len() > 32
            || !self.allowed_images.iter().all(|id| image_id(id))
            || !self.allowed_images.iter().any(|id| id == image)
        {
            return Err("Select an approved full local sha256 image ID".into());
        }
        if !(1..=8).contains(&self.cpus)
            || !(64..=8192).contains(&self.memory_mib)
            || !(1..=600).contains(&self.timeout_secs)
        {
            return Err("Container limits must be 1–8 CPUs, 64–8192 MiB and 1–600 seconds".into());
        }
        Ok(())
    }
}

fn check_spec(spec: &ContainerSpec) -> Result<(), String> {
    if !image_id(&spec.image) {
        return Err("Expected the full sha256 ID of a local image".into());
    }
    let Some(executable) = spec.argv.first().and_then(|s| s.strip_prefix('/')) else {
        return Err("An absolute Linux executable path is required".into());
    };
    if executable.split('/').any(|part| {
        matches!(part, "" | "." | "..")
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    }) || spec.argv.len() > 128
        || spec.argv.iter().any(|s| s.contains('\0'))
        || spec.argv.iter().map(|s| s.len() + 1).sum::<usize>() > MAX_ARG_BYTES
    {
        return Err("Invalid container argv or more than 128 arguments / 16 KiB".into());
    }
    if spec.argv.iter().any(|arg| contains_credentials(arg)) {
        return Err("Remove credentials from experiment arguments".into());
    }
    if spec.files.len() > MAX_FILES {
        return Err("Choose at most 128 input files".into());
    }
    let mut names = HashSet::new();
    for file in &spec.files {
        if file.len() > 200
            || !file.split('/').all(safe_component)
            || !names.insert(file.to_ascii_lowercase())
        {
            return Err(BAD_PATH.into());
        }
    }
    Ok(())
}

// Guard against common accidental disclosures. Approval still requires a
// project and local image with no private material.
fn contains_credentials(text: &str) -> bool {
    text.contains("PRIVATE KEY-----")
        || text.lines().any(|line| {
            let Some((key, value)) = line.split_once('=') else {
                return false;
            };
            if value.trim().is_empty() || key.len() > 128 {
                return false;
            }
            let key = key
                .trim()
                .trim_start_matches("export ")
                .to_ascii_uppercase();
            matches!(
                key.as_str(),
                "AWS_SECRET_ACCESS_KEY" | "PASSWORD" | "API_KEY" | "TOKEN"
            ) || ["_PASSWORD", "_API_KEY", "_SECRET", "_TOKEN", "_PRIVATE_KEY"]
                .iter()
                .any(|suffix| key.ends_with(suffix))
        })
}

fn safe_component(component: &str) -> bool {
    if component.is_empty()
        || component.starts_with(['.', ' '])
        || component.ends_with(['.', ' '])
        || !component
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-+ ".contains(&b))
    {
        return false;
    }
    let name = component.to_ascii_lowercase();
    let base = name.split('.').next().unwrap_or_default().trim_end();
    if matches!(
        base,
        "con"
            | "aux"
            | "prn"
            | "nul"
            | "env"
            | "auth"
            | "kubeconfig"
            | "netrc"
            | "passwd"
            | "shadow"
    ) || (base.len() == 4
        && (base.starts_with("com") || base.starts_with("lpt"))
        && base.as_bytes()[3].is_ascii_digit())
    {
        return false;
    }
    let compact = name.replace(['-', '_', ' ', '.'], "");
    ![
        "secret",
        "credential",
        "password",
        "privatekey",
        "apikey",
        "accesstoken",
        "refreshtoken",
        "serviceaccount",
        "idrsa",
        "ided25519",
        "idecdsa",
        "iddsa",
        "dockerconfig",
        "kubeconfig",
    ]
    .iter()
    .any(|s| compact.contains(s))
        && !name.split(['.', '-', '_', ' ']).any(|part| {
            matches!(
                part,
                "pem" | "p12" | "pfx" | "key" | "der" | "kdbx" | "jks" | "token" | "sock" | "env"
            )
        })
}

fn check_path(path: &Path) -> Result<fs::Metadata, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| BAD_FILE)?;
    if meta.file_type().is_symlink() {
        return Err(BAD_FILE.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(BAD_FILE.into());
        }
    }
    Ok(meta)
}

fn project_root(root: &Path) -> Result<PathBuf, String> {
    if !root.is_absolute()
        || root.parent().is_none()
        || root
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err("An absolute local project root is required".into());
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        // macOS supplies TMPDIR under /var/folders. Resolve only the two
        // root-owned system aliases, leaving every project component intact
        // for the same link and private-directory checks as any other root.
        for (alias, target) in [("/var", "/private/var"), ("/tmp", "/private/tmp")] {
            if let Ok(rest) = root.strip_prefix(alias) {
                let meta = fs::symlink_metadata(alias).map_err(|_| BAD_ROOT)?;
                if meta.file_type().is_symlink() {
                    let link = fs::read_link(alias).map_err(|_| BAD_ROOT)?;
                    if meta.uid() != 0 || Path::new("/").join(link) != Path::new(target) {
                        return Err(BAD_ROOT.into());
                    }
                    return project_root(&Path::new(target).join(rest));
                }
            }
        }
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let prefix = root
            .components()
            .next()
            .and_then(|component| match component {
                Component::Prefix(p) => Some(p.kind()),
                _ => None,
            });
        let Some(Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix else {
            return Err("The project root must be on a local drive".into());
        };
        let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
        // SAFETY: drive is a NUL-terminated WCHAR root for the duration of this call.
        // Accept removable, fixed or RAM drives only. Mapped network shares fail closed.
        if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 6) {
            return Err("The project root must be on a local drive".into());
        }
    }
    for parent in root.ancestors() {
        if parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    ".ssh"
                        | ".aws"
                        | ".docker"
                        | ".gnupg"
                        | ".azure"
                        | ".kube"
                        | ".git"
                        | ".prospector"
                )
            })
        {
            return Err("Choose a project outside private configuration directories".into());
        }
        if !check_path(parent).map_err(|_| BAD_ROOT)?.is_dir() {
            return Err(BAD_ROOT.into());
        }
    }
    fs::canonicalize(root).map_err(|_| BAD_ROOT.into())
}

// Check the open file as well as its pathname. The stable Windows MetadataExt
// API does not include the hard-link count.
#[cfg(windows)]
fn open_input(path: &Path, _: &fs::Metadata) -> Result<File, String> {
    use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| BAD_FILE)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let mut actual = vec![0u16; 32768];
    // SAFETY: file owns this handle through both calls. The distinct, initialized
    // output buffers are writable for the specified structure and WCHAR count.
    let (ok, len) = unsafe {
        (
            GetFileInformationByHandle(file.as_raw_handle(), &mut info),
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                actual.as_mut_ptr(),
                actual.len() as u32,
                0,
            ),
        )
    };
    if ok == 0
        || len == 0
        || len as usize >= actual.len()
        || info.nNumberOfLinks != 1
        || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || Path::new(&std::ffi::OsString::from_wide(&actual[..len as usize])) != path
    {
        return Err(BAD_FILE.into());
    }
    Ok(file)
}

#[cfg(unix)]
fn open_input(path: &Path, expected: &fs::Metadata) -> Result<File, String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    // A substituted FIFO must not stall this reader between stat and open.
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .map_err(|_| BAD_FILE)?;
    let actual = file.metadata().map_err(|_| BAD_FILE)?;
    let after = check_path(path)?;
    if !actual.is_file()
        || actual.nlink() != 1
        || actual.dev() != expected.dev()
        || actual.ino() != expected.ino()
        || actual.dev() != after.dev()
        || actual.ino() != after.ino()
        || fs::canonicalize(path).map_err(|_| BAD_FILE)? != path
    {
        return Err(BAD_FILE.into());
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_input(_: &Path, _: &fs::Metadata) -> Result<File, String> {
    Err("This platform cannot validate container input files".into())
}

/// Read a single explicitly named project file. Read-only inspection does
/// not require the ability to execute a container.
pub(crate) fn inspect_source(root: &Path, name: &str) -> Result<String, String> {
    if name.len() > 512 || !name.split('/').all(safe_component) {
        return Err(BAD_PATH.into());
    }
    let bytes = read_input(&project_root(root)?, name)?;
    String::from_utf8(bytes).map_err(|_| BAD_FILE.into())
}

fn read_input(root: &Path, name: &str) -> Result<Vec<u8>, String> {
    // Push components individually so a verbatim Windows root never sees
    // project protocol separators as literal path characters.
    let mut path = root.to_owned();
    let mut components = name.split('/').peekable();
    while let Some(component) = components.next() {
        path.push(component);
        if components.peek().is_some() && !check_path(&path)?.is_dir() {
            return Err(BAD_FILE.into());
        }
    }
    let meta = check_path(&path)?;
    if !meta.is_file() || meta.len() > ONE_MIB as u64 {
        return Err("Choose regular input files no larger than 1 MiB each".into());
    }
    let file = open_input(&path, &meta)?;
    let mut bytes = Vec::new();
    file.take(ONE_MIB as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| BAD_FILE)?;
    let text =
        std::str::from_utf8(&bytes).map_err(|_| "Only UTF-8 project inputs are supported")?;
    if bytes.len() > ONE_MIB || bytes.contains(&0) {
        return Err("Only UTF-8 source and data files up to 1 MiB are supported".into());
    }
    if contains_credentials(text) {
        return Err("Credentials cannot be an experiment input".into());
    }
    Ok(bytes)
}

// Prefix each byte sequence with its length so changes to file boundaries
// cannot preserve the snapshot ID. Stage the very bytes that were hashed.
fn snapshot(
    root: &Path,
    spec: &ContainerSpec,
    stage: Option<(&Path, &Deadline<'_>)>,
    host: &str,
) -> Result<String, String> {
    check_spec(spec)?;
    let root = project_root(root)?;
    let mut hash = Sha256::new();
    // Existing approvals keep their digest only on the original local endpoint.
    if host == LOCAL_HOST {
        hash.update(b"prospector:container:v1\0");
    } else {
        hash.update(b"prospector:container:socket:v1\0");
        hash.update((host.len() as u64).to_le_bytes());
        hash.update(host.as_bytes());
    }
    let manifest = serde_json::to_vec(spec).map_err(|_| "Cannot encode container specification")?;
    hash.update((manifest.len() as u64).to_le_bytes());
    hash.update(manifest);
    let mut size = 0;
    for name in &spec.files {
        if let Some((_, deadline)) = stage {
            deadline.check()?;
        }
        let bytes = read_input(&root, name)?;
        size += bytes.len();
        if size > 8 * ONE_MIB {
            return Err("Choose no more than 8 MiB of input files in total".into());
        }
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
        if let Some((dir, _)) = stage {
            let mut path = dir.to_owned();
            path.extend(name.split('/'));
            let parent = path.parent().ok_or(BAD_TEMP)?;
            fs::create_dir_all(parent).map_err(|_| BAD_TEMP)?;
            File::create_new(&path)
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|_| BAD_TEMP)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o444))
                    .map_err(|_| BAD_TEMP)?;
                for subdir in parent.ancestors().take_while(|p| *p != dir) {
                    fs::set_permissions(subdir, fs::Permissions::from_mode(0o755))
                        .map_err(|_| BAD_TEMP)?;
                }
            }
        }
    }
    Ok(format!("sha256:{:x}", hash.finalize()))
}

pub fn snapshot_id(root: &Path, spec: &ContainerSpec) -> Result<String, String> {
    snapshot(root, spec, None, &configured_host()?)
}

/// Validate policy and all project inputs without contacting a container engine.
pub fn validate(
    policy: &ContainerPolicy,
    root: &Path,
    spec: &ContainerSpec,
) -> Result<String, String> {
    policy.check(&spec.image)?;
    snapshot_id(root, spec)
}

/// Called when enabling a local policy. This never contacts Docker.
pub(crate) fn validate_settings(policy: &ContainerPolicy, root: &Path) -> Result<(), String> {
    let first = policy
        .allowed_images
        .first()
        .ok_or("Approve at least one local image ID")?;
    policy.check(first)?;
    project_root(root).map(|_| ())
}

struct Scratch {
    base: PathBuf,
    name: String,
}

impl Scratch {
    fn new() -> Result<Self, String> {
        Self::in_directory(&std::env::temp_dir())
    }

    fn in_directory(temp: &Path) -> Result<Self, String> {
        let temp = fs::canonicalize(temp).map_err(|_| BAD_TEMP)?;
        let name = format!(
            "prospector-{:016x}-{:016x}",
            RandomState::new().hash_one(std::process::id()),
            RandomState::new().hash_one(Instant::now())
        );
        let base = project_root(&temp)?.join(&name);
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&base).map_err(|_| BAD_TEMP)?;
        let scratch = Self { base, name };
        fs::create_dir(scratch.base.join("client")).map_err(|_| BAD_TEMP)?;
        fs::create_dir(scratch.input()).map_err(|_| BAD_TEMP)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(scratch.input(), fs::Permissions::from_mode(0o755))
                .map_err(|_| BAD_TEMP)?;
        }
        Ok(scratch)
    }

    fn input(&self) -> PathBuf {
        self.base.join("input")
    }

    fn mount(&self) -> Result<String, String> {
        let path = self.input();
        let source = path.to_str().ok_or(BAD_TEMP)?;
        #[cfg(windows)]
        let source = source.strip_prefix(r"\\?\").unwrap_or(source);
        if source.contains([',', '"', '\r', '\n']) {
            return Err(BAD_TEMP.into());
        }
        Ok(format!(
            "--mount=type=bind,src={source},dst=/workspace,readonly"
        ))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Only this process's freshly-created private directory can reach Drop.
        if let Err(error) = fs::remove_dir_all(&self.base) {
            eprintln!(
                "Failed to clean up temporary snapshot {} ({})",
                self.name,
                error.kind()
            );
        }
    }
}

#[cfg(windows)]
const LOCAL_HOST: &str = "npipe:////./pipe/docker_engine";
#[cfg(not(windows))]
const LOCAL_HOST: &str = "unix:///var/run/docker.sock";

// Only the local Prospector process can configure a different socket. Keep
// project files, Docker contexts and client requests out of this decision.
fn configured_host() -> Result<String, String> {
    let Some(path) = std::env::var_os("PROSPECTOR_DOCKER_SOCKET") else {
        return Ok(LOCAL_HOST.to_owned());
    };
    #[cfg(unix)]
    {
        socket_host(Path::new(&path))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err("PROSPECTOR_DOCKER_SOCKET is only available on Unix".into())
    }
}

#[cfg(unix)]
fn socket_host(path: &Path) -> Result<String, String> {
    const INVALID: &str = "Set PROSPECTOR_DOCKER_SOCKET to an absolute local socket path";
    let name = path.to_str().ok_or(INVALID)?;
    if !path.is_absolute()
        || name.contains(['?', '#', '%', '\\'])
        || name.chars().any(char::is_control)
        || name
            .split('/')
            .skip(1)
            .any(|s| matches!(s, "" | ".." | "."))
    {
        return Err(INVALID.into());
    }
    Ok(format!("unix://{name}"))
}

// Validate the actual local endpoint only at execution or diagnosis. The
// owner can still prepare and export a proposal when Docker is unavailable.
#[cfg(unix)]
fn local_endpoint(host: String) -> Result<String, String> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    const UNAVAILABLE: &str = "Choose an existing local Docker socket owned by you or root";
    let path = host.strip_prefix("unix://").ok_or(UNAVAILABLE)?;
    // Docker Desktop can install a system link into the user's home.
    let path = fs::canonicalize(path).map_err(|_| UNAVAILABLE)?;
    // SAFETY: geteuid has no arguments or failure mode.
    let uid = unsafe { libc::geteuid() };
    for (i, p) in path.ancestors().enumerate() {
        let meta = fs::symlink_metadata(p).map_err(|_| UNAVAILABLE)?;
        if meta.uid() != 0 && meta.uid() != uid {
            return Err(UNAVAILABLE.into());
        }
        if i == 0 {
            if !meta.file_type().is_socket() {
                return Err(UNAVAILABLE.into());
            }
        } else if !meta.is_dir() || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0) {
            return Err(
                "Docker socket directory must be private or protected by the sticky bit".into(),
            );
        }
    }
    socket_host(&path)
}

#[cfg(not(unix))]
fn local_endpoint(host: String) -> Result<String, String> {
    if host != LOCAL_HOST {
        return Err("Only the local Docker named pipe is supported".into());
    }
    Ok(host)
}

pub(crate) fn docker_configured() -> bool {
    docker_binary().is_ok() && configured_host().and_then(local_endpoint).is_ok()
}

// Never launch a binary or command shim from the experiment's source tree,
// Docker context, provider arguments, or the current working directory.
fn docker_binary() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let candidates = [r"C:\Program Files\Docker\Docker\resources\bin\docker.exe"];
    #[cfg(not(windows))]
    let candidates = [
        "/usr/bin/docker",
        "/usr/local/bin/docker",
        "/opt/homebrew/bin/docker",
        "/Applications/Docker.app/Contents/Resources/bin/docker",
    ];
    candidates
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .ok_or_else(|| "Docker CLI unavailable in a standard local installation directory".into())
}

fn docker_command(binary: &Path, scratch: &Scratch, host: &str) -> Command {
    let mut cmd = Command::new(binary);
    cmd.env_clear()
        .current_dir(&scratch.base)
        .arg("--host")
        .arg(host)
        .arg("--config")
        .arg(scratch.base.join("client"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
    }
    cmd
}

fn create_args(
    policy: &ContainerPolicy,
    spec: &ContainerSpec,
    scratch: &Scratch,
) -> Result<Vec<String>, String> {
    let mut args: Vec<_> = [
        "container",
        "create",
        "--pull=never",
        "--network=none",
        "--ipc=private",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges=true",
        "--security-opt=seccomp=builtin",
        "--read-only",
        "--no-healthcheck",
        "--log-driver=none",
        "--shm-size=16m",
        "--pids-limit=128",
        "--workdir=/workspace",
        "--env=HOME=/tmp",
        "--env=TMPDIR=/tmp",
        "--env=CARGO_TARGET_DIR=/tmp/target",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    args.extend([
        format!("--name={}", scratch.name),
        format!("--label=org.prospector.run={}", scratch.name),
        format!("--user={USER}"),
        format!("--tmpfs=/tmp:{TMPFS}"),
        format!("--cpus={}", policy.cpus),
        format!("--memory={}m", policy.memory_mib),
        format!("--memory-swap={}m", policy.memory_mib),
        scratch.mount()?,
        format!("--entrypoint={}", spec.argv[0]),
        "--".into(),
        spec.image.clone(),
    ]);
    args.extend_from_slice(&spec.argv[1..]);
    Ok(args)
}

struct Deadline<'a> {
    end: Instant,
    cancelled: &'a AtomicBool,
}

impl<'a> Deadline<'a> {
    fn new(cancelled: &'a AtomicBool, seconds: u64) -> Self {
        Self {
            end: Instant::now() + Duration::from_secs(seconds),
            cancelled,
        }
    }

    fn check(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::Acquire) {
            Err("Container experiment cancelled".into())
        } else if Instant::now() >= self.end {
            Err("Container experiment timed out".into())
        } else {
            Ok(())
        }
    }
}

// Continue draining both pipes after the cap. Otherwise the CLI can deadlock
// waiting for the experiment to finish writing a full pipe.
fn drain(mut pipe: impl Read, max: usize) -> io::Result<(String, bool)> {
    let mut retained = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        let n = pipe.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        let keep = n.min(max - retained.len());
        truncated |= n > keep;
        retained.extend_from_slice(&buffer[..keep]);
    }
    let mut text = String::from_utf8_lossy(&retained).into_owned();
    if text.len() > max {
        truncated = true;
        text.truncate(text.floor_char_boundary(max));
    }
    Ok((text, truncated))
}

struct Docker<'a> {
    binary: PathBuf,
    host: String,
    scratch: &'a Scratch,
}

impl DockerClient for Docker<'_> {
    fn invoke(
        &self,
        args: &[&str],
        deadline: &Deadline<'_>,
        max: usize,
    ) -> Result<ContainerOutput, String> {
        deadline.check()?;
        let started = Instant::now();
        let mut child = docker_command(&self.binary, self.scratch, &self.host)
            .args(args)
            .spawn()
            .map_err(|_| "Cannot start the local Docker CLI")?;
        let out = child.stdout.take().expect("piped Docker stdout");
        let err = child.stderr.take().expect("piped Docker stderr");
        let (Ok(stdout), Ok(stderr)) = (
            std::thread::Builder::new().spawn(move || drain(out, max)),
            std::thread::Builder::new().spawn(move || drain(err, max)),
        ) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cannot monitor Docker output".into());
        };
        let exit_code = loop {
            if let Err(reason) = deadline.check() {
                break Err(reason);
            }
            match child.try_wait() {
                Ok(Some(status)) if stdout.is_finished() && stderr.is_finished() => {
                    break status.code().ok_or_else(|| "Docker CLI terminated".into());
                }
                Ok(_) => std::thread::park_timeout(Duration::from_millis(25)),
                Err(_) => break Err("Cannot monitor Docker CLI".into()),
            }
        };
        // A plugin retaining a pipe must not hold a cancelled run open.
        if exit_code.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let exit_code = exit_code?;
        let out = stdout.join().ok().and_then(Result::ok);
        let err = stderr.join().ok().and_then(Result::ok);
        let (stdout, out_cut) = out.ok_or("Cannot read Docker stdout")?;
        let (stderr, err_cut) = err.ok_or("Cannot read Docker stderr")?;
        Ok(ContainerOutput {
            exit_code,
            stdout,
            stderr,
            truncated: out_cut || err_cut,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

trait DockerClient {
    fn invoke(
        &self,
        args: &[&str],
        deadline: &Deadline<'_>,
        max: usize,
    ) -> Result<ContainerOutput, String>;

    fn control(
        &self,
        args: &[&str],
        deadline: &Deadline<'_>,
        failure: &str,
    ) -> Result<String, String> {
        let response = self.invoke(args, deadline, CONTROL_BYTES)?;
        if response.exit_code != 0 || response.truncated {
            return Err(failure.into());
        }
        Ok(response.stdout)
    }

    fn check_runtime(&self, image: &str, deadline: &Deadline<'_>) -> Result<(), String> {
        let info = self.control(
            &["info", "--format", "{{json .}}"],
            deadline,
            "Local Docker daemon unavailable",
        )?;
        check_engine(&parse_json(&info)?)?;
        let inspected = self.control(
            &["image", "inspect", "--format", "{{json .}}", image],
            deadline,
            "Approved image unavailable locally. Automatic pulls are disabled",
        )?;
        check_image(&parse_json(&inspected)?, image)
    }

    fn inspect(&self, id: &str, deadline: &Deadline<'_>) -> Result<Value, String> {
        let info = self.control(
            &["container", "inspect", "--format", "{{json .}}", id],
            deadline,
            "Cannot inspect the experiment container",
        )?;
        parse_json(&info)
    }

    fn cleanup(&self, id: Option<&str>, name: &str) -> Result<(), String> {
        let keep_going = AtomicBool::new(false);
        let deadline = Deadline::new(&keep_going, 8);
        // If create was interrupted before returning an ID, look up only this
        // run's unique label. Never remove a pre-existing container by name.
        let recovered;
        let id = if let Some(id) = id {
            id
        } else {
            recovered = self.control(
                &[
                    "container",
                    "ls",
                    "--all",
                    "--quiet",
                    "--no-trunc",
                    &format!("--filter=label=org.prospector.run={name}"),
                ],
                &deadline,
                "Cannot locate the interrupted experiment",
            )?;
            if recovered.trim().is_empty() {
                return Ok(());
            }
            recovered.trim()
        };
        if !full_id(id) {
            return Err("Cannot confirm the experiment container ID".into());
        }
        self.control(
            &["container", "rm", "--force", "--volumes", id],
            &deadline,
            "Cannot remove the experiment container",
        )
        .map(|_| ())
    }
}

fn parse_json(raw: &str) -> Result<Value, String> {
    serde_json::from_str(raw).map_err(|_| "Malformed Docker response".into())
}

fn check_engine(info: &Value) -> Result<(), String> {
    if info["OSType"] != "linux"
        || ![
            "MemoryLimit",
            "SwapLimit",
            "CpuCfsPeriod",
            "CpuCfsQuota",
            "PidsLimit",
        ]
        .iter()
        .all(|field| info[*field] == true)
        || !info["SecurityOptions"].as_array().is_some_and(|items| {
            items.iter().any(|opt| {
                opt.as_str()
                    .is_some_and(|s| s.split(',').any(|f| f == "name=seccomp"))
            })
        })
    {
        return Err(
            "A Linux Docker engine with CPU, memory, swap, PID limits and seccomp is required"
                .into(),
        );
    }
    Ok(())
}

fn check_image(image: &Value, approved: &str) -> Result<(), String> {
    let volumes = &image["Config"]["Volumes"];
    if image["Config"]["Env"].as_array().is_some_and(|entries| {
        entries
            .iter()
            .any(|entry| entry.as_str().is_some_and(contains_credentials))
    }) {
        return Err("Use a local image without embedded credentials".into());
    }
    if image["Id"] != approved
        || image["Os"] != "linux"
        || !image["Config"].is_object()
        || !(volumes.is_null() || volumes.as_object().is_some_and(|map| map.is_empty()))
    {
        return Err("Expected the approved Linux image without declared writable volumes".into());
    }
    Ok(())
}

fn check_container(
    info: &Value,
    id: &str,
    run_name: &str,
    spec: &ContainerSpec,
    policy: &ContainerPolicy,
) -> Result<(), String> {
    let host = &info["HostConfig"];
    let memory = u64::from(policy.memory_mib) * ONE_MIB as u64;
    let mounts = info["Mounts"]
        .as_array()
        .ok_or("Missing Docker mount information")?;
    let options = host["SecurityOpt"]
        .as_array()
        .ok_or("Missing Docker security options")?;
    // Docker Desktop can translate the drive and parent directory into a
    // Linux VM path. The freshly generated directory and leaf must survive.
    let suffix = format!("/{run_name}/input");
    let correct_mount = mounts.len() == 1
        && mounts[0]["Type"] == "bind"
        && mounts[0]["Destination"] == "/workspace"
        && mounts[0]["RW"] == false
        && mounts[0]["Source"]
            .as_str()
            .is_some_and(|path| path.replace('\\', "/").ends_with(&suffix));
    let unexpected_access = [
        "CapAdd",
        "Devices",
        "DeviceRequests",
        "VolumesFrom",
        "GroupAdd",
    ]
    .iter()
    .any(|key| !host[*key].is_null() && host[*key] != serde_json::json!([]));
    let expected_args = &spec.argv[1..];
    if info["Id"] != id
        || info["Image"] != spec.image
        || info["State"]["Status"] != "created"
        || info["Config"]["User"] != USER
        || info["Config"]["WorkingDir"] != "/workspace"
        || info["Path"] != spec.argv[0]
        || !(info["Args"] == serde_json::json!(expected_args)
            || (expected_args.is_empty() && info["Args"].is_null()))
        || host["Privileged"] != false
        || host["NetworkMode"] != "none"
        || host["IpcMode"] != "private"
        || host["ReadonlyRootfs"] != true
        || host["LogConfig"]["Type"] != "none"
        || host["CapDrop"] != serde_json::json!(["ALL"])
        || !options.iter().any(|opt| opt == "no-new-privileges=true")
        || !options.iter().any(|opt| opt == "seccomp=builtin")
        || host["NanoCpus"] != u64::from(policy.cpus) * 1_000_000_000
        || host["Memory"] != memory
        || host["MemorySwap"] != memory
        || host["PidsLimit"] != 128
        || host["ShmSize"] != 16 * ONE_MIB
        || host["Tmpfs"] != serde_json::json!({"/tmp": TMPFS})
        || unexpected_access
        || !correct_mount
    {
        return Err(
            "Docker did not confirm the requested sandbox. No experiment was started".into(),
        );
    }
    Ok(())
}

fn check_exit(state: &Value, exit_code: i32) -> Result<(), String> {
    if state["OOMKilled"] == true {
        return Err("Container exceeded its memory limit".into());
    }
    if state["Status"] != "exited" || state["ExitCode"] != exit_code || state["Error"] != "" {
        return Err("Docker did not confirm the experiment exit status".into());
    }
    Ok(())
}

/// Check the local engine and image. No container is created here.
#[cfg(test)]
pub fn probe(policy: &ContainerPolicy, image: &str, cancelled: &AtomicBool) -> Result<(), String> {
    policy.check(image)?;
    let deadline = Deadline::new(cancelled, policy.timeout_secs.min(10));
    deadline.check()?;
    let scratch = Scratch::new()?;
    Docker {
        binary: docker_binary()?,
        host: local_endpoint(configured_host()?)?,
        scratch: &scratch,
    }
    .check_runtime(image, &deadline)
}

/// The expected snapshot comes from a previously authorized, immutable plan.
/// An error never falls back to a host process or another image.
pub fn run(
    policy: &ContainerPolicy,
    root: &Path,
    spec: &ContainerSpec,
    cancelled: &AtomicBool,
    expected_snapshot_id: &str,
) -> Result<ContainerOutput, String> {
    policy.check(&spec.image)?;
    let started = Instant::now();
    let deadline = Deadline::new(cancelled, policy.timeout_secs);
    deadline.check()?;
    let scratch = Scratch::new()?;
    let host = configured_host()?;
    if snapshot(root, spec, Some((&scratch.input(), &deadline)), &host)? != expected_snapshot_id {
        return Err("Container inputs changed. Review the new snapshot before running".into());
    }
    let docker = Docker {
        binary: docker_binary()?,
        host: local_endpoint(host)?,
        scratch: &scratch,
    };
    let mut output = run_container(&docker, &scratch, policy, spec, &deadline)?;
    output.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(output)
}

fn run_container(
    docker: &impl DockerClient,
    scratch: &Scratch,
    policy: &ContainerPolicy,
    spec: &ContainerSpec,
    deadline: &Deadline<'_>,
) -> Result<ContainerOutput, String> {
    docker.check_runtime(&spec.image, deadline)?;
    let args = create_args(policy, spec, scratch)?;
    let command: Vec<_> = args.iter().map(String::as_str).collect();
    let mut id = None;
    let result = (|| {
        let created = docker.invoke(&command, deadline, CONTROL_BYTES)?;
        if created.exit_code != 0 || created.truncated || !full_id(created.stdout.trim()) {
            return Err("Docker could not create the restricted experiment container".to_string());
        }
        let cid = id.insert(created.stdout.trim().to_owned()).as_str();
        if !created.stderr.trim().is_empty() {
            return Err(
                "Docker reported a warning during sandbox creation. Execution blocked".into(),
            );
        }
        check_container(
            &docker.inspect(cid, deadline)?,
            cid,
            &scratch.name,
            spec,
            policy,
        )?;
        let output = docker.invoke(
            &["container", "start", "--attach", cid],
            deadline,
            LOG_BYTES,
        )?;
        check_exit(&docker.inspect(cid, deadline)?["State"], output.exit_code)?;
        Ok(output)
    })();
    if let Err(reason) = docker.cleanup(id.as_deref(), &scratch.name) {
        let status = result.err().unwrap_or_else(|| "Experiment finished".into());
        return Err(format!(
            "{status}. {reason}. Check local container {}",
            scratch.name
        ));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    fn policy() -> ContainerPolicy {
        ContainerPolicy {
            enabled: true,
            allowed_images: vec![format!("sha256:{}", "a".repeat(64))],
            ..Default::default()
        }
    }

    fn spec() -> ContainerSpec {
        ContainerSpec {
            image: policy().allowed_images.remove(0),
            argv: vec!["/bin/sh".into(), "/workspace/tests/check.sh".into()],
            files: vec!["tests/check.sh".into()],
        }
    }

    #[test]
    fn opt_in_and_exact_image_id_are_required() {
        let default: ContainerPolicy = serde_json::from_str("{}").unwrap();
        assert_eq!(default, ContainerPolicy::default());
        assert_eq!(
            (default.cpus, default.memory_mib, default.timeout_secs),
            (2, 2048, 120)
        );
        let image = spec().image;
        assert!(
            probe(&default, &image, &AtomicBool::new(false))
                .unwrap_err()
                .contains("disabled")
        );
        let root = Scratch::new().unwrap();
        assert!(validate_settings(&policy(), &root.input()).is_ok());
        assert!(validate_settings(&policy(), Path::new(".")).is_err());
        for invalid in [
            "latest",
            "alpine:3.20",
            "sha256:abcdef",
            "--privileged",
            &image.to_uppercase(),
        ] {
            let mut allowed = policy();
            allowed.allowed_images.push(invalid.into());
            assert!(allowed.check(invalid).is_err());
            assert!(allowed.check(&image).is_err());
        }
        assert!(
            policy()
                .check(&format!("sha256:{}", "b".repeat(64)))
                .is_err()
        );
        for field in [
            "host",
            "command",
            "mounts",
            "env",
            "flags",
            "network",
            "privileged",
        ] {
            let mut config = serde_json::to_value(policy()).unwrap();
            config[field] = json!(true);
            assert!(serde_json::from_value::<ContainerPolicy>(config).is_err());
            let mut request = serde_json::to_value(spec()).unwrap();
            request[field] = json!(true);
            assert!(serde_json::from_value::<ContainerSpec>(request).is_err());
        }
    }

    #[test]
    fn out_of_range_limits_and_argv_are_rejected() {
        for (cpus, memory_mib, timeout_secs) in [
            (0, 64, 1),
            (9, 64, 1),
            (1, 63, 1),
            (1, 8193, 1),
            (1, 64, 0),
            (1, 64, 601),
        ] {
            let limits = ContainerPolicy {
                cpus,
                memory_mib,
                timeout_secs,
                ..policy()
            };
            assert!(limits.check(&spec().image).is_err());
        }
        for first in [
            "sh",
            "",
            "/",
            "/../sh",
            "/bin//sh",
            "--help",
            "C:\\bin\\cmd.exe",
        ] {
            let mut request = spec();
            request.argv[0] = first.into();
            assert!(check_spec(&request).is_err());
        }
        for extra in [
            "\0".to_owned(),
            "x".repeat(MAX_ARG_BYTES),
            "export GITHUB_TOKEN=example".into(),
        ] {
            let mut request = spec();
            request.argv.push(extra);
            assert!(check_spec(&request).is_err());
        }
    }

    #[test]
    fn input_names_must_be_explicit_portable_and_nonsensitive() {
        for name in [
            "",
            "/tmp/a",
            "C:/a",
            "a:b",
            "dir\\outside",
            "../dir",
            "dir/../outside",
            "./a",
            "abc//d",
            "src/*",
            "NUL.txt",
            "LPT1",
            "prn .exe",
            "src/CON",
            "src/.. /a",
            "folder./f",
            ".env",
            ".git/config",
            ".ssh/id_rsa",
            ".prospector/state.json",
            "id_ed25519",
            "data.PEM",
            "secret.json",
            "api-key.txt",
            "prod/credentials",
            "kubeconfig",
            "docker.sock",
            "token.txt",
        ] {
            let request = ContainerSpec {
                files: vec![name.into()],
                ..spec()
            };
            assert!(check_spec(&request).is_err(), "{name}");
        }
        let mut duplicates = spec();
        duplicates.files.push("Tests/Check.sh".into());
        assert!(check_spec(&duplicates).is_err());
        let mut too_many = spec();
        too_many.files = (0..=MAX_FILES).map(|i| format!("file{i}")).collect();
        assert!(check_spec(&too_many).is_err());
        for name in [
            "src/main.rs",
            "Cargo.toml",
            "ci/test_parser.py",
            "fixtures/run 01.csv",
        ] {
            let request = ContainerSpec {
                files: vec![name.into()],
                ..spec()
            };
            assert!(check_spec(&request).is_ok(), "{name}");
        }
    }

    #[test]
    fn directories_hard_links_keys_and_binary_data_cannot_enter_a_snapshot() {
        let root = Scratch::new().unwrap();
        let path = root.input().join("fixture.txt");
        let request = ContainerSpec {
            files: vec!["fixture.txt".into()],
            ..spec()
        };
        let validate_file = || validate(&policy(), &root.input(), &request);
        assert!(validate_file().is_err());
        fs::create_dir(&path).unwrap();
        assert!(validate_file().is_err());
        fs::remove_dir(&path).unwrap();
        for bytes in [
            vec![255],
            vec![0],
            b"-----BEGIN RSA PRIVATE KEY-----".to_vec(),
            b"OPENAI_API_KEY=example".to_vec(),
            vec![b'a'; ONE_MIB + 1],
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(validate_file().is_err());
        }
        fs::write(&path, "ok").unwrap();
        validate_file().unwrap();
        fs::hard_link(&path, root.base.join("other.txt")).unwrap();
        assert!(validate_file().is_err());
    }

    #[test]
    fn aggregate_limit_and_deadline_are_enforced_during_staging() {
        let root = Scratch::new().unwrap();
        let staged = Scratch::new().unwrap();
        let request = ContainerSpec {
            files: (1..=9).map(|n| format!("{n}.csv")).collect(),
            ..spec()
        };
        let data = vec![b'x'; ONE_MIB];
        for filename in &request.files {
            fs::write(root.input().join(filename), &data).unwrap();
        }
        let flag = AtomicBool::new(false);
        let deadline = Deadline::new(&flag, 0);
        let error = snapshot(
            &root.input(),
            &request,
            Some((&staged.input(), &deadline)),
            LOCAL_HOST,
        )
        .unwrap_err();
        assert!(error.contains("timed out"));
        assert!(staged.input().read_dir().unwrap().next().is_none());
        assert!(
            validate(&policy(), &root.input(), &request)
                .unwrap_err()
                .contains("8 MiB")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_system_aliases_allow_inspection_without_following_project_links() {
        use std::os::unix::fs::symlink;
        for (alias, target) in [("/var", "/private/var"), ("/tmp", "/private/tmp")] {
            assert_eq!(project_root(Path::new(alias)).unwrap(), Path::new(target));
        }
        let scratch = Scratch::in_directory(Path::new("/tmp")).unwrap();
        let alias = Path::new("/tmp").join(&scratch.name);
        fs::write(scratch.input().join("limit.txt"), "29 ms").unwrap();
        assert_eq!(
            inspect_source(&alias.join("input"), "limit.txt").unwrap(),
            "29 ms"
        );
        symlink(scratch.input(), alias.join("redirect")).unwrap();
        assert!(inspect_source(&alias.join("redirect"), "limit.txt").is_err());
        assert!(project_root(&alias.join("input/..")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_files_directories_roots_and_sockets_are_rejected() {
        use std::os::unix::{fs::symlink, net::UnixListener};
        // The default macOS temp path can exceed sockaddr_un's path capacity.
        let root = Scratch::in_directory(Path::new("/tmp")).unwrap();
        let dir = root.base.join("other");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("check.sh"), "exit 0").unwrap();
        let tests = root.input().join("tests");
        symlink(&dir, &tests).unwrap();
        assert!(validate_settings(&policy(), &tests).is_err());
        assert!(snapshot_id(&root.input(), &spec()).is_err());
        fs::remove_file(&tests).unwrap();
        fs::create_dir(&tests).unwrap();
        symlink(dir.join("check.sh"), tests.join("check.sh")).unwrap();
        assert!(snapshot_id(&root.input(), &spec()).is_err());
        let original = fs::metadata(dir.join("check.sh")).unwrap();
        assert!(open_input(&tests.join("check.sh"), &original).is_err());
        fs::remove_file(tests.join("check.sh")).unwrap();
        let _listener = UnixListener::bind(tests.join("check.sh")).unwrap();
        assert!(snapshot_id(&root.input(), &spec()).is_err());
    }

    #[test]
    fn only_approved_manifest_and_bytes_are_staged_then_cleaned_up() {
        let root = Scratch::new().unwrap();
        let file = root.input().join("tests").join("check.sh");
        fs::create_dir(root.input().join("tests")).unwrap();
        fs::write(&file, "exit 7").unwrap();
        fs::write(root.input().join("ignored.txt"), "other").unwrap();
        let approved = snapshot_id(&root.input(), &spec()).unwrap();
        assert!(image_id(&approved));
        let staged = Scratch::new().unwrap();
        let staged_path = staged.input();
        let flag = AtomicBool::new(false);
        let deadline = Deadline::new(&flag, 15);
        assert_eq!(
            snapshot(
                &root.input(),
                &spec(),
                Some((&staged_path, &deadline)),
                &configured_host().unwrap()
            )
            .unwrap(),
            approved
        );
        assert!(!staged_path.join("ignored.txt").exists());
        let mut modified = spec();
        modified.argv.push("different".into());
        assert_ne!(snapshot_id(&root.input(), &modified).unwrap(), approved);
        fs::write(&file, "exit 0").unwrap();
        assert_eq!(
            fs::read_to_string(staged_path.join("tests").join("check.sh")).unwrap(),
            "exit 7"
        );
        let err = run(
            &policy(),
            &root.input(),
            &spec(),
            &AtomicBool::new(false),
            &approved,
        )
        .unwrap_err();
        assert!(err.contains("changed"), "{err}");
        drop(staged);
        assert!(!staged_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn explicit_local_socket_is_bound_to_approval_and_checked_at_execution() {
        use std::os::unix::net::UnixListener;
        for bad in [
            "",
            "relative",
            "tcp://localhost:1234",
            "unix:///run/docker.sock",
            "//host/run/docker.sock",
            "/tmp/../docker.sock",
            "/tmp/%2F",
            "/tmp/a?b",
            "/tmp/#foo",
            "/tmp/abc\n",
        ] {
            assert!(socket_host(Path::new(bad)).is_err(), "{bad:?}");
        }
        let root = Scratch::in_directory(Path::new("/tmp")).unwrap();
        let path = root.base.join("docker.sock");
        let host = socket_host(&path).unwrap();
        let request = ContainerSpec {
            files: vec![],
            ..spec()
        };
        let approved = snapshot(&root.input(), &request, None, &host).unwrap();
        assert_ne!(
            approved,
            snapshot(&root.input(), &request, None, LOCAL_HOST).unwrap()
        );
        assert_ne!(
            approved,
            snapshot(
                &root.input(),
                &request,
                None,
                "unix:///run/user/1/docker.sock"
            )
            .unwrap()
        );
        assert!(local_endpoint(host.clone()).is_err());
        assert!(local_endpoint("tcp://localhost:1234".into()).is_err());
        fs::write(&path, "test").unwrap();
        assert!(local_endpoint(host.clone()).is_err());
        fs::remove_file(&path).unwrap();
        let _socket = UnixListener::bind(&path).unwrap();
        let endpoint = local_endpoint(host.clone()).unwrap();
        assert_eq!(endpoint, host);
        let cmd = docker_command(Path::new("docker"), &root, &endpoint);
        assert_eq!(cmd.get_args().nth(1), Some(std::ffi::OsStr::new(&host)));
    }

    #[test]
    fn docker_flags_and_environment_are_separate_from_inline_script_arguments() {
        let scratch = Scratch::new().unwrap();
        let binary = Path::new("test-docker-binary");
        let cmd = docker_command(binary, &scratch, LOCAL_HOST);
        assert_eq!(cmd.get_program(), binary);
        assert_eq!(cmd.get_current_dir(), Some(scratch.base.as_path()));
        assert!(cmd.get_envs().all(|(key, _)| key == "SystemRoot"));
        let cli: Vec<_> = cmd.get_args().collect();
        assert_eq!(cli[0], "--host");
        assert_eq!(cli[1], LOCAL_HOST);
        assert_eq!(cli[2], "--config");
        assert_eq!(cli[3], scratch.base.join("client"));
        let request = ContainerSpec {
            argv: [
                "/usr/bin/python3",
                "-c",
                "print('ok')",
                "--network=host",
                "--privileged",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            files: vec![],
            ..spec()
        };
        validate(&policy(), &scratch.input(), &request).unwrap();
        let args = create_args(&policy(), &request, &scratch).unwrap();
        let end = args.iter().position(|item| item == "--").unwrap();
        let opts = &args[..end];
        assert_eq!(opts[0], "container");
        assert_eq!(opts[1], "create");
        for flag in [
            "--pull=never",
            "--network=none",
            "--ipc=private",
            "--user=65534:65534",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges=true",
            "--security-opt=seccomp=builtin",
            "--read-only",
            "--no-healthcheck",
            "--log-driver=none",
            "--pids-limit=128",
            "--cpus=2",
            "--memory=2048m",
            "--memory-swap=2048m",
            "--entrypoint=/usr/bin/python3",
            "--tmpfs=/tmp:rw,nosuid,nodev,size=128m,mode=1777",
        ] {
            assert!(opts.iter().any(|arg| arg == flag), "{flag}");
        }
        assert!(
            !opts
                .iter()
                .any(|arg| arg == "--privileged" || arg == "--network=host")
        );
        let mounts: Vec<_> = opts.iter().filter(|s| s.starts_with("--mount")).collect();
        assert_eq!(mounts.len(), 1);
        assert_eq!(*mounts[0], scratch.mount().unwrap());
        assert!(mounts[0].ends_with(",dst=/workspace,readonly"));
        assert_eq!(args[end + 1], request.image);
        assert_eq!(args[end + 2..], request.argv[1..]);
    }

    #[test]
    fn cancellation_timeout_and_output_bounds_apply_before_execution() {
        let cancelled = AtomicBool::new(true);
        assert!(
            probe(&policy(), &spec().image, &cancelled)
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(
            run(&policy(), Path::new("."), &spec(), &cancelled, "unused")
                .unwrap_err()
                .contains("cancelled")
        );
        cancelled.store(false, Ordering::Release);
        assert!(
            Deadline::new(&cancelled, 0)
                .check()
                .unwrap_err()
                .contains("timed out")
        );
        let mut stream = io::Cursor::new(vec![b'a'; LOG_BYTES * 4]);
        let (output, cut) = drain(&mut stream, LOG_BYTES).unwrap();
        assert!(cut);
        assert_eq!(output.len(), LOG_BYTES);
        assert_eq!(stream.position(), (LOG_BYTES * 4) as u64);
        assert_eq!(drain("👋!".as_bytes(), 2).unwrap(), (String::new(), true));
        assert_eq!(drain(&[0xff; 8][..], 4).unwrap(), ("�".to_string(), true));
        assert_eq!(
            drain("ok".as_bytes(), 2).unwrap(),
            ("ok".to_string(), false)
        );
    }

    fn engine() -> Value {
        json!({
            "OSType":"linux","SecurityOptions":["name=seccomp,profile=builtin"],
            "MemoryLimit":true,"SwapLimit":true,"CpuCfsPeriod":true,"CpuCfsQuota":true,"PidsLimit":true
        })
    }

    fn image() -> Value {
        json!({"Id":spec().image,"Os":"linux","Config":{"Volumes":null}})
    }

    fn created(name: &str) -> Value {
        json!({
            "Id":"c".repeat(64), "Image":spec().image, "State":{"Status":"created"},
            "Path":"/bin/sh","Args":["/workspace/tests/check.sh"],
            "Config":{"User":"65534:65534","WorkingDir":"/workspace"},
            "HostConfig":{
                "Privileged":false,"NetworkMode":"none","IpcMode":"private","ReadonlyRootfs":true,
                "LogConfig":{"Type":"none"},"CapDrop":["ALL"],
                "SecurityOpt":["no-new-privileges=true","seccomp=builtin"],
                "NanoCpus":2_000_000_000u64,"Memory":2_147_483_648u64,"MemorySwap":2_147_483_648u64,
                "PidsLimit":128,"ShmSize":16_777_216,"Tmpfs":{"/tmp":"rw,nosuid,nodev,size=128m,mode=1777"}
            },
            "Mounts":[{"Type":"bind","Destination":"/workspace","Source":format!("/tmp/{name}/input"),"RW":false}]
        })
    }

    #[test]
    fn malformed_and_underconstrained_docker_responses_fail_closed() {
        assert!(parse_json("warning\n{}").is_err());
        check_engine(&engine()).unwrap();
        for key in [
            "OSType",
            "MemoryLimit",
            "SwapLimit",
            "CpuCfsPeriod",
            "CpuCfsQuota",
            "PidsLimit",
            "SecurityOptions",
        ] {
            let mut missing = engine();
            missing[key] = Value::Null;
            assert!(check_engine(&missing).is_err(), "{key}");
        }
        check_image(&image(), &spec().image).unwrap();
        assert!(check_image(&image(), "wrong").is_err());
        let mut volume = image();
        volume["Config"]["Volumes"] = json!({"/state":{}});
        assert!(check_image(&volume, &spec().image).is_err());
        let mut credential = image();
        credential["Config"]["Env"] = json!(["AWS_SECRET_ACCESS_KEY=example"]);
        assert!(check_image(&credential, &spec().image).is_err());
        let id = "c".repeat(64);
        check_container(&created("expected"), &id, "expected", &spec(), &policy()).unwrap();
        let mut extra_access = created("expected");
        extra_access["HostConfig"]["CapAdd"] = json!(["SYS_ADMIN"]);
        assert!(check_container(&extra_access, &id, "expected", &spec(), &policy()).is_err());
        for path in [
            "/Config/User",
            "/Args",
            "/HostConfig/NetworkMode",
            "/HostConfig/Privileged",
            "/HostConfig/ReadonlyRootfs",
            "/HostConfig/CapDrop",
            "/HostConfig/SecurityOpt",
            "/HostConfig/NanoCpus",
            "/HostConfig/Memory",
            "/HostConfig/PidsLimit",
            "/HostConfig/Tmpfs",
            "/Mounts/0/RW",
            "/Mounts/0/Source",
        ] {
            let mut modified = created("expected");
            *modified.pointer_mut(path).unwrap() = Value::Null;
            assert!(
                check_container(&modified, &id, "expected", &spec(), &policy()).is_err(),
                "{path}"
            );
        }
        assert!(check_exit(&json!({"Status":"running"}), 0).is_err());
        assert!(
            check_exit(&json!({"OOMKilled":true}), 137)
                .unwrap_err()
                .contains("memory")
        );
    }

    struct SimulatedDocker(RefCell<VecDeque<(&'static str, String)>>);

    impl DockerClient for SimulatedDocker {
        fn invoke(
            &self,
            args: &[&str],
            deadline: &Deadline<'_>,
            max: usize,
        ) -> Result<ContainerOutput, String> {
            deadline.check()?;
            let (expected, stdout) = self
                .0
                .borrow_mut()
                .pop_front()
                .expect("unexpected Docker command");
            assert!(
                args.join(" ").starts_with(expected),
                "{args:?} vs {expected}"
            );
            if stdout == "cancel" {
                deadline.cancelled.store(true, Ordering::Release);
                return Err(deadline.check().unwrap_err());
            }
            let attached = args.starts_with(&["container", "start", "--attach"]);
            if attached {
                assert_eq!(max, LOG_BYTES);
            }
            if args.starts_with(&["container", "rm"]) {
                assert_eq!(
                    args,
                    &["container", "rm", "--force", "--volumes", &"c".repeat(64)]
                );
            }
            Ok(ContainerOutput {
                stdout,
                stderr: String::new(),
                exit_code: if attached { 7 } else { 0 },
                truncated: false,
                elapsed_ms: 1,
            })
        }
    }

    #[test]
    fn lifecycle_preserves_nonzero_exits_and_cleans_up_after_cancellation_or_denial() {
        for case in ["exit", "cancel_create", "cancel_start", "bad_mount"] {
            let scratch = Scratch::new().unwrap();
            let mut queue = VecDeque::from([
                ("info", engine().to_string()),
                ("image inspect", image().to_string()),
            ]);
            if case == "cancel_create" {
                queue.push_back(("container create", "cancel".into()));
                queue.push_back((
                    "container ls --all --quiet --no-trunc --filter=label=org.prospector.run=",
                    "c".repeat(64),
                ));
            } else {
                queue.push_back(("container create", "c".repeat(64)));
                let mut inspection = created(&scratch.name);
                inspection["Mounts"][0]["RW"] = json!(case == "bad_mount");
                queue.push_back(("container inspect", inspection.to_string()));
                if case == "cancel_start" {
                    queue.push_back(("container start --attach", "cancel".into()));
                } else if case == "exit" {
                    queue.push_back(("container start --attach", "observed".into()));
                    queue.push_back(("container inspect", json!({"State":{"Status":"exited","ExitCode":7,"Error":"","OOMKilled":false}}).to_string()));
                }
            }
            queue.push_back(("container rm", String::new()));
            let docker = SimulatedDocker(RefCell::new(queue));
            let cancelled = AtomicBool::new(false);
            let result = run_container(
                &docker,
                &scratch,
                &policy(),
                &spec(),
                &Deadline::new(&cancelled, 10),
            );
            match case {
                "exit" => {
                    let output = result.unwrap();
                    assert_eq!(output.exit_code, 7);
                    assert_eq!(output.stdout, "observed");
                }
                "bad_mount" => assert!(result.unwrap_err().contains("sandbox")),
                _ => assert!(result.unwrap_err().contains("cancelled")),
            }
            assert!(docker.0.borrow().is_empty(), "missed cleanup for {case}");
        }
    }

    #[test]
    #[ignore = "requires explicitly approved local Linux Docker image with /bin/sh and core utilities"]
    fn live_local_docker_sandbox() {
        let image =
            std::env::var("PROSPECTOR_TEST_IMAGE_ID").expect("set the full local sha256 image ID");
        let policy = ContainerPolicy {
            enabled: true,
            allowed_images: vec![image.clone()],
            ..Default::default()
        };
        let root = Scratch::new().unwrap();
        fs::create_dir(root.input().join("tests")).unwrap();
        fs::write(
            root.input().join("tests").join("check.sh"),
            r#"set -eu
test "$(id -u)" = 65534
test ! -w /workspace
test ! -w /etc
test ! -e /workspace/ignored.txt
test ! -e /var/run/docker.sock
test "$(ls /sys/class/net)" = lo
test -w /tmp
grep -Eq '^NoNewPrivs:[[:space:]]+1$' /proc/self/status
grep -Eq '^CapEff:[[:space:]]+0+$' /proc/self/status
printf 'confirmed'
exit 7
"#,
        )
        .unwrap();
        fs::write(root.input().join("ignored.txt"), "omitted").unwrap();
        let request = ContainerSpec { image, ..spec() };
        let approved = validate(&policy, &root.input(), &request).unwrap();
        let output = run(
            &policy,
            &root.input(),
            &request,
            &AtomicBool::new(false),
            &approved,
        )
        .unwrap();
        assert_eq!(output.exit_code, 7, "{}", output.stderr);
        assert_eq!(output.stdout, "confirmed");
    }
}
