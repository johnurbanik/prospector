//! Private workspaces. Each commit replaces a session and its retry receipts
//! together, with an exclusive lock on a stable sibling for all writers.

use prospector_core::elicitation::ElicitationSessionState as Session;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
};

const MAX_RECEIPTS: usize = 32;
#[cfg(any(not(unix), test))]
const STATE: &str = "state.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub(crate) enum StoreError {
    InvalidId,
    InvalidToken,
    TokenConflict,
    NotFound,
    UnsafePath,
    Corrupt,
    UnsupportedVersion,
    Busy,
    Stale { current_revision: u64 },
    Io,
}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            _ => Self::Io,
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Entry {
    pub id: String,
    pub goal: String,
    pub revision: u64,
    pub updated: u64,
}

#[derive(Debug)]
pub(crate) struct Saved {
    pub state: Session,
    pub replayed: bool,
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && lowercase_hex(id)
}

fn lowercase_hex(input: &str) -> bool {
    input
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn check_token(token: &str) -> Result<(), StoreError> {
    if token.trim().is_empty() || token.len() > 256 || token.chars().any(char::is_control) {
        return Err(StoreError::InvalidToken);
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    token: String,
    digest: String,
}

impl Receipt {
    fn new(token: &str, request: &Value) -> Result<Self, StoreError> {
        check_token(token)?;
        // serde_json's default ordered map makes object key order immaterial.
        let bytes = serde_json::to_vec(request).map_err(|_| StoreError::Corrupt)?;
        Ok(Self {
            token: token.into(),
            digest: format!("{:x}", Sha256::digest(bytes)),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    // Legacy session readers can still consume state.json directly.
    #[serde(flatten)]
    state: Session,
    #[serde(default)]
    operation_receipts: Vec<Receipt>,
}

impl Stored {
    fn contains(&self, receipt: &Receipt) -> Result<bool, StoreError> {
        match self
            .operation_receipts
            .iter()
            .find(|r| r.token == receipt.token)
        {
            None => Ok(false),
            Some(old) if old.digest == receipt.digest => Ok(true),
            Some(_) => Err(StoreError::TokenConflict),
        }
    }

    fn commit(mut self, dir: &Directory, receipt: Receipt) -> Result<Saved, StoreError> {
        if self.state.decisions.version != 1 {
            return Err(StoreError::UnsupportedVersion);
        }
        if self.operation_receipts.len() == MAX_RECEIPTS {
            self.operation_receipts.remove(0);
        }
        self.operation_receipts.push(receipt);
        let mut bytes = serde_json::to_vec_pretty(&self).map_err(|_| StoreError::Corrupt)?;
        bytes.push(b'\n');
        dir.replace(&bytes)?;
        Ok(Saved {
            state: self.state,
            replayed: false,
        })
    }
}

pub(crate) struct Store {
    root: PathBuf,
}

impl Store {
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn local() -> Result<Self, StoreError> {
        let root = match std::env::var_os("PROSPECTOR_WORKSPACES") {
            // CLI, Studio and MCP can have different working directories.
            // Never place private state inside an arbitrary launch directory.
            Some(root) if !Path::new(&root).is_absolute() => return Err(StoreError::UnsafePath),
            Some(root) => PathBuf::from(root),
            None => std::env::home_dir()
                .ok_or(StoreError::Io)?
                .join(".prospector/workspaces"),
        };
        Ok(Self { root })
    }

    /// A caller can retry a lost first response without a workspace scan.
    pub(crate) fn id_for(token: &str) -> Result<String, StoreError> {
        check_token(token)?;
        Ok(format!("{:x}", Sha256::digest(token.as_bytes()))[..32].to_owned())
    }

    pub(crate) fn list(&self) -> Result<Vec<Entry>, StoreError> {
        let root = match Directory::open(self.root()) {
            Ok(root) => root,
            Err(StoreError::NotFound) => return Ok(vec![]),
            Err(err) => return Err(err),
        };
        let mut entries = Vec::new();
        for id in root.ids()? {
            // Skip incomplete, unsafe or damaged workspaces. Opening by ID
            // gives the user the specific error without hiding healthy peers.
            let Ok(dir) = root.child(&id, false) else {
                continue;
            };
            let Ok((stored, updated)) = read_state(&dir, &id) else {
                continue;
            };
            entries.push(Entry {
                id,
                goal: stored.state.goal,
                revision: stored.state.revision,
                updated,
            });
        }
        entries.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
        Ok(entries)
    }

    pub(crate) fn read(&self, id: &str) -> Result<Session, StoreError> {
        Ok(self.load(id)?.state)
    }

    fn load(&self, id: &str) -> Result<Stored, StoreError> {
        if !valid_id(id) {
            return Err(StoreError::InvalidId);
        }
        let root = Directory::open(self.root())?;
        let dir = root.child(id, false)?;
        Ok(read_state(&dir, id)?.0)
    }

    /// Early retry check. The writer repeats this under the lock.
    pub(crate) fn replay(
        &self,
        id: &str,
        token: &str,
        request: &Value,
    ) -> Result<Option<Session>, StoreError> {
        let receipt = Receipt::new(token, request)?;
        let stored = self.load(id)?;
        Ok(stored.contains(&receipt)?.then_some(stored.state))
    }

    pub(crate) fn create(
        &self,
        mut state: Session,
        token: &str,
        request: &Value,
    ) -> Result<Saved, StoreError> {
        let receipt = Receipt::new(token, request)?;
        let id = Self::id_for(token)?;
        create_dir(self.root(), true)?;
        let root = Directory::open(self.root())?;
        let dir = root.child(&id, true)?;
        let _lock = dir.lock()?;
        match read_state(&dir, &id) {
            Ok((stored, _)) if stored.contains(&receipt)? => {
                return Ok(Saved {
                    state: stored.state,
                    replayed: true,
                });
            }
            Ok(_) => return Err(StoreError::TokenConflict),
            Err(StoreError::NotFound) => {}
            Err(err) => return Err(err),
        }
        state.decisions.workspace_id = id;
        // An imported history retains its watermark and gets fresh receipts.
        state.revision = state.revision.max(1);
        Stored {
            state,
            operation_receipts: vec![],
        }
        .commit(&dir, receipt)
    }

    pub(crate) fn save(
        &self,
        id: &str,
        expected: u64,
        mut state: Session,
        token: &str,
        request: &Value,
    ) -> Result<Saved, StoreError> {
        if !valid_id(id) || state.decisions.workspace_id != id {
            return Err(StoreError::InvalidId);
        }
        let receipt = Receipt::new(token, request)?;
        let root = Directory::open(self.root())?;
        let dir = root.child(id, false)?;
        let _lock = dir.lock()?;
        let (mut stored, _) = read_state(&dir, id)?;
        if stored.contains(&receipt)? {
            return Ok(Saved {
                state: stored.state,
                replayed: true,
            });
        }
        if stored.state.revision != expected {
            return Err(StoreError::Stale {
                current_revision: stored.state.revision,
            });
        }
        state.revision = expected.checked_add(1).ok_or(StoreError::Corrupt)?;
        stored.state = state;
        stored.commit(&dir, receipt)
    }

    pub(crate) fn save_batch(
        &self,
        id: &str,
        expected: u64,
        state: Session,
        token: &str,
        request: &Value,
    ) -> Result<Saved, StoreError> {
        if !valid_id(id) || state.decisions.workspace_id != id {
            return Err(StoreError::InvalidId);
        }
        let receipt = Receipt::new(token, request)?;
        let root = Directory::open(self.root())?;
        let dir = root.child(id, false)?;
        let _lock = dir.lock()?;
        let (mut stored, _) = read_state(&dir, id)?;
        if stored.contains(&receipt)? {
            return Ok(Saved {
                state: stored.state,
                replayed: true,
            });
        }
        if stored.state.revision != expected {
            return Err(StoreError::Stale {
                current_revision: stored.state.revision,
            });
        }
        if state.revision <= expected {
            return Err(StoreError::Corrupt);
        }
        stored.state = state;
        stored.commit(&dir, receipt)
    }
}

fn create_dir(path: &Path, recursive: bool) -> Result<(), StoreError> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.recursive(recursive).create(path) {
        Ok(()) => Ok(()),
        // Directory::open checks the type and rejects links in either case.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn check_type(meta: &fs::Metadata, directory: bool) -> Result<(), StoreError> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(StoreError::UnsafePath);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !directory && meta.nlink() > 1 {
            return Err(StoreError::UnsafePath);
        }
    }
    if (directory && meta.is_dir()) || (!directory && meta.is_file()) {
        Ok(())
    } else {
        Err(StoreError::UnsafePath)
    }
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options
}

enum Kind {
    Directory,
    #[cfg(not(unix))]
    State,
    Lock,
}

fn open_checked(path: &Path, kind: Kind) -> Result<File, StoreError> {
    let directory = matches!(kind, Kind::Directory);
    let before = fs::symlink_metadata(path)?;
    check_type(&before, directory)?;
    let mut options = private_options();
    options.read(true).write(matches!(kind, Kind::Lock));
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        if !matches!(kind, Kind::State) {
            // Pin directory/lock names, but allow atomic replacement of state.
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
        }
        if directory {
            options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
        }
    }
    let file = options.open(path)?;
    let after = file.metadata()?;
    check_type(&after, directory)?;
    #[cfg(windows)]
    if !directory {
        use std::os::windows::io::AsRawHandle;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns the handle and info is writable for the call.
        // Stable MetadataExt lacks a hard-link count.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(StoreError::Io);
        }
        if info.nNumberOfLinks > 1 {
            return Err(StoreError::UnsafePath);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // A concurrent state rename is allowed, so compare the open handle
        // with the current path as well if it differs from the initial stat.
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            let current = fs::symlink_metadata(path)?;
            check_type(&current, directory)?;
            if (after.dev(), after.ino()) != (current.dev(), current.ino()) {
                return Err(StoreError::UnsafePath);
            }
        }
    }
    Ok(file)
}

/// Windows pins the name by denying delete sharing. Unix uses relative
/// operations on the inspected directory handle.
struct Directory {
    #[cfg(unix)]
    handle: File,
    #[cfg(not(unix))]
    _handle: File,
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    path: PathBuf,
}

impl Directory {
    fn open(path: &Path) -> Result<Self, StoreError> {
        // A trailing slash can otherwise make lstat follow a directory link.
        let normalized = path.components().collect::<PathBuf>();
        let file = open_checked(&normalized, Kind::Directory)?;
        Ok(Self {
            #[cfg(unix)]
            handle: file,
            #[cfg(not(unix))]
            _handle: file,
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            path: normalized,
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn ids(&self) -> Result<Vec<String>, StoreError> {
        let mut ids = Vec::new();
        for item in fs::read_dir(&self.path)? {
            if let Some(id) = item?.file_name().to_str()
                && valid_id(id)
            {
                ids.push(id.to_owned());
            }
        }
        Ok(ids)
    }
}

#[cfg(not(unix))]
impl Directory {
    fn child(&self, id: &str, create: bool) -> Result<Self, StoreError> {
        let path = self.path.join(id);
        if create {
            create_dir(&path, false)?;
        }
        Self::open(&path)
    }

    fn lock(&self) -> Result<File, StoreError> {
        try_lock(&self.path.join(STATE))
    }

    fn state(&self) -> Result<File, StoreError> {
        open_checked(&self.path.join(STATE), Kind::State)
    }

    fn replace(&self, bytes: &[u8]) -> Result<(), StoreError> {
        atomic_write(&self.path.join(STATE), bytes).map_err(|_| StoreError::Io)
    }
}

#[cfg(unix)]
mod relative {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::os::fd::{AsRawFd, FromRawFd};

    impl Directory {
        // Only fixed names and validated single-component IDs reach openat.
        fn file(&self, name: &CStr, flags: libc::c_int) -> Result<File, StoreError> {
            let flags =
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY;
            // SAFETY: the descriptor is live. The mode argument is a promoted
            // integer for the variadic ABI, including macOS.
            let fd =
                unsafe { libc::openat(self.handle.as_raw_fd(), name.as_ptr(), flags, 0o600_u32) };
            if fd < 0 {
                let err = io::Error::last_os_error();
                return Err(match err.raw_os_error() {
                    Some(libc::ELOOP | libc::ENOTDIR) => StoreError::UnsafePath,
                    _ => err.into(),
                });
            }
            // SAFETY: successful openat returned a new owned descriptor.
            let file = unsafe { File::from_raw_fd(fd) };
            check_type(&file.metadata()?, flags & libc::O_DIRECTORY != 0)?;
            Ok(file)
        }

        pub(super) fn child(&self, id: &str, create: bool) -> Result<Self, StoreError> {
            if !valid_id(id) {
                return Err(StoreError::InvalidId);
            }
            let name = CString::new(id).map_err(|_| StoreError::InvalidId)?;
            if create {
                // SAFETY: name is a validated single component and self owns fd.
                if unsafe { libc::mkdirat(self.handle.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::AlreadyExists {
                        return Err(err.into());
                    }
                } else {
                    self.handle.sync_all()?;
                }
            }
            let handle = self.file(&name, libc::O_RDONLY | libc::O_DIRECTORY)?;
            Ok(Self {
                handle,
                #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                path: self.path.join(id),
            })
        }

        pub(super) fn lock(&self) -> Result<File, StoreError> {
            exclusive(self.file(c"state.json.lock", libc::O_RDWR | libc::O_CREAT)?)
        }

        pub(super) fn state(&self) -> Result<File, StoreError> {
            self.file(c"state.json", libc::O_RDONLY)
        }

        pub(super) fn replace(&self, bytes: &[u8]) -> Result<(), StoreError> {
            let name = CString::new(temp_name()).map_err(|_| StoreError::Io)?;
            let mut file = self.file(&name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
            let fd = self.handle.as_raw_fd();
            let result = file
                .write_all(bytes)
                .and_then(|()| file.sync_all())
                .and_then(|()| {
                    // SAFETY: the parent fd is borrowed for the whole transaction.
                    // Both names are terminated leaves in that same directory.
                    if unsafe { libc::renameat(fd, name.as_ptr(), fd, c"state.json".as_ptr()) } == 0
                    {
                        Ok(())
                    } else {
                        Err(io::Error::last_os_error())
                    }
                });
            if result.is_err() {
                // SAFETY: remove only the unpublished, exclusively created leaf.
                unsafe {
                    libc::unlinkat(fd, name.as_ptr(), 0);
                }
                return Err(StoreError::Io);
            }
            self.handle.sync_all().map_err(|_| StoreError::Io)
        }

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        pub(super) fn ids(&self) -> Result<Vec<String>, StoreError> {
            use std::os::fd::IntoRawFd;
            struct Stream(*mut libc::DIR);
            impl Drop for Stream {
                fn drop(&mut self) {
                    // SAFETY: only this instance owns the directory stream.
                    unsafe {
                        libc::closedir(self.0);
                    }
                }
            }

            // A new description has its own directory offset.
            let file = self.file(c".", libc::O_DIRECTORY | libc::O_RDONLY)?;
            // SAFETY: fdopendir takes ownership only when it succeeds.
            let stream = unsafe { libc::fdopendir(file.as_raw_fd()) };
            if stream.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let _ = file.into_raw_fd();
            let stream = Stream(stream);
            let mut ids = Vec::new();
            loop {
                // SAFETY: clear this thread's errno before readdir so null
                // distinguishes EOF from errors. Copy the name before advancing.
                unsafe {
                    #[cfg(target_os = "linux")]
                    let errno = libc::__errno_location();
                    #[cfg(target_os = "macos")]
                    let errno = libc::__error();
                    *errno = 0;
                    let item = libc::readdir(stream.0);
                    if item.is_null() {
                        return if *errno == 0 {
                            Ok(ids)
                        } else {
                            Err(StoreError::Io)
                        };
                    }
                    if let Ok(id) =
                        CStr::from_ptr(std::ptr::addr_of!((*item).d_name).cast()).to_str()
                        && valid_id(id)
                    {
                        ids.push(id.to_owned());
                    }
                }
            }
        }
    }
}

pub(crate) fn try_lock(target: &Path) -> Result<File, StoreError> {
    let mut name = target.as_os_str().to_owned();
    name.push(".lock");
    let path = PathBuf::from(name);
    let mut create = private_options();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        create.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    let file = match create.read(true).write(true).create_new(true).open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => open_checked(&path, Kind::Lock)?,
        Err(err) => return Err(err.into()),
    };
    exclusive(file)
}

fn exclusive(file: File) -> Result<File, StoreError> {
    // The OS releases the lock on close, including after a crash. Never unlink
    // this file, steal it based on age, or proceed when locking is unavailable.
    file.try_lock().map_err(|err| match err {
        TryLockError::WouldBlock => StoreError::Busy,
        TryLockError::Error(_) => StoreError::Io,
    })?;
    Ok(file)
}

fn read_state(dir: &Directory, id: &str) -> Result<(Stored, u64), StoreError> {
    let mut file = dir.state()?;
    let updated = file
        .metadata()?
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let stored: Stored = serde_json::from_slice(&bytes).map_err(|_| StoreError::Corrupt)?;
    if stored.state.decisions.version != 1 {
        return Err(StoreError::UnsupportedVersion);
    }
    if stored.state.decisions.workspace_id != id
        || stored.operation_receipts.len() > MAX_RECEIPTS
        || stored.state.revision == 0
    {
        return Err(StoreError::Corrupt);
    }
    let mut seen = std::collections::BTreeSet::new();
    for receipt in &stored.operation_receipts {
        if check_token(&receipt.token).is_err()
            || !seen.insert(&receipt.token)
            || receipt.digest.len() != 64
            || !lowercase_hex(&receipt.digest)
        {
            return Err(StoreError::Corrupt);
        }
    }
    Ok((stored, updated))
}

fn temp_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    format!(
        ".prospector-{}-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Publish a complete file in one rename. Callers serialize updates and
/// validate the destination. A failed rename must leave the old file intact.
pub(crate) fn atomic_write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let tmp = parent.join(temp_name());
    let mut file = private_options().write(true).create_new(true).open(&tmp)?;
    let result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = result.and_then(|()| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    #[cfg(unix)]
    File::open(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })?
    .sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "prospector-store-{}",
                crate::server::mint_capability_token()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn store(&self) -> Store {
            Store {
                root: self.0.join("workspaces"),
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn session() -> Session {
        let graph = serde_json::from_value(json!({"id":"graph", "title":"Test"})).unwrap();
        Session::new(graph, "first")
    }

    #[test]
    fn retry_after_restart_replays_latest_without_repeating_or_overwriting() {
        let scratch = Scratch::new();
        let store = scratch.store();
        assert!(store.list().unwrap().is_empty());
        assert!(!store.root.exists());
        let create = json!({"action":"start"});
        let saved = store.create(session(), "first", &create).unwrap();
        let id = Store::id_for("first").unwrap();
        assert_eq!(saved.state.decisions.workspace_id, id);
        assert_eq!(saved.state.revision, 1);
        assert!(!saved.replayed);
        let mut next = saved.state.clone();
        next.goal = "second".into();
        let request = json!({"action":"edit", "text":"second"});
        assert!(store.replay(&id, "edit", &request).unwrap().is_none());
        let second = store.save(&id, 1, next, "edit", &request).unwrap();
        assert_eq!(second.state.revision, 2);
        assert!(!second.replayed);

        let store = scratch.store();
        let path = store.root.join(&id).join(STATE);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(
            serde_json::from_slice::<Session>(&bytes).unwrap(),
            second.state
        );
        let replay = store.create(session(), "first", &create).unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.state, second.state);
        let retry = json!({"text":"second", "action":"edit"});
        let replay = store
            .save(&id, 1, saved.state.clone(), "edit", &retry)
            .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.state, second.state);
        assert_eq!(
            store.replay(&id, "edit", &retry).unwrap(),
            Some(second.state)
        );
        assert_eq!(
            store.create(session(), "first", &request).unwrap_err(),
            StoreError::TokenConflict
        );
        assert_eq!(
            store
                .save(&id, 1, saved.state.clone(), "edit", &create)
                .unwrap_err(),
            StoreError::TokenConflict
        );
        let stale = store
            .save(&id, 1, saved.state, "new", &request)
            .unwrap_err();
        assert_eq!(
            serde_json::to_value(stale).unwrap(),
            json!({"code":"stale", "current_revision":2})
        );
        assert_eq!(fs::read(path).unwrap(), bytes);
        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, id);
        assert_eq!(entries[0].goal, "second");
        assert_eq!(entries[0].revision, 2);
        assert!(entries[0].updated > 0);
    }

    #[test]
    fn lock_contention_fails_closed_then_releases_cleanly() {
        let scratch = Scratch::new();
        let store = scratch.store();
        let state = store
            .create(session(), "start", &Value::Null)
            .unwrap()
            .state;
        let id = &state.decisions.workspace_id;
        let target = store.root.join(id).join(STATE);
        let guard = try_lock(&target).unwrap();
        assert_eq!(
            store
                .save(id, 1, state.clone(), "edit", &Value::Null)
                .unwrap_err(),
            StoreError::Busy
        );
        assert_eq!(store.read(id).unwrap(), state);
        drop(guard);
        assert_eq!(
            store
                .save(id, 1, state.clone(), "edit", &Value::Null)
                .unwrap()
                .state
                .revision,
            2
        );
        assert!(target.with_extension("json.lock").is_file());
    }

    #[test]
    fn competing_edits_at_one_revision_have_one_winner() {
        let scratch = Scratch::new();
        let store = scratch.store();
        let state = store
            .create(session(), "start", &Value::Null)
            .unwrap()
            .state;
        let id = &state.decisions.workspace_id;
        let barrier = std::sync::Barrier::new(2);
        let write = |goal: &str| {
            let mut edit = state.clone();
            edit.goal = goal.into();
            barrier.wait();
            store.save(id, 1, edit, goal, &json!(goal))
        };
        let results = std::thread::scope(|scope| {
            let first = scope.spawn(|| write("first edit"));
            let second = write("second edit");
            [first.join().unwrap(), second]
        });
        let mut winners = results.iter().filter_map(|result| result.as_ref().ok());
        let winner = winners.next().unwrap();
        assert!(winners.next().is_none());
        let err = results
            .iter()
            .find_map(|result| result.as_ref().err())
            .unwrap();
        assert!(matches!(
            err,
            StoreError::Busy
                | StoreError::Stale {
                    current_revision: 2
                }
        ));
        assert_eq!(winner.state.revision, 2);
        assert_eq!(store.read(id).unwrap(), winner.state);
    }

    #[test]
    fn retry_history_is_bounded_and_eviction_does_not_allow_create_to_clobber() {
        let scratch = Scratch::new();
        let store = scratch.store();
        let mut state = store
            .create(session(), "first", &Value::Null)
            .unwrap()
            .state;
        let id = state.decisions.workspace_id.clone();
        for n in 1..=MAX_RECEIPTS {
            state = store
                .save(&id, state.revision, state, &n.to_string(), &json!(n))
                .unwrap()
                .state;
        }
        assert!(store.replay(&id, "first", &Value::Null).unwrap().is_none());
        assert_eq!(
            store.replay(&id, "1", &json!(1)).unwrap(),
            Some(state.clone())
        );
        assert_eq!(
            store.create(session(), "first", &Value::Null).unwrap_err(),
            StoreError::TokenConflict
        );
        assert_eq!(store.read(&id).unwrap(), state);
    }

    #[test]
    fn invalid_ids_and_tokens_do_not_touch_the_filesystem() {
        let scratch = Scratch::new();
        let store = scratch.store();
        for id in [
            "",
            ".",
            "..",
            "../secret",
            "a:b",
            "CON",
            "a\\b",
            &"0".repeat(33),
            &"A".repeat(32),
        ] {
            assert_eq!(store.read(id).unwrap_err(), StoreError::InvalidId);
        }
        for token in ["", " ", "hello\nworld", &"a".repeat(257)] {
            assert_eq!(
                store.create(session(), token, &Value::Null).unwrap_err(),
                StoreError::InvalidToken
            );
        }
        assert!(!store.root.exists());
    }

    #[test]
    fn malformed_foreign_and_future_sessions_cannot_be_replaced() {
        let scratch = Scratch::new();
        let store = scratch.store();
        let good = store.create(session(), "good", &Value::Null).unwrap().state;
        let other = store
            .create(session(), "other", &Value::Null)
            .unwrap()
            .state;
        let id = &other.decisions.workspace_id;
        let path = store.root.join(id).join(STATE);
        let mut future = other.clone();
        future.decisions.version += 1;
        let mut duplicate: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let receipts = duplicate["operation_receipts"].as_array_mut().unwrap();
        receipts.push(receipts[0].clone());
        for (bytes, error) in [
            (b"not JSON".to_vec(), StoreError::Corrupt),
            (serde_json::to_vec(&good).unwrap(), StoreError::Corrupt),
            (serde_json::to_vec(&duplicate).unwrap(), StoreError::Corrupt),
            (
                serde_json::to_vec(&future).unwrap(),
                StoreError::UnsupportedVersion,
            ),
        ] {
            fs::write(&path, &bytes).unwrap();
            assert_eq!(store.read(id).unwrap_err(), error);
            assert_eq!(
                store
                    .save(id, 1, other.clone(), "edit", &Value::Null)
                    .unwrap_err(),
                error
            );
            assert_eq!(
                store.create(session(), "other", &Value::Null).unwrap_err(),
                error
            );
            assert_eq!(fs::read(&path).unwrap(), bytes);
            let entries = store.list().unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].id, good.decisions.workspace_id);
        }
    }

    #[test]
    fn hard_linked_files_fail_closed() {
        let scratch = Scratch::new();
        let store = scratch.store();
        let state = store
            .create(session(), "start", &Value::Null)
            .unwrap()
            .state;
        let id = &state.decisions.workspace_id;
        let dir = store.root.join(id);
        let outside = scratch.0.join("outside");
        fs::hard_link(dir.join("state.json.lock"), &outside).unwrap();
        assert_eq!(
            store
                .save(id, 1, state.clone(), "edit", &Value::Null)
                .unwrap_err(),
            StoreError::UnsafePath
        );
        fs::remove_file(&outside).unwrap();
        fs::hard_link(dir.join(STATE), &outside).unwrap();
        assert_eq!(store.read(id).unwrap_err(), StoreError::UnsafePath);
        assert!(store.list().unwrap().is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unix_handles_keep_operations_in_the_open_workspace_after_renames() {
        let scratch = Scratch::new();
        let store = scratch.store();
        let state = store
            .create(session(), "start", &Value::Null)
            .unwrap()
            .state;
        let id = &state.decisions.workspace_id;
        let root = Directory::open(store.root()).unwrap();
        let moved = scratch.0.join("moved root");
        fs::rename(store.root(), &moved).unwrap();
        fs::create_dir(store.root()).unwrap();
        assert_eq!(root.ids().unwrap(), std::slice::from_ref(id));
        assert_eq!(root.ids().unwrap(), std::slice::from_ref(id));

        let dir = root.child(id, false).unwrap();
        let old = moved.join(id);
        let new = moved.join("moved workspace");
        fs::rename(&old, &new).unwrap();
        fs::create_dir(&old).unwrap();
        fs::write(old.join(STATE), b"unrelated").unwrap();
        assert_eq!(read_state(&dir, id).unwrap().0.state, state);
        let _guard = dir.lock().unwrap();
        assert_eq!(try_lock(&new.join(STATE)).unwrap_err(), StoreError::Busy);
        dir.replace(b"replacement").unwrap();
        assert_eq!(fs::read(new.join(STATE)).unwrap(), b"replacement");
        assert_eq!(fs::read(old.join(STATE)).unwrap(), b"unrelated");
        assert!(!old.join("state.json.lock").exists());
    }

    #[cfg(unix)]
    #[test]
    fn relative_rename_failure_preserves_destination_and_removes_staging_file() {
        let scratch = Scratch::new();
        let dir = Directory::open(&scratch.0).unwrap();
        let target = scratch.0.join(STATE);
        fs::create_dir(&target).unwrap();
        fs::write(target.join("old"), b"keep").unwrap();
        assert_eq!(dir.replace(b"replacement"), Err(StoreError::Io));
        assert_eq!(fs::read(target.join("old")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn private_permissions_and_symlink_rejection() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let scratch = Scratch::new();
        let store = scratch.store();
        let state = store
            .create(session(), "start", &Value::Null)
            .unwrap()
            .state;
        let id = &state.decisions.workspace_id;
        let dir = store.root.join(id);
        let target = dir.join(STATE);
        let lock = dir.join("state.json.lock");
        for path in [&store.root, &dir, &target, &lock] {
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        let alias = scratch.0.join("root-link");
        symlink(&store.root, &alias).unwrap();
        let redirected = Store {
            root: alias.join(""),
        };
        assert_eq!(redirected.list().unwrap_err(), StoreError::UnsafePath);
        let outside = scratch.0.join("outside");
        fs::write(&outside, "untouched").unwrap();
        fs::remove_file(&lock).unwrap();
        symlink(&outside, &lock).unwrap();
        assert_eq!(
            store
                .save(id, 1, state.clone(), "edit", &Value::Null)
                .unwrap_err(),
            StoreError::UnsafePath
        );
        fs::remove_file(&lock).unwrap();
        fs::remove_file(&target).unwrap();
        symlink(&outside, &target).unwrap();
        assert_eq!(store.read(id).unwrap_err(), StoreError::UnsafePath);
        assert_eq!(
            store.create(session(), "start", &Value::Null).unwrap_err(),
            StoreError::UnsafePath
        );
        let link = Store::id_for("link").unwrap();
        symlink(&scratch.0, store.root.join(&link)).unwrap();
        assert_eq!(store.read(&link).unwrap_err(), StoreError::UnsafePath);
        assert_eq!(
            store.create(session(), "link", &Value::Null).unwrap_err(),
            StoreError::UnsafePath
        );
        assert!(store.list().unwrap().is_empty());
        assert_eq!(fs::read_to_string(outside).unwrap(), "untouched");
    }

    #[test]
    fn failed_rename_preserves_destination_and_cleans_only_own_temp() {
        let scratch = Scratch::new();
        let target = scratch.0.join("destination");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("old"), b"keep").unwrap();
        assert!(atomic_write(&target, b"replacement").is_err());
        assert_eq!(fs::read(target.join("old")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn windows_sharing_violation_preserves_existing_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let scratch = Scratch::new();
        let path = scratch.0.join(STATE);
        fs::write(&path, b"old").unwrap();
        let guard = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        assert!(atomic_write(&path, b"new").is_err());
        drop(guard);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }
}
