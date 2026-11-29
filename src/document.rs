//! Opening, serializing and saving one Markdown document, independent of the terminal.

use std::{
    cell::Cell,
    fs::{self, Permissions},
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Size and modification time, used to skip byte comparisons when nothing changed.
type Stamp = (Option<SystemTime>, u64);

#[derive(Debug)]
pub(crate) struct Document {
    launch_dir: PathBuf,
    /// Canonical path used for I/O. For a named draft, the canonical parent plus the typed leaf.
    path: Option<PathBuf>,
    /// The path as the user typed it, with `$HOME` shortened to `~`.
    display: Option<String>,
    /// Whether `path` refers to a file we opened or saved (false for drafts).
    on_disk: bool,
    /// Bytes from the last successful open, save or reload.
    saved_bytes: Vec<u8>,
    /// Editor text matching `saved_bytes`: BOM stripped, CRLF normalized to LF.
    saved_source: String,
    bom: bool,
    crlf: bool,
    /// Last observed stamp and the state it produced.
    watch: Cell<Option<(Stamp, DiskState)>>,
}

#[derive(Debug)]
pub(crate) enum SavePreparation {
    Ready(SaveTicket),
    ConfirmOverwrite(SaveTicket),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expectation {
    Absent,
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone)]
pub(crate) struct SaveTicket {
    target: PathBuf,
    expect: Expectation,
}

impl SaveTicket {
    pub(crate) fn target(&self) -> &Path {
        &self.target
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiskState {
    Unchanged,
    Changed,
    Missing,
}

fn path_error(path: &Path, kind: io::ErrorKind, message: impl std::fmt::Display) -> io::Error {
    io::Error::new(kind, format!("{}: {message}", path.display()))
}

fn with_path(path: &Path, error: io::Error) -> io::Error {
    path_error(path, error.kind(), error)
}

fn stamp(meta: &fs::Metadata) -> Stamp {
    (meta.modified().ok(), meta.len())
}

/// Shorten a leading home directory to `~`.
pub(crate) fn abbreviate(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(rest) = path.strip_prefix(home)
    {
        if rest.as_os_str().is_empty() {
            return "~".into();
        }
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Split decoded file bytes into (editor source, had BOM, consistent CRLF).
fn decode(path: &Path, bytes: &[u8]) -> io::Result<(String, bool, bool)> {
    let (bom, body) = match bytes.strip_prefix(BOM) {
        Some(rest) => (true, rest),
        None => (false, bytes),
    };
    let text = std::str::from_utf8(body).map_err(|e| {
        path_error(
            path,
            io::ErrorKind::InvalidData,
            format!("not valid UTF-8 ({e})"),
        )
    })?;
    let newlines = text.matches('\n').count();
    let crlf = newlines > 0 && text.matches("\r\n").count() == newlines;
    Ok((text.replace("\r\n", "\n"), bom, crlf))
}

/// Resolve a prospective file: canonicalize the parent, keep the leaf exactly as typed.
fn resolve_new_leaf(full: &Path) -> io::Result<PathBuf> {
    let leaf = match full.components().next_back() {
        Some(Component::Normal(leaf)) => leaf.to_owned(),
        _ => {
            return Err(path_error(
                full,
                io::ErrorKind::InvalidInput,
                "not a file name",
            ));
        }
    };
    let parent = full
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .map_err(|_| path_error(parent, io::ErrorKind::NotFound, "folder does not exist"))?;
    if !parent.is_dir() {
        return Err(path_error(
            &parent,
            io::ErrorKind::NotADirectory,
            "not a folder",
        ));
    }
    Ok(parent.join(leaf))
}

/// Resolve a path to an existing regular file (following symlinks), or to a new file
/// whose parent exists. Returns the I/O path and whether the file exists.
fn resolve_target(full: &Path) -> io::Result<(PathBuf, bool)> {
    match fs::metadata(full) {
        Ok(meta) if meta.is_dir() => {
            Err(path_error(full, io::ErrorKind::IsADirectory, "is a folder"))
        }
        Ok(meta) if !meta.is_file() => Err(path_error(
            full,
            io::ErrorKind::InvalidInput,
            "not a regular file",
        )),
        Ok(_) => Ok((full.canonicalize().map_err(|e| with_path(full, e))?, true)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if fs::symlink_metadata(full).is_ok() {
                return Err(path_error(full, io::ErrorKind::NotFound, "broken symlink"));
            }
            Ok((resolve_new_leaf(full)?, false))
        }
        Err(e) => Err(with_path(full, e)),
    }
}

/// Resolve text typed into the Save As prompt against `base`.
pub(crate) fn resolve_prompt_path(
    base: &Path,
    input: &str,
    home: Option<&Path>,
) -> io::Result<PathBuf> {
    if input.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "enter a file name",
        ));
    }
    let full = if let Some(rest) = input.strip_prefix("~/") {
        let home =
            home.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
        home.join(rest)
    } else {
        base.join(input)
    };
    if input.ends_with('/') {
        return Err(path_error(
            &full,
            io::ErrorKind::InvalidInput,
            "not a file name",
        ));
    }
    match fs::metadata(&full) {
        Ok(meta) if meta.is_dir() => Err(path_error(
            &full,
            io::ErrorKind::IsADirectory,
            "is a folder",
        )),
        _ => resolve_new_leaf(&full),
    }
}

impl Document {
    pub(crate) fn open(
        launch_dir: PathBuf,
        path: Option<PathBuf>,
        allow_create: bool,
    ) -> io::Result<Self> {
        let mut doc = Document {
            launch_dir,
            path: None,
            display: None,
            on_disk: false,
            saved_bytes: Vec::new(),
            saved_source: String::new(),
            bom: false,
            crlf: false,
            watch: Cell::new(None),
        };
        let Some(typed) = path else { return Ok(doc) };
        let full = doc.launch_dir.join(&typed);
        let (resolved, exists) = resolve_target(&full)?;
        if !exists && !allow_create {
            return Err(path_error(&full, io::ErrorKind::NotFound, "no such file"));
        }
        doc.display = Some(abbreviate(&typed, home_dir().as_deref()));
        doc.path = Some(resolved);
        if exists {
            doc.reload()?;
        }
        Ok(doc)
    }

    #[cfg(test)]
    pub(crate) fn launch_dir(&self) -> &Path {
        &self.launch_dir
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub(crate) fn display_path(&self) -> Option<String> {
        self.display.clone()
    }

    pub(crate) fn saved_source(&self) -> &str {
        &self.saved_source
    }

    /// Directory a Save As prompt starts in.
    pub(crate) fn save_base(&self) -> PathBuf {
        self.path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.launch_dir.clone())
    }

    /// File name a Save As prompt is prefilled with.
    pub(crate) fn suggested_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled.md".into())
    }

    fn in_place_ticket(&self, target: PathBuf) -> SaveTicket {
        let expect = if self.on_disk {
            Expectation::Bytes(self.saved_bytes.clone())
        } else {
            Expectation::Absent
        };
        SaveTicket { target, expect }
    }

    pub(crate) fn prepare_save(&self, target: &Path) -> io::Result<SavePreparation> {
        let (resolved, exists) = resolve_target(target)?;
        if self.path.as_deref() == Some(resolved.as_path()) {
            return Ok(SavePreparation::Ready(self.in_place_ticket(resolved)));
        }
        if exists {
            let bytes = fs::read(&resolved).map_err(|e| with_path(&resolved, e))?;
            return Ok(SavePreparation::ConfirmOverwrite(SaveTicket {
                target: resolved,
                expect: Expectation::Bytes(bytes),
            }));
        }
        Ok(SavePreparation::Ready(SaveTicket {
            target: resolved,
            expect: Expectation::Absent,
        }))
    }

    fn serialize(&self, source: &str) -> Vec<u8> {
        if source == self.saved_source {
            return self.saved_bytes.clone();
        }
        let mut out = Vec::with_capacity(source.len() + 3);
        if self.bom {
            out.extend_from_slice(BOM);
        }
        if self.crlf {
            out.extend_from_slice(source.replace('\n', "\r\n").as_bytes());
        } else {
            out.extend_from_slice(source.as_bytes());
        }
        out
    }

    fn check_expectation(target: &Path, expect: &Expectation) -> io::Result<()> {
        match expect {
            Expectation::Absent => {
                if fs::symlink_metadata(target).is_ok() {
                    return Err(path_error(
                        target,
                        io::ErrorKind::AlreadyExists,
                        "a file appeared here since the draft opened; use Save As",
                    ));
                }
            }
            Expectation::Bytes(expected) => match fs::read(target) {
                Ok(current) if &current == expected => {}
                Ok(_) => {
                    return Err(path_error(
                        target,
                        io::ErrorKind::Other,
                        "changed on disk; reload or use Save As",
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Err(path_error(
                        target,
                        io::ErrorKind::NotFound,
                        "deleted on disk; use Save As",
                    ));
                }
                Err(e) => return Err(with_path(target, e)),
            },
        }
        Ok(())
    }

    pub(crate) fn commit_save(&mut self, ticket: SaveTicket, source: &str) -> io::Result<()> {
        let SaveTicket { target, expect } = ticket;
        let bytes = self.serialize(source);
        let dir = target
            .parent()
            .ok_or_else(|| path_error(&target, io::ErrorKind::InvalidInput, "no parent folder"))?;
        let mode = match &expect {
            Expectation::Bytes(_) => fs::metadata(&target)
                .map(|m| m.permissions().mode() & 0o7777)
                .ok(),
            Expectation::Absent => None,
        };
        let mut staged = tempfile::Builder::new()
            .prefix(".mdedit-")
            .permissions(Permissions::from_mode(0o666))
            .tempfile_in(dir)
            .map_err(|e| with_path(dir, e))?;
        if let Some(mode) = mode {
            staged
                .as_file()
                .set_permissions(Permissions::from_mode(mode))
                .map_err(|e| with_path(&target, e))?;
        }
        staged
            .write_all(&bytes)
            .map_err(|e| with_path(&target, e))?;
        staged
            .as_file()
            .sync_all()
            .map_err(|e| with_path(&target, e))?;

        Self::check_expectation(&target, &expect)?;
        let persisted = match expect {
            Expectation::Absent => staged.persist_noclobber(&target),
            Expectation::Bytes(_) => staged.persist(&target),
        };
        persisted.map_err(|e| {
            if e.error.kind() == io::ErrorKind::AlreadyExists {
                path_error(
                    &target,
                    io::ErrorKind::AlreadyExists,
                    "a file appeared here; use Save As",
                )
            } else {
                with_path(&target, e.error)
            }
        })?;

        if self.path.as_deref() != Some(target.as_path()) {
            self.display = Some(abbreviate(&target, home_dir().as_deref()));
        }
        let meta = fs::metadata(&target).ok();
        self.path = Some(target);
        self.on_disk = true;
        self.saved_bytes = bytes;
        self.saved_source = source.to_owned();
        self.watch
            .set(meta.map(|m| (stamp(&m), DiskState::Unchanged)));
        Ok(())
    }

    /// Compare the file on disk with the last open or save. Cheap when metadata is unchanged.
    pub(crate) fn disk_state(&self) -> DiskState {
        let Some(path) = self.path.as_deref().filter(|_| self.on_disk) else {
            return DiskState::Unchanged;
        };
        let meta = match fs::metadata(path) {
            Ok(meta) => meta,
            Err(_) => {
                self.watch.set(None);
                return DiskState::Missing;
            }
        };
        let current = stamp(&meta);
        if let Some((seen, state)) = self.watch.get()
            && seen == current
        {
            return state;
        }
        let state = match fs::read(path) {
            Ok(bytes) if bytes == self.saved_bytes => DiskState::Unchanged,
            Ok(_) => DiskState::Changed,
            Err(_) => DiskState::Missing,
        };
        self.watch.set(Some((current, state)));
        state
    }

    /// Replace the saved snapshot with the file's current contents.
    pub(crate) fn reload(&mut self) -> io::Result<()> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no file to reload"))?;
        let meta = fs::metadata(&path).map_err(|e| with_path(&path, e))?;
        if !meta.is_file() {
            return Err(path_error(
                &path,
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        let bytes = fs::read(&path).map_err(|e| with_path(&path, e))?;
        let (source, bom, crlf) = decode(&path, &bytes)?;
        self.saved_bytes = bytes;
        self.saved_source = source;
        self.bom = bom;
        self.crlf = crlf;
        self.on_disk = true;
        self.watch.set(Some((stamp(&meta), DiskState::Unchanged)));
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{fs::File, os::unix::fs::symlink};
    use tempfile::{TempDir, tempdir};

    type R = Result<(), Box<dyn std::error::Error>>;

    /// A canonical fixture root (B3). The `TempDir` guard must outlive the test.
    pub(crate) fn fixture() -> io::Result<(TempDir, PathBuf)> {
        let dir = tempdir()?;
        let root = dir.path().canonicalize()?;
        Ok((dir, root))
    }

    fn save(doc: &mut Document, target: &Path, source: &str) -> io::Result<()> {
        match doc.prepare_save(target)? {
            SavePreparation::Ready(t) | SavePreparation::ConfirmOverwrite(t) => {
                doc.commit_save(t, source)
            }
        }
    }

    fn save_in_place(doc: &mut Document, source: &str) -> io::Result<()> {
        let path = doc.path().unwrap().to_path_buf();
        save(doc, &path, source)
    }

    #[test]
    fn opens_relative_and_named_drafts() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("notes.md"), "# Notes\n")?;
        let doc = Document::open(root.clone(), Some("notes.md".into()), true)?;
        assert_eq!(doc.path(), Some(root.join("notes.md").as_path()));
        assert_eq!(doc.saved_source(), "# Notes\n");
        assert_eq!(doc.display_path().as_deref(), Some("notes.md"));

        let mut draft = Document::open(root.clone(), Some("new.md".into()), true)?;
        assert_eq!(draft.saved_source(), "");
        assert!(!root.join("new.md").exists());
        save_in_place(&mut draft, "hi\n")?;
        assert_eq!(fs::read(root.join("new.md"))?, b"hi\n");

        let untitled = Document::open(root.clone(), None, true)?;
        assert_eq!(untitled.path(), None);
        assert_eq!(untitled.launch_dir(), root);
        assert_eq!(untitled.suggested_name(), "untitled.md");
        Ok(())
    }

    #[test]
    fn resolves_prompt_paths() -> R {
        let (_g, root) = fixture()?;
        let home = root.join("home");
        fs::create_dir_all(root.join("other folder"))?;
        fs::create_dir(&home)?;
        let h = Some(home.as_path());
        assert_eq!(
            resolve_prompt_path(&root, "other folder/a.md", h)?,
            root.join("other folder/a.md")
        );
        let abs = root.join("other folder").join("b.md");
        assert_eq!(
            resolve_prompt_path(Path::new("/"), abs.to_str().unwrap(), h)?,
            abs
        );
        assert_eq!(resolve_prompt_path(&root, "~/a.md", h)?, home.join("a.md"));
        assert_eq!(
            resolve_prompt_path(&root, "My Notes", h)?,
            root.join("My Notes")
        );
        // Parent canonicalized, leaf kept as typed (B15).
        assert_eq!(
            resolve_prompt_path(&root.join("other folder"), "../x y.MD", h)?,
            root.join("x y.MD")
        );
        assert!(resolve_prompt_path(&root, "", h).is_err());
        assert!(resolve_prompt_path(&root, "missing/a.md", h).is_err());
        assert!(resolve_prompt_path(&root, "other folder", h).is_err());
        Ok(())
    }

    #[test]
    fn moves_association_after_success() -> R {
        let (_g, root) = fixture()?;
        fs::create_dir(root.join("other folder"))?;
        fs::write(root.join("old.md"), "old\n")?;
        let mut doc = Document::open(root.clone(), Some("old.md".into()), true)?;
        let new = resolve_prompt_path(&root, "other folder/new.md", None)?;
        save(&mut doc, &new, "first\n")?;
        assert_eq!(doc.path(), Some(new.as_path()));
        save_in_place(&mut doc, "second\n")?;
        assert_eq!(fs::read(&new)?, b"second\n");
        assert_eq!(fs::read(root.join("old.md"))?, b"old\n");
        Ok(())
    }

    #[test]
    fn save_as_same_file_is_in_place() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("notes.md"), "a\n")?;
        symlink(root.join("notes.md"), root.join("link.md"))?;
        let mut doc = Document::open(root.clone(), Some("notes.md".into()), true)?;
        for typed in ["./notes.md", "link.md"] {
            let target = root.join(typed);
            assert!(
                matches!(doc.prepare_save(&target)?, SavePreparation::Ready(_)),
                "{typed}"
            );
        }
        let SavePreparation::Ready(ticket) = doc.prepare_save(&root.join("./notes.md"))? else {
            panic!()
        };
        fs::write(root.join("notes.md"), "external\n")?;
        assert!(doc.commit_save(ticket, "mine\n").is_err());
        assert_eq!(fs::read(root.join("notes.md"))?, b"external\n");
        Ok(())
    }

    #[test]
    fn rejects_stale_and_new_file_collisions() -> R {
        let (_g, root) = fixture()?;
        let active = root.join("a.md");
        fs::write(&active, "a\n")?;
        let mut doc = Document::open(root.clone(), Some("a.md".into()), true)?;
        fs::write(&active, "changed\n")?;
        assert!(save_in_place(&mut doc, "mine\n").is_err());
        assert_eq!(fs::read(&active)?, b"changed\n");
        fs::remove_file(&active)?;
        assert!(save_in_place(&mut doc, "mine\n").is_err());
        assert!(!active.exists());
        assert_eq!(doc.path(), Some(active.as_path()));

        let mut draft = Document::open(root.clone(), Some("draft.md".into()), true)?;
        let ticket = match draft.prepare_save(&root.join("draft.md"))? {
            SavePreparation::Ready(t) => t,
            other => panic!("{other:?}"),
        };
        fs::write(root.join("draft.md"), "theirs\n")?;
        assert!(draft.commit_save(ticket, "mine\n").is_err());
        // Even a fresh preparation keeps the absent expectation for a named draft.
        assert!(save_in_place(&mut draft, "mine\n").is_err());
        assert_eq!(fs::read(root.join("draft.md"))?, b"theirs\n");
        assert_eq!(draft.path(), Some(root.join("draft.md").as_path()));
        Ok(())
    }

    #[test]
    fn rechecks_confirmed_overwrite() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("other.md"), "v1\n")?;
        let mut doc = Document::open(root.clone(), None, true)?;
        let SavePreparation::ConfirmOverwrite(ticket) = doc.prepare_save(&root.join("other.md"))?
        else {
            panic!()
        };
        fs::write(root.join("other.md"), "v2\n")?;
        assert!(doc.commit_save(ticket, "mine\n").is_err());
        assert_eq!(fs::read(root.join("other.md"))?, b"v2\n");
        let SavePreparation::ConfirmOverwrite(ticket) = doc.prepare_save(&root.join("other.md"))?
        else {
            panic!()
        };
        doc.commit_save(ticket, "mine\n")?;
        assert_eq!(fs::read(root.join("other.md"))?, b"mine\n");
        Ok(())
    }

    #[test]
    fn retains_text_and_permissions() -> R {
        let (_g, root) = fixture()?;
        let cases: [&[u8]; 5] = [
            b"h\xC3\xA9llo \xE2\x9C\x93\n",
            b"a\r\nb\r\n",
            b"no newline",
            b"a\r\nb",
            b"mixed\r\nline\nend",
        ];
        for (i, bytes) in cases.iter().enumerate() {
            let name = format!("f{i}.md");
            fs::write(root.join(&name), bytes)?;
            let mut doc = Document::open(root.clone(), Some(name.clone().into()), false)?;
            assert!(!doc.saved_source().contains('\r') || i == 4);
            let source = doc.saved_source().to_owned();
            save_in_place(&mut doc, &source)?;
            assert_eq!(&fs::read(root.join(&name))?, bytes, "{name}");
        }
        let mut crlf = Document::open(root.clone(), Some("f1.md".into()), false)?;
        assert_eq!(crlf.saved_source(), "a\nb\n");
        save_in_place(&mut crlf, "a\nb\nc\n")?;
        assert_eq!(fs::read(root.join("f1.md"))?, b"a\r\nb\r\nc\r\n");

        let private = root.join("private.md");
        fs::write(&private, "p\n")?;
        fs::set_permissions(&private, Permissions::from_mode(0o640))?;
        let mut doc = Document::open(root.clone(), Some("private.md".into()), false)?;
        save_in_place(&mut doc, "q\n")?;
        assert_eq!(fs::metadata(&private)?.permissions().mode() & 0o7777, 0o640);

        File::create(root.join("reference"))?;
        let mut fresh = Document::open(root.clone(), Some("fresh.md".into()), true)?;
        save_in_place(&mut fresh, "new\n")?;
        let bits = |p: &Path| fs::metadata(p).map(|m| m.permissions().mode() & 0o777);
        assert_eq!(
            bits(&root.join("fresh.md"))? & 0o077,
            bits(&root.join("reference"))? & 0o077
        );
        Ok(())
    }

    #[test]
    fn round_trips_bom() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("bom.md"), b"\xEF\xBB\xBF# Title\n")?;
        let mut doc = Document::open(root.clone(), Some("bom.md".into()), false)?;
        assert!(!doc.saved_source().starts_with('\u{FEFF}'));
        assert_eq!(doc.saved_source(), "# Title\n");
        save_in_place(&mut doc, "# Title\nmore\n")?;
        assert_eq!(
            fs::read(root.join("bom.md"))?,
            b"\xEF\xBB\xBF# Title\nmore\n"
        );
        Ok(())
    }

    #[test]
    fn writes_symlink_target() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("real.md"), "r\n")?;
        symlink(root.join("real.md"), root.join("link.md"))?;
        let mut doc = Document::open(root.clone(), Some("link.md".into()), false)?;
        assert_eq!(doc.display_path().as_deref(), Some("link.md"));
        save_in_place(&mut doc, "updated\n")?;
        assert_eq!(fs::read(root.join("real.md"))?, b"updated\n");
        assert!(
            fs::symlink_metadata(root.join("link.md"))?
                .file_type()
                .is_symlink()
        );
        assert_eq!(doc.display_path().as_deref(), Some("link.md"));

        symlink(root.join("gone.md"), root.join("broken.md"))?;
        assert!(Document::open(root.clone(), Some("broken.md".into()), true).is_err());
        Ok(())
    }

    #[test]
    fn detects_disk_changes() -> R {
        let (_g, root) = fixture()?;
        let path = root.join("w.md");
        fs::write(&path, "one\n")?;
        let mut doc = Document::open(root.clone(), Some("w.md".into()), false)?;
        assert_eq!(doc.disk_state(), DiskState::Unchanged);
        fs::write(&path, "two two\n")?;
        assert_eq!(doc.disk_state(), DiskState::Changed);
        doc.reload()?;
        assert_eq!(doc.saved_source(), "two two\n");
        assert_eq!(doc.disk_state(), DiskState::Unchanged);
        // Same bytes, new mtime.
        let f = File::options().write(true).open(&path)?;
        f.set_modified(SystemTime::now() + std::time::Duration::from_secs(5))?;
        drop(f);
        assert_eq!(doc.disk_state(), DiskState::Unchanged);
        fs::remove_file(&path)?;
        assert_eq!(doc.disk_state(), DiskState::Missing);
        Ok(())
    }

    #[test]
    fn rejects_invalid_view_targets() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("bad.md"), b"ok\xff")?;
        fs::create_dir(root.join("dir"))?;
        for name in ["missing.md", "bad.md", "dir"] {
            assert!(
                Document::open(root.clone(), Some(name.into()), false).is_err(),
                "{name}"
            );
        }
        assert!(Document::open(root.clone(), Some("dir".into()), true).is_err());
        assert!(Document::open(root.clone(), Some("nope/a.md".into()), true).is_err());
        let err = Document::open(root.clone(), Some("bad.md".into()), false).unwrap_err();
        assert!(err.to_string().contains("bad.md"));
        Ok(())
    }
}
