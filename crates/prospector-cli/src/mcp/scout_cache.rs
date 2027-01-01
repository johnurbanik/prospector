//! Reuse a built `ScoutIndex` while the files behind it are unchanged.
//!
//! A lookup repeats the directory walk and compares `(rel_path, byte_len,
//! mtime_nanos)` for each file. It reads no file contents. Any edit, addition
//! or removal changes that sequence and rebuilds the index.
use prospector_core::scout::{ScoutIndex, ScoutReport};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const EXTS: &[&str] = &[
    "md", "txt", "log", "toml", "csv", "json", "yaml", "yml", "sql", "py", "rs", "ts", "tsx", "js",
    "mjs", "go", "c", "h", "cpp", "java", "kt", "rb", "sh", "ps1", "conf", "cfg", "ini", "hcl",
    "tf", "proto", "graphql", "xml", "html", "css",
];
const MAX_DOC_BYTES: u64 = 1024 * 1024;
const WINDOW_LINES: usize = 10;
/// Each entry holds its corpus in memory, so keep only a few recent ones.
const MAX_ENTRIES: usize = 4;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ScoutKey {
    /// Canonical directory.
    pub root: PathBuf,
    /// Explicit relative files, or a walk of the whole directory.
    pub files: Option<Vec<String>>,
    pub max_files: usize,
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    rel: String,
    len: u64,
    mtime_nanos: u128,
}

struct Entry {
    key: ScoutKey,
    stamps: Vec<FileStamp>,
    /// The walk stopped at `max_files`, so later files are not fingerprinted.
    truncated: bool,
    index: ScoutIndex,
}

#[derive(Default)]
pub(super) struct ScoutCache {
    /// Least recently used first.
    entries: Vec<Entry>,
}

impl ScoutCache {
    /// Returns the report and whether a cached index answered it.
    pub(super) fn search(
        &mut self,
        key: ScoutKey,
        query: &str,
        top_k: usize,
    ) -> Result<(ScoutReport, bool), String> {
        let cached = self
            .entries
            .iter()
            .position(|e| e.key == key)
            .map(|i| self.entries.remove(i));
        if let Some(entry) = cached
            && entry.is_current()?
        {
            let report = entry.index.search(query, top_k);
            self.entries.push(entry);
            return Ok((report, true));
        }
        let (entry, cacheable) = Entry::build(key)?;
        let report = entry.index.search(query, top_k);
        if cacheable {
            if self.entries.len() >= MAX_ENTRIES {
                self.entries.remove(0);
            }
            self.entries.push(entry);
        }
        Ok((report, false))
    }
}

