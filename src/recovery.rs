//! Crash-recovery snapshots of unsaved buffers, kept outside the project folder.

use std::{
    fs::{self, Permissions},
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const HEADER: &str = "mdedit-recovery 1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) path: Option<PathBuf>,
    pub(crate) pid: u32,
    pub(crate) saved_at: u64,
    pub(crate) source: String,
}

/// `$XDG_STATE_HOME/mdedit/recovery` when absolute, else `~/.local/state/mdedit/recovery`.
pub(crate) fn recovery_dir(xdg_state: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    xdg_state
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| home.map(|h| h.join(".local").join("state")))
        .map(|base| base.join("mdedit").join("recovery"))
}

/// FNV-1a, stable across Rust versions (unlike `DefaultHasher`).
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub(crate) fn file_for(dir: &Path, path: Option<&Path>, pid: u32) -> PathBuf {
    match path {
        Some(p) => dir.join(format!(
            "{:016x}-{pid}.md",
            fnv1a(p.as_os_str().as_encoded_bytes())
        )),
        None => dir.join(format!("untitled-{pid}.md")),
    }
}

pub(crate) fn encode(s: &Snapshot) -> String {
    let path = s
        .path
        .as_deref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    format!(
        "{HEADER}\npath: {path}\npid: {}\nsaved: {}\n---\n{}",
        s.pid, s.saved_at, s.source
    )
}

pub(crate) fn decode(text: &str) -> Option<Snapshot> {
    let mut parts = text.splitn(6, '\n');
    (parts.next()? == HEADER).then_some(())?;
    let path = parts.next()?.strip_prefix("path: ")?;
    let pid = parts.next()?.strip_prefix("pid: ")?.parse().ok()?;
    let saved_at = parts.next()?.strip_prefix("saved: ")?.parse().ok()?;
    (parts.next()? == "---").then_some(())?;
    let source = parts.next().unwrap_or("").to_owned();
    Some(Snapshot {
        path: (!path.is_empty()).then(|| PathBuf::from(path)),
        pid,
        saved_at,
        source,
    })
}

/// Atomic, owner-only write into an owner-only folder.
pub(crate) fn write(file: &Path, snapshot: &Snapshot) -> io::Result<()> {
    let dir = file
        .parent()
        .ok_or_else(|| io::Error::other("no recovery folder"))?;
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    // NamedTempFile is created with mode 0600.
    let mut staged = tempfile::Builder::new().prefix(".tmp-").tempfile_in(dir)?;
    staged.write_all(encode(snapshot).as_bytes())?;
    staged.as_file().sync_all()?;
    staged.persist(file).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn read(file: &Path) -> Option<Snapshot> {
    decode(&fs::read_to_string(file).ok()?)
}

/// Snapshots left by processes that are no longer running, newest first.
pub(crate) fn orphans(dir: &Path) -> Vec<(PathBuf, Snapshot)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, Snapshot)> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .filter_map(|p| read(&p).map(|s| (p, s)))
        .filter(|(_, s)| !pid_alive(s.pid))
        .collect();
    out.sort_by(|a, b| b.1.saved_at.cmp(&a.1.saved_at));
    out
}

pub(crate) fn pid_alive(pid: u32) -> bool {
    pid == std::process::id()
        || Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::fixture;

    #[test]
    fn round_trips_and_names_files() {
        let s = Snapshot {
            path: Some("/p/notes.md".into()),
            pid: 42,
            saved_at: 7,
            source: "a\n---\nb".into(),
        };
        assert_eq!(decode(&encode(&s)), Some(s.clone()));
        let u = Snapshot {
            path: None,
            source: String::new(),
            ..s
        };
        assert_eq!(decode(&encode(&u)), Some(u));
        assert_eq!(decode("garbage"), None);
        let dir = Path::new("/r");
        assert_eq!(file_for(dir, None, 9), dir.join("untitled-9.md"));
        let named = file_for(dir, Some(Path::new("/p/notes.md")), 9);
        assert_eq!(
            named,
            file_for(dir, Some(Path::new("/p/notes.md")), 9),
            "stable"
        );
        assert_ne!(named, file_for(dir, Some(Path::new("/p/other.md")), 9));
        assert_eq!(
            recovery_dir(None, Some(Path::new("/h"))),
            Some("/h/.local/state/mdedit/recovery".into())
        );
        assert_eq!(
            recovery_dir(Some(Path::new("/s")), None),
            Some("/s/mdedit/recovery".into())
        );
    }

    #[test]
    fn writes_privately_and_lists_orphans() -> Result<(), Box<dyn std::error::Error>> {
        let (_g, root) = fixture()?;
        let dir = root.join("rec");
        // macOS PIDs stay below 100000, so 999999 is never a live process.
        let dead = Snapshot {
            path: Some(root.join("a.md")),
            pid: 999_999,
            saved_at: 5,
            source: "x".into(),
        };
        let live = Snapshot {
            pid: std::process::id(),
            saved_at: 9,
            ..dead.clone()
        };
        write(&dir.join("dead.md"), &dead)?;
        write(&dir.join("live.md"), &live)?;
        assert_eq!(fs::metadata(&dir)?.permissions().mode() & 0o777, 0o700);
        assert_eq!(
            fs::metadata(dir.join("dead.md"))?.permissions().mode() & 0o777,
            0o600
        );
        let found = orphans(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, dead);
        Ok(())
    }
}