impl Entry {
    fn is_current(&self) -> Result<bool, String> {
        let mut seen = 0;
        let mut same = true;
        visit(&self.key, |_, stamp| {
            if self.truncated && seen == self.stamps.len() {
                return ControlFlow::Break(());
            }
            same = self.stamps.get(seen) == Some(&stamp);
            seen += 1;
            if same {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })?;
        Ok(same && seen == self.stamps.len())
    }

    /// The second value is false after a transient read failure. Caching that
    /// index would keep hiding a readable file.
    fn build(key: ScoutKey) -> Result<(Self, bool), String> {
        let mut docs: Vec<(String, String)> = Vec::new();
        let mut stamps = Vec::new();
        let mut truncated = false;
        let mut cacheable = true;
        // Stamps are taken before reading. A write in between makes the next
        // lookup miss instead of serving the older text.
        visit(&key, |path, stamp| {
            if docs.len() >= key.max_files {
                truncated = true;
                return ControlFlow::Break(());
            }
            match std::fs::read_to_string(path) {
                Ok(text) => docs.push((stamp.rel.clone(), text)),
                Err(e) => cacheable &= e.kind() == std::io::ErrorKind::InvalidData,
            }
            stamps.push(stamp);
            ControlFlow::Continue(())
        })?;
        let index = ScoutIndex::from_documents(&docs, WINDOW_LINES);
        Ok((
            Self {
                key,
                stamps,
                truncated,
                index,
            },
            cacheable,
        ))
    }
}

/// Resolve a candidate inside the authorized root and stamp it. Ask the file
/// for its metadata: Windows directory listings can lag behind a write.
fn stamp(root: &Path, candidate: &Path) -> Option<(PathBuf, FileStamp)> {
    let canon = candidate.canonicalize().ok()?;
    let rel = canon
        .strip_prefix(root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    let meta = canon.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_DOC_BYTES {
        return None;
    }
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let len = meta.len();
    Some((
        canon,
        FileStamp {
            rel,
            len,
            mtime_nanos,
        },
    ))
}

/// Visit indexable files in a stable order until `f` breaks.
fn visit(
    key: &ScoutKey,
    mut f: impl FnMut(&Path, FileStamp) -> ControlFlow<()>,
) -> Result<(), String> {
    if let Some(files) = &key.files {
        for rel in files.iter().take(key.max_files) {
            if rel.contains("..") {
                return Err(format!("path traversal rejected: '{rel}'"));
            }
            if let Some((path, stamp)) = stamp(&key.root, &key.root.join(rel))
                && f(&path, stamp).is_break()
            {
                break;
            }
        }
        return Ok(());
    }
    let mut stack = vec![key.root.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_string();
            if ft.is_symlink()
                || name.starts_with('.')
                || matches!(name.as_str(), "node_modules" | "target" | "pdfs")
            {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| EXTS.contains(&ext.to_ascii_lowercase().as_str()))
                && let Some((canon, stamp)) = stamp(&key.root, &path)
                && f(&canon, stamp).is_break()
            {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "prospector-scout-{name}-{}-{}",
                std::process::id(),
                UNIX_EPOCH.elapsed().unwrap().as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
        fn write(&self, name: &str, text: &str) {
            fs::write(self.0.join(name), text).unwrap();
        }
        fn key(&self, files: Option<&[&str]>, max_files: usize) -> ScoutKey {
            ScoutKey {
                root: self.0.clone(),
                files: files.map(|f| f.iter().map(|s| s.to_string()).collect()),
                max_files,
            }
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run(cache: &mut ScoutCache, key: &ScoutKey) -> (usize, bool) {
        let (report, hit) = cache.search(key.clone(), "battery cap", 5).unwrap();
        (report.documents_indexed, hit)
    }

    #[test]
    fn walk_hits_until_a_file_is_edited_added_or_removed() {
        let dir = Dir::new("walk");
        dir.write("a.md", "battery cap 80 W");
        dir.write("b.md", "battery cap 64 W");
        let key = dir.key(None, 500);
        let mut cache = ScoutCache::default();
        assert_eq!(run(&mut cache, &key), (2, false));
        assert_eq!(run(&mut cache, &key), (2, true));
        dir.write("a.md", "battery cap 100 W");
        assert_eq!(run(&mut cache, &key), (2, false));
        dir.write("c.md", "battery");
        assert_eq!(run(&mut cache, &key), (3, false));
        fs::remove_file(dir.0.join("b.md")).unwrap();
        assert_eq!(run(&mut cache, &key), (2, false));
        assert_eq!(run(&mut cache, &key), (2, true));
        // Files the index never reads do not disturb it.
        dir.write("image.png", "battery");
        assert_eq!(run(&mut cache, &key), (2, true));
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn a_same_length_edit_is_detected_by_its_mtime() {
        let dir = Dir::new("mtime");
        dir.write("a.md", "battery cap 80 W");
        let key = dir.key(None, 500);
        let mut cache = ScoutCache::default();
        run(&mut cache, &key);
        dir.write("a.md", "battery cap 64 W");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        fs::File::options()
            .write(true)
            .open(dir.0.join("a.md"))
            .unwrap()
            .set_modified(later)
            .unwrap();
        let (report, hit) = cache.search(key, "battery cap", 5).unwrap();
        assert!(!hit);
        assert!(report.hits[0].excerpt.contains("64 W"));
    }

    #[test]
    fn explicit_files_notice_a_missing_file_appearing() {
        let dir = Dir::new("files");
        dir.write("a.md", "battery cap 80 W");
        let key = dir.key(Some(&["a.md", "later.md"]), 500);
        let mut cache = ScoutCache::default();
        assert_eq!(run(&mut cache, &key), (1, false));
        assert_eq!(run(&mut cache, &key), (1, true));
        dir.write("unlisted.md", "battery");
        assert_eq!(run(&mut cache, &key), (1, true));
        dir.write("later.md", "battery cap 64 W");
        assert_eq!(run(&mut cache, &key), (2, false));
        assert!(
            cache
                .search(dir.key(Some(&["../a.md"]), 500), "battery", 5)
                .is_err()
        );
    }

    #[test]
    fn truncated_walks_and_unreadable_text_still_hit() {
        let dir = Dir::new("limit");
        fs::write(dir.0.join("a.md"), [0xff, 0xfe, 0xff]).unwrap();
        for name in ["b.md", "c.md", "d.md"] {
            dir.write(name, "battery cap 80 W");
        }
        let key = dir.key(None, 2);
        let mut cache = ScoutCache::default();
        assert_eq!(run(&mut cache, &key), (2, false));
        assert_eq!(run(&mut cache, &key), (2, true));
        // `d.md` is beyond the limit and was never indexed.
        dir.write("d.md", "battery cap 9999 W");
        assert_eq!(run(&mut cache, &key), (2, true));
        dir.write("b.md", "battery cap 9999 W");
        assert_eq!(run(&mut cache, &key), (2, false));
    }

    #[test]
    fn keeps_a_bounded_number_of_recent_indexes() {
        let dir = Dir::new("bound");
        dir.write("a.md", "battery cap 80 W");
        let mut cache = ScoutCache::default();
        for max in 1..=MAX_ENTRIES + 2 {
            run(&mut cache, &dir.key(None, max));
        }
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
        assert!(run(&mut cache, &dir.key(None, MAX_ENTRIES + 2)).1);
        assert!(!run(&mut cache, &dir.key(None, 1)).1);
    }
}
