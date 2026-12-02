//! Editor state, key routing, prompts and the save/reload flows. No terminal I/O here.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use ratatui::{
    crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    style::Style,
};
use ratatui_textarea::{CursorMove, TextArea, WrapMode};

use crate::{
    clipboard::Clipboard,
    config::{Config, StartLayout},
    diff::{self, Hunk},
    document::{self, DiskState, Document, SavePreparation, SaveTicket},
    navigator::{NavAction, NavTab, Navigator},
    outline::{self, Outline, TaskItem},
    picker::{FileAction, FilePicker},
    recovery,
    stdin::StdinStream,
    workspace,
};
use crate::editing;

pub(crate) const SPLIT_MIN_COLUMNS: u16 = 100;
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const STATUS_TTL: Duration = Duration::from_secs(4);
const RECOVERY_INTERVAL: Duration = Duration::from_secs(2);
const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Edit,
    Split,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    Source,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewScroll {
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
    /// Centre the rendered text near this source row.
    ToRow(usize),
    /// Put the rendered heading with this index into `Outline.headings` at the top.
    ToHeading(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SavePurpose {
    Save,
    Quit,
}

/// A single-line text field used by the path and find prompts.
#[derive(Debug, Default, Clone)]
pub(crate) struct LineField {
    pub(crate) text: String,
    /// Cursor position in characters.
    pub(crate) cursor: usize,
}

impl LineField {
    pub(crate) fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.chars().count();
        Self { text, cursor }
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map_or(self.text.len(), |(i, _)| i)
    }

    pub(crate) fn insert(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        let at = self.byte_at(self.cursor);
        self.text.insert_str(at, &s);
        self.cursor += s.chars().count();
    }

    /// Returns true when the key was a field-editing key.
    pub(crate) fn handle(&mut self, key: &KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let len = self.text.chars().count();
        match key.code {
            KeyCode::Char('u') if ctrl => *self = Self::default(),
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = len,
            KeyCode::Char(c) if !ctrl => self.insert(c.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte_at(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Delete if self.cursor < len => {
                let at = self.byte_at(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfirmKind {
    Quit,
    Overwrite,
    Reload,
    Recover,
}

impl ConfirmKind {
    pub(crate) fn options(self) -> &'static [&'static str] {
        match self {
            ConfirmKind::Quit => &["Save", "Discard", "Cancel"],
            ConfirmKind::Overwrite => &["Cancel", "Overwrite"],
            ConfirmKind::Reload => &["Cancel", "Reload"],
            ConfirmKind::Recover => &["Restore", "Discard"],
        }
    }

    fn cancel_index(self) -> usize {
        self.options()
            .iter()
            .position(|o| *o == "Cancel")
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindField {
    Query,
    Replacement,
    Case,
}

#[derive(Debug)]
pub(crate) enum Prompt {
    Path {
        purpose: SavePurpose,
        base: PathBuf,
        field: LineField,
    },
    Confirm {
        kind: ConfirmKind,
        selected: usize,
        message: String,
        pending: Option<(SaveTicket, SavePurpose)>,
    },
    Find {
        query: LineField,
        replacement: LineField,
        focus: FindField,
        case_sensitive: bool,
    },
    Help,
    Navigator(Navigator),
    Files(FilePicker),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) text: String,
    pub(crate) error: bool,
    shown_at: Option<Instant>,
}

/// An inactive buffer. The active one lives in `App`'s own fields.
struct Parked {
    document: Document,
    editor: TextArea<'static>,
    disk_badge: Option<DiskState>,
    follow: bool,
    baseline: Option<String>,
    recovery_written: Option<String>,
    edit_groups: Vec<EditGroup>,
    edit_redos: Vec<EditGroup>,
}

impl Parked {
    fn is_dirty(&self) -> bool {
        self.editor.lines().join("\n") != self.document.saved_source()
    }
}

pub(crate) struct App {
    pub(crate) editor: TextArea<'static>,
    pub(crate) document: Document,
    read_only: bool,
    clipboard: Box<dyn Clipboard>,
    layout: Layout,
    split_focus: Focus,
    prompt: Option<Prompt>,
    status: Option<Status>,
    exit: bool,
    disk_badge: Option<DiskState>,
    follow: bool,
    scroll_queue: VecDeque<PreviewScroll>,
    last_poll: Option<Instant>,
    last_query: String,
    /// Undo history stack for v3 commands, and its pending redo stack.
    edit_groups: Vec<EditGroup>,
    edit_redos: Vec<EditGroup>,
    /// `Ctrl+D` was pressed; the next key is an editing command.
    pending_prefix: bool,
    wrap: WrapMode,
    pub(crate) config: Config,
    stream: Option<StdinStream>,
    stream_text: String,
    /// Content before the first reload since changes were last dismissed (V2-05).
    pub(crate) baseline: Option<String>,
    change_cache: std::cell::RefCell<Option<(String, Vec<Hunk>)>>,
    change_index: Option<usize>,
    /// Workspace root: where the file picker looks and relative links resolve from.
    pub(crate) root: PathBuf,
    /// Inactive buffers, most recently used first.
    parked: Vec<Parked>,
    recovery_dir: Option<PathBuf>,
    /// The source last written to this buffer's recovery file.
    recovery_written: Option<String>,
    last_recovery_write: Option<Instant>,
    pending_recovery: Option<(PathBuf, String)>,
    /// Scratch sessions save by themselves (V4-05).
    autosave: bool,
    /// The source the last tick saw, and when it last changed.
    autosave_seen: Option<(String, Instant)>,
    /// The source the last autosave tried to write; not retried until it changes.
    autosave_tried: Option<String>,
}

fn ctrl_char(key: &KeyEvent, c: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char(c)
}

fn ctrl_letter(key: &KeyEvent, c: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT)
        && !key.modifiers.contains(KeyModifiers::SUPER)
        && matches!(key.code, KeyCode::Char(x) if x.eq_ignore_ascii_case(&c))
}

fn plain(key: &KeyEvent) -> bool {
    !key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

fn to_u16(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

/// Terminal pastes on macOS separate lines with a bare `\r` (B2).
pub(crate) fn normalize_paste(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn build_editor(source: &str, wrap: WrapMode) -> TextArea<'static> {
    let mut editor = TextArea::new(source.split('\n').map(String::from).collect());
    editor.set_wrap_mode(wrap);
    editor.set_cursor_line_style(Style::default());
    editor
}

/// List continuation for Markdown-aware Enter (VX-03).
/// Returns the marker for the next line and the byte length of the current line's prefix.
fn list_continuation(line: &str) -> Option<(String, usize)> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = line.split_at(indent_len);
    let bytes = rest.as_bytes();
    let (next, marker_len) = if let Some(after) = rest.strip_prefix("> ") {
        let _ = after;
        ("> ".to_string(), 2)
    } else if bytes.len() >= 2 && matches!(bytes[0], b'-' | b'*' | b'+') && bytes[1] == b' ' {
        let bullet = bytes[0] as char;
        let after = &rest[2..];
        if ["[ ] ", "[x] ", "[X] "]
            .iter()
            .any(|t| after.starts_with(t))
        {
            (format!("{bullet} [ ] "), 6)
        } else {
            (format!("{bullet} "), 2)
        }
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let tail = &rest[digits..];
        if digits == 0 || digits > 9 || !(tail.starts_with(". ") || tail.starts_with(") ")) {
            return None;
        }
        let n: u64 = rest[..digits].parse().ok()?;
        (format!("{}{} ", n + 1, &tail[..1]), digits + 2)
    };
    Some((format!("{indent}{next}"), indent_len + marker_len))
}

struct EditGroup {
    before: String,
    after: String,
}

impl App {
    pub(crate) fn new(document: Document, read_only: bool, clipboard: Box<dyn Clipboard>) -> Self {
        let editor = build_editor(document.saved_source(), WrapMode::WordOrGlyph);
        let root = document.launch_dir().to_path_buf();
        App {
            editor,
            document,
            read_only,
            clipboard,
            layout: if read_only {
                Layout::Preview
            } else {
                Layout::Edit
            },
            split_focus: Focus::Source,
            prompt: None,
            status: None,
            exit: false,
            disk_badge: None,
            follow: false,
            scroll_queue: VecDeque::new(),
            last_poll: None,
            last_query: String::new(),
            edit_groups: Vec::new(),
            edit_redos: Vec::new(),
            pending_prefix: false,
            wrap: WrapMode::WordOrGlyph,
            config: Config::default(),
            stream: None,
            stream_text: String::new(),
            baseline: None,
            change_cache: std::cell::RefCell::new(None),
            change_index: None,
            root,
            parked: Vec::new(),
            recovery_dir: None,
            recovery_written: None,
            last_recovery_write: None,
            pending_recovery: None,
            autosave: false,
            autosave_seen: None,
            autosave_tried: None,
        }
    }

    pub(crate) fn set_recovery_dir(&mut self, dir: Option<PathBuf>) {
        self.recovery_dir = dir.filter(|_| !self.read_only && self.config.recovery);
    }

    fn recovery_file(&self, path: Option<&Path>) -> Option<PathBuf> {
        self.recovery_dir
            .as_deref()
            .map(|d| recovery::file_for(d, path, std::process::id()))
    }

    fn write_recovery(&mut self, now: Instant, force: bool) {
        let Some(file) = self.recovery_file(self.document.path()) else {
            return;
        };
        if !self.is_dirty() {
            if self.recovery_written.take().is_some() {
                let _ = std::fs::remove_file(&file);
            }
            return;
        }
        let source = self.source();
        let throttled = !force
            && self
                .last_recovery_write
                .is_some_and(|at| now.duration_since(at) < RECOVERY_INTERVAL);
        if self.recovery_written.as_deref() == Some(source.as_str()) || throttled {
            return;
        }
        let snapshot = recovery::Snapshot {
            path: self.document.path().map(Path::to_path_buf),
            pid: std::process::id(),
            saved_at: recovery::now_secs(),
            source,
        };
        match recovery::write(&file, &snapshot) {
            Ok(()) => {
                self.recovery_written = Some(snapshot.source);
                self.last_recovery_write = Some(now);
            }
            Err(e) => {
                self.set_status(format!("Recovery off: {e}"), true);
                self.recovery_dir = None;
            }
        }
    }

    /// Offer a dead session's unsaved edits for the active file.
    pub(crate) fn offer_recovery(&mut self) {
        let (Some(dir), Some(path)) = (
            self.recovery_dir.clone(),
            self.document.path().map(Path::to_path_buf),
        ) else {
            return;
        };
        let Some((file, snapshot)) = recovery::orphans(&dir)
            .into_iter()
            .find(|(_, s)| s.path.as_deref() == Some(path.as_path()))
        else {
            return;
        };
        if snapshot.source == self.document.saved_source() {
            let _ = std::fs::remove_file(&file);
            return;
        }
        let age = workspace::format_age(recovery::now_secs().saturating_sub(snapshot.saved_at));
        self.pending_recovery = Some((file, snapshot.source));
        self.prompt = Some(Prompt::Confirm {
            kind: ConfirmKind::Recover,
            selected: 0,
            message: format!("Recover unsaved edits from {age} ago?"),
            pending: None,
        });
    }

    /// `--recover N` for an untitled draft: start dirty with its text.
    pub(crate) fn restore_draft(&mut self, source: &str) {
        self.editor = build_editor(source, self.wrap);
        self.edit_groups.clear();
        self.edit_redos.clear();
        self.set_status("Restored an unsaved draft — save to keep it", false);
    }

    /// Normal exit: every buffer was saved or discarded, so drop this process's files.
    pub(crate) fn remove_recovery_files(&self) {
        let paths = std::iter::once(self.document.path())
            .chain(self.parked.iter().map(|p| p.document.path()));
        for path in paths {
            if let Some(file) = self.recovery_file(path) {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    pub(crate) fn set_root(&mut self, root: PathBuf) {
        self.root = root;
    }

    pub(crate) fn enable_autosave(&mut self) {
        self.autosave = !self.read_only;
    }

    pub(crate) fn autosave(&self) -> bool {
        self.autosave
    }

    fn autosave_ready(&self) -> bool {
        self.autosave
            && self.prompt.is_none()
            && self.disk_badge.is_none()
            && self.document.path().is_some()
            && self.is_dirty()
    }

    /// Save now, keeping the status that was showing when the save succeeds.
    fn autosave_now(&mut self) {
        self.autosave_tried = Some(self.source());
        let status = self.status.take();
        self.save(SavePurpose::Save);
        if !self.is_dirty() && !status.as_ref().is_some_and(|s| s.text.contains("save to keep")) {
            self.status = status;
        }
    }

    fn autosave_tick(&mut self, now: Instant) {
        if !self.autosave_ready() {
            self.autosave_seen = None;
            return;
        }
        let source = self.source();
        if self.autosave_tried.as_deref() == Some(source.as_str()) {
            return;
        }
        match &self.autosave_seen {
            Some((seen, at)) if *seen == source => {
                if now.duration_since(*at) >= AUTOSAVE_DELAY {
                    self.autosave_now();
                }
            }
            _ => self.autosave_seen = Some((source, now)),
        }
    }

    /// Before switching buffers or quitting.
    fn flush_autosave(&mut self) {
        if self.autosave_ready() {
            self.autosave_now();
        }
    }

    fn swap_active(&mut self, p: &mut Parked) {
        std::mem::swap(&mut self.document, &mut p.document);
        std::mem::swap(&mut self.editor, &mut p.editor);
        std::mem::swap(&mut self.disk_badge, &mut p.disk_badge);
        std::mem::swap(&mut self.follow, &mut p.follow);
        std::mem::swap(&mut self.baseline, &mut p.baseline);
        std::mem::swap(&mut self.recovery_written, &mut p.recovery_written);
        std::mem::swap(&mut self.edit_groups, &mut p.edit_groups);
        std::mem::swap(&mut self.edit_redos, &mut p.edit_redos);
        self.change_cache.replace(None);
        self.change_index = None;
        self.scroll_queue.clear();
        // Check the newly shown file on the next tick.
        self.last_poll = None;
        self.autosave_seen = None;
        self.autosave_tried = None;
    }

    /// Show parked buffer `i`; the previously active buffer becomes `parked[0]`.
    fn switch_to(&mut self, i: usize) {
        self.flush_autosave();
        self.write_recovery(Instant::now(), true);
        let mut p = self.parked.remove(i);
        self.swap_active(&mut p);
        self.parked.insert(0, p);
    }

    /// Park another buffer behind the active one (launch order).
    pub(crate) fn add_buffer(&mut self, document: Document) {
        let editor = build_editor(document.saved_source(), self.wrap);
        let follow = self.read_only && self.config.follow;
        self.parked.push(Parked {
            document,
            editor,
            disk_badge: None,
            follow,
            baseline: None,
            recovery_written: None,
            edit_groups: Vec::new(),
            edit_redos: Vec::new(),
        });
    }

    /// Show `path`, an existing file, opening it as a new buffer if needed.
    pub(crate) fn open_path(&mut self, path: &Path) -> std::io::Result<()> {
        let canonical = path.canonicalize()?;
        if self.document.path() == Some(canonical.as_path()) {
            return Ok(());
        }
        if let Some(i) = self
            .parked
            .iter()
            .position(|p| p.document.path() == Some(canonical.as_path()))
        {
            self.switch_to(i);
            return Ok(());
        }
        let typed = path
            .strip_prefix(&self.root)
            .map_or_else(|_| path.to_path_buf(), Path::to_path_buf);
        let document = Document::open(self.root.clone(), Some(typed), !self.read_only)?;
        self.add_buffer(document);
        self.switch_to(self.parked.len() - 1);
        self.offer_recovery();
        Ok(())
    }

    /// (open buffers, buffers with unsaved edits)
    pub(crate) fn buffer_counts(&self) -> (usize, usize) {
        let parked_dirty = if self.read_only {
            0
        } else {
            self.parked.iter().filter(|p| p.is_dirty()).count()
        };
        (
            1 + self.parked.len(),
            usize::from(self.is_dirty()) + parked_dirty,
        )
    }

    /// Walk buffers with unsaved edits, asking Save / Discard / Cancel for each, then exit.
    fn begin_quit(&mut self) {
        self.flush_autosave();
        if !self.is_dirty()
            && !self.read_only
            && let Some(i) = self.parked.iter().position(Parked::is_dirty)
        {
            self.switch_to(i);
        }
        if !self.is_dirty() {
            self.exit = true;
            return;
        }
        let (_, unsaved) = self.buffer_counts();
        let message = if unsaved > 1 {
            format!(
                "Save changes to {}? ({unsaved} files unsaved)",
                self.doc_label()
            )
        } else {
            "Save changes before quitting?".into()
        };
        self.prompt = Some(Prompt::Confirm {
            kind: ConfirmKind::Quit,
            selected: ConfirmKind::Quit.cancel_index(),
            message,
            pending: None,
        });
    }

    pub(crate) fn attach_stdin(&mut self, stream: StdinStream) {
        self.stream = Some(stream);
        self.follow = true;
    }

    /// Header title: `stdin` while streaming, otherwise the document label.
    pub(crate) fn title(&self) -> String {
        match &self.stream {
            Some(s) if s.is_done() => "stdin".into(),
            Some(_) => "stdin · reading…".into(),
            None => self.doc_label(),
        }
    }

    fn pump_stdin(&mut self) {
        let Some(stream) = &mut self.stream else {
            return;
        };
        let text = stream.drain();
        if text.is_empty() {
            return;
        }
        let text = if self.stream_text.is_empty() {
            text.strip_prefix('\u{FEFF}').unwrap_or(&text).to_owned()
        } else {
            text
        };
        self.stream_text.push_str(&text);
        // Read-only: rebuilding loses no undo history.
        self.editor = build_editor(&self.stream_text.replace("\r\n", "\n"), self.wrap);
        self.edit_groups.clear();
        self.edit_redos.clear();
    }

    pub(crate) fn apply_config(&mut self, config: Config, warning: Option<String>) {
        self.wrap = if config.wrap {
            WrapMode::WordOrGlyph
        } else {
            WrapMode::None
        };
        self.editor.set_wrap_mode(self.wrap);
        if self.read_only {
            self.follow |= config.follow;
        } else {
            self.layout = match config.layout {
                StartLayout::Edit => Layout::Edit,
                StartLayout::Split => Layout::Split,
                StartLayout::Preview => Layout::Preview,
            };
        }
        if let Some(warning) = warning {
            self.set_status(warning, true);
        }
        self.config = config;
    }

    // ----- state for the UI -----

    pub(crate) fn source(&self) -> String {
        self.editor.lines().join("\n")
    }

    pub(crate) fn should_exit(&self) -> bool {
        self.exit
    }

    pub(crate) fn read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn layout(&self) -> Layout {
        self.layout
    }

    pub(crate) fn focus(&self) -> Focus {
        match self.layout {
            Layout::Edit => Focus::Source,
            Layout::Preview => Focus::Preview,
            Layout::Split => self.split_focus,
        }
    }

    pub(crate) fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    pub(crate) fn status(&self) -> Option<&Status> {
        self.status.as_ref()
    }

    pub(crate) fn disk_badge(&self) -> Option<DiskState> {
        self.disk_badge
    }

    pub(crate) fn follow(&self) -> bool {
        self.follow
    }

    pub(crate) fn is_dirty(&self) -> bool {
        !self.read_only && self.source() != self.document.saved_source()
    }

    pub(crate) fn take_preview_scroll(&mut self) -> Option<PreviewScroll> {
        self.scroll_queue.pop_front()
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some(Status {
            text: text.into(),
            error,
            shown_at: None,
        });
    }

    fn doc_label(&self) -> String {
        self.document
            .display_path()
            .unwrap_or_else(|| "Untitled".into())
    }

    // ----- events -----

    pub(crate) fn handle_event(&mut self, event: Event, columns: u16, home: Option<&Path>) {
        let columns = match event {
            Event::Resize(w, _) => w,
            _ => columns,
        };
        if self.layout == Layout::Split && columns < SPLIT_MIN_COLUMNS {
            self.layout = Layout::Edit;
            self.split_focus = Focus::Source;
        }
        match event {
            Event::Paste(text) => self.handle_paste(&normalize_paste(&text)),
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                self.handle_key(key, columns, home)
            }
            _ => {}
        }
    }

    fn handle_paste(&mut self, text: &str) {
        let editable = !self.read_only && self.focus() == Focus::Source;
        match &mut self.prompt {
            Some(Prompt::Path { field, .. }) => field.insert(&text.replace('\n', " ")),
            Some(Prompt::Find { query, replacement, focus, .. }) => {
                let text = text.replace('\n', " ");
                match *focus {
                    FindField::Query => query.insert(&text),
                    FindField::Replacement => replacement.insert(&text),
                    FindField::Case => {}
                }
            }
            Some(Prompt::Navigator(nav)) => nav.filter.insert(&text.replace('\n', " ")),
            Some(Prompt::Files(p)) => p.filter.insert(&text.replace('\n', " ")),
            Some(_) => {}
            None if editable => {
                self.pending_prefix = false;
                let before = self.source();
                self.editor.insert_str(text);
                self.record_group(before);
            }
            None => {}
        }
    }

    fn handle_key(&mut self, key: KeyEvent, columns: u16, home: Option<&Path>) {
        if self.prompt.is_some() {
            self.pending_prefix = false;
            self.handle_prompt_key(key, home);
        } else if self.read_only {
            self.handle_viewer_key(key);
        } else if self.pending_prefix {
            self.handle_editing_key(key);
        } else if !self.handle_shortcut(&key, columns) {
            match self.focus() {
                Focus::Source => self.handle_source_key(key),
                Focus::Preview if plain(&key) && matches!(key.code, KeyCode::Char(']' | '[')) => {
                    self.step_change(key.code == KeyCode::Char(']'))
                }
                Focus::Preview => {
                    if let Some(intent) = Self::scroll_intent(&key, false) {
                        self.queue_scroll(intent);
                    }
                }
            }
        }
    }

    fn scroll_intent(key: &KeyEvent, letters: bool) -> Option<PreviewScroll> {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        Some(match key.code {
            KeyCode::Up => PreviewScroll::Up,
            KeyCode::Down => PreviewScroll::Down,
            KeyCode::PageUp => PreviewScroll::PageUp,
            KeyCode::PageDown => PreviewScroll::PageDown,
            KeyCode::Home => PreviewScroll::Top,
            KeyCode::End => PreviewScroll::Bottom,
            KeyCode::Char('k') if letters => PreviewScroll::Up,
            KeyCode::Char('j') if letters => PreviewScroll::Down,
            KeyCode::Char('b') if letters => PreviewScroll::PageUp,
            KeyCode::Char(' ') if letters => PreviewScroll::PageDown,
            KeyCode::Char('g') if letters => PreviewScroll::Top,
            KeyCode::Char('G') if letters => PreviewScroll::Bottom,
            _ => return None,
        })
    }

    pub(crate) fn jump_to_row(&mut self, row: usize) {
        self.editor.cancel_selection();
        self.editor.move_cursor(CursorMove::Jump(to_u16(row), 0));
        self.queue_scroll(PreviewScroll::ToRow(row));
    }

    pub(crate) fn jump_to_heading(&mut self, index: usize, row: usize) {
        self.editor.cancel_selection();
        self.editor.move_cursor(CursorMove::Jump(to_u16(row), 0));
        self.queue_scroll(PreviewScroll::ToHeading(index));
    }

    fn queue_scroll(&mut self, intent: PreviewScroll) {
        match intent {
            PreviewScroll::Bottom => self.follow = true,
            PreviewScroll::Up
            | PreviewScroll::PageUp
            | PreviewScroll::Top
            | PreviewScroll::ToRow(_)
            | PreviewScroll::ToHeading(_) => self.follow = false,
            PreviewScroll::Down | PreviewScroll::PageDown => {}
        }
        self.scroll_queue.push_back(intent);
    }

    fn handle_viewer_key(&mut self, key: KeyEvent) {
        if ctrl_char(&key, 'q')
            || (plain(&key) && matches!(key.code, KeyCode::Char('q') | KeyCode::Esc))
        {
            self.exit = true;
        } else if ctrl_char(&key, 'g') || key.code == KeyCode::F(1) {
            self.prompt = Some(Prompt::Help);
        } else if key.code == KeyCode::F(5)
            || ctrl_char(&key, 'n')
            || (plain(&key) && key.code == KeyCode::Char('o'))
        {
            self.open_navigator(NavTab::Outline);
        } else if key.code == KeyCode::F(4)
            || ctrl_char(&key, 'b')
            || (plain(&key) && key.code == KeyCode::Char('f'))
        {
            self.open_files();
        } else if plain(&key) && key.code == KeyCode::Char('t') {
            self.open_navigator(NavTab::Tasks);
        } else if plain(&key) && key.code == KeyCode::Char('c') {
            self.open_navigator(NavTab::Changes);
        } else if plain(&key) && matches!(key.code, KeyCode::Char(']' | '[')) {
            self.step_change(key.code == KeyCode::Char(']'));
        } else if ctrl_char(&key, 'f') {
            self.open_find();
        } else if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) || ctrl_char(&key, 'd') {
            self.set_status("Read-only — open without --view to edit", true);
        } else if let Some(intent) = Self::scroll_intent(&key, true) {
            self.queue_scroll(intent);
        }
    }

    fn handle_editing_key(&mut self, key: KeyEvent) {
        self.pending_prefix = false;
        if self.status.as_ref().is_some_and(|s| s.text == "Ctrl+D …") {
            self.status = None;
        }
        if key.code == KeyCode::Esc {
            return;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            self.set_status("Unknown editing key — Ctrl+D b/i/c/s/l/h/H/x", true);
            return;
        }
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Char('b') if !shift => self.apply_format(editing::Format::Bold),
            KeyCode::Char('i') if !shift => self.apply_format(editing::Format::Italic),
            KeyCode::Char('c') if !shift => self.apply_format(editing::Format::Code),
            KeyCode::Char('s') if !shift => self.apply_format(editing::Format::Strikethrough),
            KeyCode::Char('l') if !shift => self.apply_format(editing::Format::Link),
            KeyCode::Char('h') if !shift => self.apply_heading(true),
            KeyCode::Char('H') => self.apply_heading(false),
            KeyCode::Char('x') if !shift => self.toggle_task_at_cursor(),
            KeyCode::Up => {
                let before = self.source();
                self.move_line(true);
                self.record_group(before);
            }
            KeyCode::Down => {
                let before = self.source();
                self.move_line(false);
                self.record_group(before);
            }
            _ => self.set_status("Unknown editing key — Ctrl+D b/i/c/s/l/h/H/x", true),
        }
    }

    fn apply_format(&mut self, format: editing::Format) {
        if self.read_only {
            self.set_status("Read-only — open without --view to edit", true);
            return;
        }
        let selection = self
            .editor
            .selection_range()
            .map(|((r1, c1), (r2, c2))| editing::Selection {
                start: editing::Position::new(r1, c1),
                end: editing::Position::new(r2, c2),
            });
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        let Some(edit) = editing::format_edit(
            self.editor.lines(),
            selection,
            editing::Position::new(row, col),
            format,
        ) else {
            self.set_status("Nothing to format", false);
            return;
        };
        self.apply_edit(edit);
    }

    fn apply_heading(&mut self, promote: bool) {
        if self.read_only {
            self.set_status("Read-only — open without --view to edit", true);
            return;
        }
        let row = self.editor.cursor().0;
        let Some(edit) = editing::heading_edit(self.editor.lines(), row, promote) else {
            self.set_status("Nothing to change", false);
            return;
        };
        self.apply_edit(edit);
    }

    /// App-level shortcuts. Returns true when the key was consumed.
    fn handle_shortcut(&mut self, key: &KeyEvent, columns: u16) -> bool {
        let source_focus = self.focus() == Focus::Source;
        if ctrl_char(key, 's') {
            self.save(SavePurpose::Save);
        } else if key.code == KeyCode::F(2) || ctrl_char(key, 'o') {
            self.open_save_as(SavePurpose::Save);
        } else if key.code == KeyCode::F(3) || ctrl_char(key, 'p') {
            self.cycle_layout(columns);
        } else if key.code == KeyCode::F(6) || ctrl_char(key, 't') {
            if self.layout == Layout::Split {
                self.split_focus = match self.split_focus {
                    Focus::Source => Focus::Preview,
                    Focus::Preview => Focus::Source,
                };
            }
        } else if ctrl_char(key, 'q') {
            self.begin_quit();
        } else if key.code == KeyCode::F(5) || ctrl_char(key, 'n') {
            self.navigate();
        } else if key.code == KeyCode::F(4) || ctrl_char(key, 'b') {
            self.open_files();
        } else if ctrl_char(key, 'd') {
            if source_focus {
                self.pending_prefix = true;
                self.set_status("Ctrl+D …", false);
            } else {
                self.set_status("Focus the source to edit — F6 switches focus", false);
            }
        } else if ctrl_char(key, 'g') || key.code == KeyCode::F(1) {
            self.prompt = Some(Prompt::Help);
        } else if ctrl_char(key, 'f') {
            self.open_find();
        } else if ctrl_char(key, 'l') {
            self.request_reload();
        } else if ctrl_char(key, 'v') {
            // Deliberately unbound: the textarea would page down. Paste is Cmd+V.
        } else if ctrl_char(key, 'z') {
            if source_focus {
                self.undo_edit();
            }
        } else if ctrl_char(key, 'y') {
            if source_focus {
                self.redo_edit();
            }
        } else if ctrl_char(key, 'c') {
            self.copy_selection(false);
        } else if ctrl_char(key, 'x') {
            if source_focus {
                self.copy_selection(true);
            }
        } else {
            return false;
        }
        true
    }

    pub(crate) fn outline(&self) -> Outline {
        outline::parse(&self.source())
    }

    /// Ctrl+D x: flip the task box on the cursor's line.
    fn toggle_task_at_cursor(&mut self) {
        let row = self.editor.cursor().0;
        let line = self.editor.lines()[row].clone();
        match outline::task_on_line(&line) {
            Some((col, checked)) => self.toggle_task(&TaskItem {
                row,
                col,
                checked,
                text: String::new(),
            }),
            None => self.set_status("No task on this line", false),
        }
    }

    /// Flip one checkbox as an ordinary edit. A clean buffer with a file saves at once.
    pub(crate) fn toggle_task(&mut self, task: &TaskItem) {
        if self.read_only {
            self.set_status("Read-only — open without --view to tick tasks", true);
            return;
        }
        let was_clean = !self.is_dirty();
        let before = self.source();
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        self.editor.cancel_selection();
        self.editor
            .move_cursor(CursorMove::Jump(to_u16(task.row), to_u16(task.col)));
        self.editor.delete_next_char();
        self.editor
            .insert_char(if task.checked { ' ' } else { 'x' });
        self.editor
            .move_cursor(CursorMove::Jump(to_u16(row), to_u16(col)));
        self.record_group(before);
        if was_clean && self.document.path().is_some() {
            self.save(SavePurpose::Save);
        }
    }

    pub(crate) fn open_buffers(&self) -> Vec<(PathBuf, bool)> {
        let active = self
            .document
            .path()
            .map(|p| (p.to_path_buf(), self.is_dirty()));
        let parked = self.parked.iter().filter_map(|p| {
            p.document
                .path()
                .map(|path| (path.to_path_buf(), !self.read_only && p.is_dirty()))
        });
        active.into_iter().chain(parked).collect()
    }

    pub(crate) fn open_files(&mut self) {
        let entries = workspace::scan(&self.root, &self.config.files.ignore);
        let previous = self
            .parked
            .first()
            .and_then(|p| p.document.path())
            .map(Path::to_path_buf);
        let picker = FilePicker::new(entries, self.open_buffers(), previous);
        self.prompt = Some(Prompt::Files(if self.read_only {
            picker
        } else {
            picker.allow_create(self.root.clone())
        }));
    }

    fn open_and_report(&mut self, path: &Path) {
        if let Err(e) = self.open_path(path) {
            self.set_status(format!("Can't open: {e}"), true);
        }
    }

    fn open_navigator(&mut self, tab: NavTab) {
        self.prompt = Some(Prompt::Navigator(Navigator::new(tab)));
    }

    /// Ctrl+N: follow the link under the cursor, or open the Navigator.
    fn navigate(&mut self) {
        let outline = self.outline();
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        let link = outline
            .links
            .iter()
            .find(|l| l.row == row && l.start <= col && col < l.end);
        match link {
            Some(link) => self.follow_link(&link.dest.clone(), &outline),
            None => self.open_navigator(NavTab::Outline),
        }
    }

    fn follow_link(&mut self, dest: &str, outline: &Outline) {
        if let Some(anchor) = dest.strip_prefix('#') {
            self.jump_to_anchor(anchor, outline);
            return;
        }
        let (file, anchor) = dest.split_once('#').unwrap_or((dest, ""));
        let file = file.replace("%20", " ");
        if !file.contains("://")
            && !file.starts_with("mailto:")
            && workspace::is_markdown(Path::new(&file))
        {
            let target = self.document.save_base().join(&file);
            if !target.is_file() {
                self.set_status(format!("Not found: {}", target.display()), true);
                return;
            }
            self.open_and_report(&target);
            if !anchor.is_empty() {
                let outline = self.outline();
                self.jump_to_anchor(anchor, &outline);
            }
            return;
        }
        match self.clipboard.copy(dest) {
            Ok(()) => self.set_status(format!("Link copied: {dest}"), false),
            Err(e) => self.set_status(format!("Clipboard unavailable: {e}"), true),
        }
    }

    fn jump_to_anchor(&mut self, anchor: &str, outline: &Outline) {
        let anchor = anchor.to_lowercase();
        match outline.headings.iter().position(|h| h.anchor == anchor) {
            Some(i) => self.jump_to_heading(i, outline.headings[i].row),
            None => self.set_status(format!("No heading #{anchor}"), true),
        }
    }

    fn copy_selection(&mut self, cut: bool) {
        if self.editor.selection_range().is_none() {
            self.set_status("Nothing selected — Ctrl+Q quits", false);
            return;
        }
        let before = self.source();
        if cut {
            self.editor.cut();
            self.record_group(before);
        } else {
            self.editor.copy();
            self.editor.cancel_selection();
        }
        let text = self.editor.yank_text();
        if let Err(e) = self.clipboard.copy(&text) {
            self.set_status(format!("Clipboard unavailable: {e}"), true);
        }
    }

    fn cycle_layout(&mut self, columns: u16) {
        let wide = columns >= SPLIT_MIN_COLUMNS;
        self.layout = match (self.layout, wide) {
            (Layout::Edit, true) => Layout::Split,
            (Layout::Edit, false) => Layout::Preview,
            (Layout::Split, _) => Layout::Preview,
            (Layout::Preview, _) => Layout::Edit,
        };
        self.split_focus = Focus::Source;
    }

    fn handle_source_key(&mut self, key: KeyEvent) {
        let before = self.source();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let sup = key.modifiers.contains(KeyModifiers::SUPER);
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) && !ctrl && !alt && !sup {
            self.indent(if key.code == KeyCode::BackTab {
                editing::Indent::Out
            } else {
                editing::Indent::In
            });
            return;
        }
        if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            self.markdown_enter();
            self.record_group(before);
            return;
        }
        match key.code {
            KeyCode::Char('u') if ctrl && !alt => {
                self.delete_to_line_start();
                true
            }
            KeyCode::Backspace if sup => {
                self.delete_to_line_start();
                true
            }
            KeyCode::Char('k') if ctrl && !alt => {
                self.editor.delete_line_by_end();
                true
            }
            KeyCode::Delete if sup => {
                self.editor.delete_line_by_end();
                true
            }
            KeyCode::Char('w') if ctrl && !alt => {
                self.editor.delete_word();
                true
            }
            KeyCode::Backspace if alt || ctrl => {
                self.editor.delete_word();
                true
            }
            KeyCode::Delete if alt || ctrl => {
                self.editor.delete_next_word();
                true
            }
            KeyCode::Left if sup => {
                self.editor.move_cursor(CursorMove::Head);
                true
            }
            KeyCode::Right if sup => {
                self.editor.move_cursor(CursorMove::End);
                true
            }
            KeyCode::Up if sup => {
                self.editor.move_cursor(CursorMove::Top);
                true
            }
            KeyCode::Down if sup => {
                self.editor.move_cursor(CursorMove::Bottom);
                true
            }
            KeyCode::Up if alt || ctrl => {
                self.move_line(true);
                true
            }
            KeyCode::Down if alt || ctrl => {
                self.move_line(false);
                true
            }
            _ => {
                self.editor.input(key);
                false
            }
        };
        self.record_group(before);
    }

    fn delete_to_line_start(&mut self) {
        self.editor.delete_line_by_head();
    }

    /// Tab / Shift+Tab: indent or outdent the cursor's line or the selected lines.
    fn indent(&mut self, dir: editing::Indent) {
        let lines = self.editor.lines().to_vec();
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        let selection = self
            .editor
            .selection_range()
            .map(|((sr, sc), (er, ec))| editing::Selection {
                start: editing::Position::new(sr, sc),
                end: editing::Position::new(er, ec),
            });
        match editing::indent_edit(&lines, editing::Position::new(row, col), selection, dir) {
            Some(edit) => self.apply_edit(edit),
            None => {
                let msg = match dir {
                    editing::Indent::In => "Nothing to indent",
                    editing::Indent::Out => "Nothing to outdent",
                };
                self.set_status(msg, false);
            }
        }
    }

    /// Swap the current line with its neighbour, keeping the cursor on the moved line.
    /// One replacement over both rows preserves empty lines and trailing newlines.
    fn move_line(&mut self, up: bool) {
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        let lines = self.editor.lines();
        // A trailing empty line represents a final newline in the editable text;
        // it is not a real line to swap with.
        let real = if lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
            lines.len() - 1
        } else {
            lines.len()
        };
        if row >= real || (up && row == 0) || (!up && row + 1 >= real) {
            return;
        }
        let upper = if up { row - 1 } else { row };
        let lower = upper + 1;
        let lower_cols = to_u16(lines[lower].chars().count());
        let first = lines[upper].clone();
        let second = lines[lower].clone();
        let target = if up { upper } else { lower };

        self.editor.cancel_selection();
        self.editor
            .move_cursor(CursorMove::Jump(to_u16(upper), 0));
        self.editor.start_selection();
        self.editor
            .move_cursor(CursorMove::Jump(to_u16(lower), lower_cols));
        self.editor.insert_str(format!("{second}\n{first}"));
        self.editor
            .move_cursor(CursorMove::Jump(to_u16(target), to_u16(col)));
    }

    fn markdown_enter(&mut self) {
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        let line = &self.editor.lines()[row];
        let col_byte = line.char_indices().nth(col).map_or(line.len(), |(i, _)| i);
        match list_continuation(line) {
            Some((_, prefix)) if col_byte == line.len() && line.len() == prefix => {
                // An empty item: remove the marker instead of continuing.
                self.editor.cancel_selection();
                self.editor.delete_line_by_head();
            }
            Some((next, prefix))
                if col_byte >= prefix && self.editor.selection_range().is_none() =>
            {
                self.editor.insert_str(format!("\n{next}"));
            }
            _ => self.editor.insert_newline(),
        }
    }

    // ----- prompts -----

    /// Picker create row: open the file if it exists, else a new buffer created on first save.
    fn create_note(&mut self, path: &Path) {
        if path.exists() {
            self.open_and_report(path);
            return;
        }
        // Document::open needs the folder to exist.
        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            self.set_status(format!("Can't create {}: {e}", parent.display()), true);
            return;
        }
        let rel = path.strip_prefix(&self.root).unwrap_or(path).to_path_buf();
        let document = match Document::open(self.root.clone(), Some(rel.clone()), true) {
            Ok(document) => document,
            Err(e) => {
                self.set_status(format!("Can't open: {e}"), true);
                return;
            }
        };
        if self.document.path() == document.path() {
            return;
        }
        match self
            .parked
            .iter()
            .position(|p| p.document.path() == document.path())
        {
            Some(i) => {
                self.switch_to(i);
                self.offer_recovery();
            }
            None => {
                self.add_buffer(document);
                self.switch_to(self.parked.len() - 1);
                self.offer_recovery();
                // Keep a failed save of the previous buffer visible.
                if !self.status.as_ref().is_some_and(|s| s.error) {
                    self.set_status(
                        format!("New note {} — created on first save", rel.display()),
                        false,
                    );
                }
            }
        }
    }

    fn handle_prompt_key(&mut self, key: KeyEvent, home: Option<&Path>) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        match prompt {
            Prompt::Help => {}
            Prompt::Files(mut picker) => match picker.handle(&key) {
                FileAction::Stay => self.prompt = Some(Prompt::Files(picker)),
                FileAction::Close => {}
                FileAction::Open(path) => self.open_and_report(&path),
                FileAction::Create(path) => self.create_note(&path),
                FileAction::Invalid(message) => {
                    self.set_status(message, true);
                    self.prompt = Some(Prompt::Files(picker));
                }
            },
            Prompt::Navigator(mut nav) => {
                let outline = self.outline();
                let hunks = self.changes();
                match nav.handle(&key, &outline, &hunks) {
                    NavAction::Stay => self.prompt = Some(Prompt::Navigator(nav)),
                    NavAction::Close => {}
                    NavAction::JumpHeading(i) => self.jump_to_heading(i, outline.headings[i].row),
                    NavAction::JumpRow(row) => self.jump_to_row(row),
                    NavAction::DismissChanges => self.dismiss_changes(),
                    NavAction::Toggle(i) => {
                        self.toggle_task(&outline.tasks[i]);
                        if self.prompt.is_none() {
                            self.prompt = Some(Prompt::Navigator(nav));
                        }
                    }
                }
            }
            Prompt::Path {
                purpose,
                base,
                mut field,
            } => match key.code {
                KeyCode::Esc => self.set_status("Save cancelled", false),
                KeyCode::Enter => self.submit_path(purpose, &base, &field.text, home),
                _ => {
                    field.handle(&key);
                    self.prompt = Some(Prompt::Path {
                        purpose,
                        base,
                        field,
                    });
                }
            },
            Prompt::Find {
                mut query,
                mut replacement,
                mut focus,
                mut case_sensitive,
            } => {
                if key.code == KeyCode::Esc {
                    let _ = self.editor.set_search_pattern("");
                    return;
                }
                if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
                    focus = match (focus, key.code) {
                        (FindField::Query, KeyCode::Tab) => FindField::Replacement,
                        (FindField::Replacement, KeyCode::Tab) => FindField::Case,
                        (FindField::Case, KeyCode::Tab) => FindField::Query,
                        (FindField::Query, _) => FindField::Case,
                        (FindField::Case, _) => FindField::Replacement,
                        (FindField::Replacement, _) => FindField::Query,
                    };
                } else if key.code == KeyCode::Char(' ') && key.modifiers.is_empty() && focus == FindField::Case {
                    case_sensitive = !case_sensitive;
                    self.set_highlight(&query.text, case_sensitive);
                } else if key.code == KeyCode::Enter || ctrl_letter(&key, 'f') {
                    let back = key.modifiers.contains(KeyModifiers::SHIFT);
                    self.find_with(&query.text, case_sensitive, back);
                } else if ctrl_char(&key, 'z') {
                    self.undo_edit();
                } else if ctrl_char(&key, 'y') {
                    self.redo_edit();
                } else if ctrl_letter(&key, 'r') {
                    if self.read_only {
                        self.set_status("Read-only — open without --view to edit", true);
                    } else if key.modifiers.contains(KeyModifiers::SHIFT) {
                        self.replace_all(&query.text, &replacement.text, case_sensitive);
                    } else {
                        self.replace_current(&query.text, &replacement.text, case_sensitive);
                    }
                } else {
                    match focus {
                        FindField::Query => {
                            query.handle(&key);
                            self.last_query = query.text.clone();
                            self.set_highlight(&query.text, case_sensitive);
                        }
                        FindField::Replacement => {
                            replacement.handle(&key);
                        }
                        FindField::Case => {}
                    }
                }
                self.prompt = Some(Prompt::Find {
                    query,
                    replacement,
                    focus,
                    case_sensitive,
                });
            }
            Prompt::Confirm {
                kind,
                mut selected,
                message,
                pending,
            } => {
                let options = kind.options();
                let hotkey = match key.code {
                    KeyCode::Char(c) if plain(&key) => options
                        .iter()
                        .position(|o| o.starts_with(c.to_ascii_uppercase())),
                    _ => None,
                };
                match key.code {
                    KeyCode::Esc => self.confirm(kind, kind.cancel_index(), pending),
                    KeyCode::Enter => self.confirm(kind, selected, pending),
                    _ if hotkey.is_some() => self.confirm(kind, hotkey.unwrap_or(0), pending),
                    code => {
                        match code {
                            KeyCode::Left | KeyCode::Up | KeyCode::BackTab => {
                                selected = (selected + options.len() - 1) % options.len();
                            }
                            KeyCode::Right | KeyCode::Down | KeyCode::Tab => {
                                selected = (selected + 1) % options.len()
                            }
                            _ => {}
                        }
                        self.prompt = Some(Prompt::Confirm {
                            kind,
                            selected,
                            message,
                            pending,
                        });
                    }
                }
            }
        }
    }

    fn confirm(
        &mut self,
        kind: ConfirmKind,
        choice: usize,
        pending: Option<(SaveTicket, SavePurpose)>,
    ) {
        match (kind, kind.options()[choice]) {
            (ConfirmKind::Quit, "Save") => self.save(SavePurpose::Quit),
            (ConfirmKind::Quit, "Discard") => {
                self.editor = build_editor(self.document.saved_source(), self.wrap);
                self.edit_groups.clear();
                self.edit_redos.clear();
                self.begin_quit();
            }
            (ConfirmKind::Overwrite, "Overwrite") => {
                if let Some((ticket, purpose)) = pending {
                    self.commit(ticket, purpose);
                }
            }
            (ConfirmKind::Reload, "Reload") => self.reload_from_disk("Reloaded from disk"),
            (ConfirmKind::Overwrite, _) => {
                self.set_status("Save cancelled — file not overwritten", false)
            }
            (ConfirmKind::Recover, choice) => {
                if let Some((file, source)) = self.pending_recovery.take() {
                    if choice == "Restore" {
                        self.editor = build_editor(&source, self.wrap);
                        self.edit_groups.clear();
                        self.edit_redos.clear();
                        self.set_status("Restored unsaved edits — save to keep them", false);
                    }
                    let _ = std::fs::remove_file(file);
                }
            }
            _ => {}
        }
    }

    fn set_highlight(&mut self, query: &str, case_sensitive: bool) {
        if query.is_empty() {
            let _ = self.editor.set_search_pattern("");
            return;
        }
        let prefix = if case_sensitive { "" } else { "(?i)" };
        let _ = self
            .editor
            .set_search_pattern(format!("{prefix}{}", regex::escape(query)));
    }

    fn find_with(&mut self, query: &str, case_sensitive: bool, back: bool) {
        self.last_query = query.to_owned();
        self.set_highlight(query, case_sensitive);
        if query.is_empty() {
            return;
        }
        let found = if back {
            self.editor.search_back(false)
        } else {
            self.editor.search_forward(false)
        };
        if found {
            self.status = None;
        } else {
            self.set_status("No match", true);
        }
    }

    /// Apply one pure edit as a single, grouped undo step.
    fn apply_edit(&mut self, edit: editing::Edit) {
        let before = self.source();
        let deleted = edit.start != edit.end;
        self.editor.cancel_selection();
        self.editor
            .move_cursor(CursorMove::Jump(to_u16(edit.start.row), to_u16(edit.start.col)));
        if deleted {
            self.editor.start_selection();
            self.editor
                .move_cursor(CursorMove::Jump(to_u16(edit.end.row), to_u16(edit.end.col)));
            self.editor.insert_str(""); // one history push: remove the range
        }
        if !edit.text.is_empty() {
            self.editor.insert_str(&edit.text); // one history push: insert
        }
        if let Some(sel) = edit.selection {
            self.editor
                .move_cursor(CursorMove::Jump(to_u16(sel.start.row), to_u16(sel.start.col)));
            self.editor.start_selection();
            self.editor
                .move_cursor(CursorMove::Jump(to_u16(sel.end.row), to_u16(sel.end.col)));
        } else {
            self.editor.cancel_selection();
            self.editor
                .move_cursor(CursorMove::Jump(to_u16(edit.cursor.row), to_u16(edit.cursor.col)));
        }
        self.record_group(before);
    }

    /// Record one user-visible edit as a single undo step. The widget may have
    /// pushed several history entries (delete + insert); undo/redo therefore walk
    /// them until the source matches the snapshot, with a safe iteration cap.
    fn record_group(&mut self, before: String) {
        let after = self.source();
        if after != before {
            self.edit_groups.push(EditGroup { before, after });
            self.edit_redos.clear();
        }
    }

    fn undo_edit(&mut self) {
        let g = self.edit_groups.pop();
        match g {
            Some(g) if g.after == self.source() => {
                for _ in 0..16 {
                    if self.source() == g.before || !self.editor.undo() {
                        break;
                    }
                }
                self.edit_redos.push(g);
            }
            Some(g) => {
                self.edit_groups.push(g);
                self.editor.undo();
            }
            None => {
                self.editor.undo();
            }
        }
    }

    fn redo_edit(&mut self) {
        let g = self.edit_redos.pop();
        match g {
            Some(g) if g.before == self.source() => {
                for _ in 0..16 {
                    if self.source() == g.after || !self.editor.redo() {
                        break;
                    }
                }
                self.edit_groups.push(g);
            }
            Some(g) => {
                self.edit_redos.push(g);
                self.editor.redo();
            }
            None => {
                self.editor.redo();
            }
        }
    }

    fn open_find(&mut self) {
        let query = self.last_query.clone();
        self.set_highlight(&query, false);
        self.prompt = Some(Prompt::Find {
            query: LineField::new(query),
            replacement: LineField::default(),
            focus: FindField::Query,
            case_sensitive: false,
        });
    }

    fn replace_current(&mut self, query: &str, replacement: &str, case_sensitive: bool) {
        let source = self.source();
        let matches = editing::find_matches(&source, query, case_sensitive);
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        let cur = editing::Position::new(row, col);
        let Some(m) = matches
            .iter()
            .copied()
            .find(|m| editing::at_or_before(cur, m.start))
            .or_else(|| matches.first().copied())
        else {
            self.set_status("No match", true);
            return;
        };
        let lines: Vec<String> = self.editor.lines().to_vec();
        let a = editing::to_offset(&lines, m.start);
        let b = editing::to_offset(&lines, m.end);
        let new_source = format!("{}{}{}", &source[..a], replacement, &source[b..]);
        self.apply_edit(editing::Edit {
            start: m.start,
            end: m.end,
            text: replacement.to_owned(),
            cursor: editing::from_offset(&new_source, a + replacement.len()),
            selection: None,
        });
        self.find_with(query, case_sensitive, false);
        self.set_status("Replaced 1 match", false);
    }

    fn replace_all(&mut self, query: &str, replacement: &str, case_sensitive: bool) {
        let source = self.source();
        let n = editing::find_matches(&source, query, case_sensitive).len();
        let lines: Vec<String> = self.editor.lines().to_vec();
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        let off = editing::to_offset(&lines, editing::Position::new(row, col));
        let Some(edit) = editing::replace_all_edit(&source, query, replacement, case_sensitive)
        else {
            self.set_status("No match", true);
            return;
        };
        self.apply_edit(edit);
        let new_source = self.source();
        // `off` was measured in the old source; clamp it to a UTF-8 char boundary in
        // the new one before converting back to a char position. Without this, a
        // shrinking replacement on multibyte text can slice mid-character and panic.
        let mut cursor_off = off.min(new_source.len());
        while cursor_off > 0 && !new_source.is_char_boundary(cursor_off) {
            cursor_off -= 1;
        }
        let p = editing::from_offset(&new_source, cursor_off);
        self.editor
            .move_cursor(CursorMove::Jump(to_u16(p.row), to_u16(p.col)));
        self.set_highlight(query, case_sensitive);
        self.set_status(format!("Replaced {n} match{}", if n == 1 { "" } else { "es" }), false);
    }

    // ----- saving -----

    fn open_save_as(&mut self, purpose: SavePurpose) {
        self.prompt = Some(Prompt::Path {
            purpose,
            base: self.document.save_base(),
            field: LineField::new(self.document.suggested_name()),
        });
    }

    fn save(&mut self, purpose: SavePurpose) {
        match self.document.path().map(Path::to_path_buf) {
            None => self.open_save_as(purpose),
            Some(path) => self.prepare_and_commit(&path, purpose),
        }
    }

    fn submit_path(&mut self, purpose: SavePurpose, base: &Path, input: &str, home: Option<&Path>) {
        match document::resolve_prompt_path(base, input, home) {
            Ok(target) => self.prepare_and_commit(&target, purpose),
            Err(e) => self.set_status(format!("Not saved: {e}"), true),
        }
    }

    fn prepare_and_commit(&mut self, target: &Path, purpose: SavePurpose) {
        match self.document.prepare_save(target) {
            Ok(SavePreparation::Ready(ticket)) => self.commit(ticket, purpose),
            Ok(SavePreparation::ConfirmOverwrite(ticket)) => {
                let message = format!(
                    "{} already exists. Overwrite it?",
                    ticket.target().display()
                );
                self.prompt = Some(Prompt::Confirm {
                    kind: ConfirmKind::Overwrite,
                    selected: ConfirmKind::Overwrite.cancel_index(),
                    message,
                    pending: Some((ticket, purpose)),
                });
            }
            Err(e) => self.set_status(format!("Not saved: {e}"), true),
        }
    }

    fn commit(&mut self, ticket: SaveTicket, purpose: SavePurpose) {
        let source = self.source();
        let old_file = self.recovery_file(self.document.path());
        match self.document.commit_save(ticket, &source) {
            Ok(()) => {
                if let Some(file) = old_file {
                    let _ = std::fs::remove_file(file);
                }
                self.recovery_written = None;
                self.disk_badge = None;
                self.set_status(format!("Saved {}", self.doc_label()), false);
                if purpose == SavePurpose::Quit {
                    self.begin_quit();
                }
            }
            Err(e) => self.set_status(format!("Not saved: {e}"), true),
        }
    }

    // ----- reloading (VX-01) -----

    fn request_reload(&mut self) {
        if self.document.path().is_none() {
            self.set_status("Nothing to reload — the draft has no file yet", false);
        } else if self.is_dirty() {
            self.prompt = Some(Prompt::Confirm {
                kind: ConfirmKind::Reload,
                selected: ConfirmKind::Reload.cancel_index(),
                message: "Discard unsaved edits and reload from disk?".into(),
                pending: None,
            });
        } else {
            self.reload_from_disk("Reloaded from disk");
        }
    }

    fn reload_from_disk(&mut self, message: &str) {
        let before = self.document.saved_source().to_owned();
        if let Err(e) = self.document.reload() {
            self.set_status(format!("Reload failed: {e}"), true);
            return;
        }
        let (row, col) = (self.editor.cursor().0, self.editor.cursor().1);
        // A fresh widget has no undo history, so stale content can't be restored by Ctrl+Z.
        self.editor = build_editor(self.document.saved_source(), self.wrap);
        self.edit_groups.clear();
        self.edit_redos.clear();
        let row = row.min(self.editor.lines().len().saturating_sub(1));
        self.editor
            .move_cursor(CursorMove::Jump(to_u16(row), to_u16(col)));
        if self.baseline.is_none() && before != self.document.saved_source() {
            self.baseline = Some(before);
            self.change_cache.replace(None);
        }
        self.disk_badge = None;
        self.set_status(message, false);
    }

    /// Hunks between the baseline and the current buffer; empty when nothing is unseen.
    pub(crate) fn changes(&self) -> Vec<Hunk> {
        let Some(baseline) = &self.baseline else {
            return Vec::new();
        };
        let source = self.source();
        let mut cache = self.change_cache.borrow_mut();
        if let Some((cached, hunks)) = cache.as_ref()
            && *cached == source
        {
            return hunks.clone();
        }
        let hunks = diff::hunks(baseline, &source);
        *cache = Some((source, hunks.clone()));
        hunks
    }

    pub(crate) fn dismiss_changes(&mut self) {
        self.baseline = None;
        self.change_cache.replace(None);
        self.change_index = None;
        self.set_status("Changes marked as seen", false);
    }

    fn step_change(&mut self, forward: bool) {
        let hunks = self.changes();
        if hunks.is_empty() {
            self.set_status("No changes since last seen", false);
            return;
        }
        let n = hunks.len();
        let i = match (self.change_index.map(|i| i.min(n - 1)), forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.change_index = Some(i);
        self.jump_to_row(hunks[i].row);
        self.set_status(format!("Change {} of {n}", i + 1), false);
    }

    /// Poll the file on disk and expire status messages.
    pub(crate) fn tick(&mut self, now: Instant) {
        self.pump_stdin();
        self.write_recovery(now, false);
        self.autosave_tick(now);
        if let Some(status) = &mut self.status {
            match status.shown_at {
                None => status.shown_at = Some(now),
                Some(at) if now.duration_since(at) >= STATUS_TTL => self.status = None,
                Some(_) => {}
            }
        }
        if self
            .last_poll
            .is_some_and(|at| now.duration_since(at) < POLL_INTERVAL)
        {
            return;
        }
        self.last_poll = Some(now);
        match self.document.disk_state() {
            DiskState::Unchanged => self.disk_badge = None,
            DiskState::Changed if !self.is_dirty() => {
                self.reload_from_disk("Reloaded — changed on disk");
                if let Some(status) = &mut self.status {
                    status.shown_at = Some(now);
                }
            }
            state => self.disk_badge = Some(state),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, StartLayout};
    use crate::stdin::StdinStream;
    use crate::{clipboard::testing::Recorder, document::tests::fixture};
    use ratatui_textarea::CursorMove;
    use std::fs;

    type R = Result<(), Box<dyn std::error::Error>>;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }
    fn k(code: KeyCode) -> Event {
        key(code, KeyModifiers::NONE)
    }
    fn ctrl(c: char) -> Event {
        key(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    struct T {
        app: App,
        clip: Recorder,
        columns: u16,
    }

    impl T {
        fn new(root: &Path, path: Option<&str>, read_only: bool) -> Self {
            let doc =
                Document::open(root.to_path_buf(), path.map(PathBuf::from), !read_only).unwrap();
            let clip = Recorder::default();
            Self {
                app: App::new(doc, read_only, Box::new(clip.clone())),
                clip,
                columns: 120,
            }
        }
        fn send(&mut self, event: Event) -> &mut Self {
            self.app.handle_event(event, self.columns, None);
            self
        }
        fn typed(&mut self, text: &str) -> &mut Self {
            for c in text.chars() {
                let mods = if c.is_uppercase() {
                    KeyModifiers::SHIFT
                } else {
                    KeyModifiers::NONE
                };
                self.send(key(KeyCode::Char(c), mods));
            }
            self
        }
        fn paste(&mut self, text: &str) -> &mut Self {
            self.send(Event::Paste(text.into()))
        }
        /// Replace a path prompt's prefilled text and submit it.
        fn answer(&mut self, text: &str) -> &mut Self {
            self.send(ctrl('u')).typed(text).send(k(KeyCode::Enter))
        }
        fn status(&self) -> String {
            self.app
                .status()
                .map(|s| s.text.clone())
                .unwrap_or_default()
        }
    }

    #[test]
    fn ctrl_d_x_ticks_the_task_on_the_cursor_line() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("t.md"), "- [ ] one\ntext\n")?;
        let mut t = T::new(&root, Some("t.md"), false);
        t.send(ctrl('d')).send(k(KeyCode::Char('x')));
        assert_eq!(t.app.source(), "- [x] one\ntext\n");
        assert_eq!(
            fs::read_to_string(root.join("t.md"))?,
            "- [x] one\ntext\n",
            "a clean buffer saves at once"
        );
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "- [ ] one\ntext\n", "one undo step");

        t.send(k(KeyCode::Down)).send(ctrl('d')).send(k(KeyCode::Char('x')));
        assert_eq!(t.status(), "No task on this line");

        t.send(k(KeyCode::Home)).typed("!");
        t.send(k(KeyCode::Up)).send(ctrl('d')).send(k(KeyCode::Char('x')));
        assert_eq!(t.app.source(), "- [x] one\n!text\n");
        assert_eq!(
            fs::read_to_string(root.join("t.md"))?,
            "- [x] one\ntext\n",
            "a dirty buffer is only marked, not saved"
        );
        Ok(())
    }

    #[test]
    fn tab_indents_and_shift_tab_outdents() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("- a\n- b");
        t.send(k(KeyCode::Tab));
        assert_eq!(t.app.source(), "- a\n  - b");
        assert_eq!(t.app.editor.cursor(), (1, 5));
        t.send(key(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(t.app.source(), "- a\n- b");
        t.send(key(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(t.status(), "Nothing to outdent");
        assert_eq!(t.app.source(), "- a\n- b");

        t.send(k(KeyCode::Tab)).send(ctrl('z'));
        assert_eq!(t.app.source(), "- a\n- b", "one undo step");

        t.send(ctrl('f')).send(k(KeyCode::Tab)).send(k(KeyCode::Esc));
        assert_eq!(t.app.source(), "- a\n- b", "Tab in the find prompt switches fields");

        let mut v = T::new(&root, None, true);
        v.send(k(KeyCode::Tab));
        assert!(v.status().starts_with("Read-only"), "{}", v.status());
        Ok(())
    }

    #[test]
    fn fast_edit_keys() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("one two three\nsecond\nthird");
        t.send(ctrl('w'));
        assert_eq!(t.app.source(), "one two three\nsecond\n");
        t.send(k(KeyCode::Up))
            .send(key(KeyCode::Up, KeyModifiers::CONTROL));
        assert_eq!(t.app.source(), "second\none two three\n");
        t.send(key(KeyCode::Down, KeyModifiers::CONTROL));
        assert_eq!(t.app.source(), "one two three\nsecond\n");
        t.send(k(KeyCode::Up))
            .send(k(KeyCode::End))
            .send(ctrl('u'));
        assert_eq!(t.app.source(), "\nsecond\n");

        let mut kill = T::new(&root, None, false);
        kill.paste("abcdef").send(k(KeyCode::Home)).send(ctrl('k'));
        assert_eq!(kill.app.source(), "");

        let mut d = T::new(&root, None, false);
        d.paste("one two")
            .send(k(KeyCode::Home))
            .send(key(KeyCode::Delete, KeyModifiers::CONTROL));
        assert_eq!(d.app.source(), " two");
        Ok(())
    }

    #[test]
    fn fast_edit_keys_preserve_blank_lines_and_selections() -> R {
        let (_g, root) = fixture()?;
        // A blank neighbour must survive a line move (no joined or dropped lines).
        let mut blank = T::new(&root, None, false);
        blank.paste("A\n\nC")
            .send(k(KeyCode::Home))
            .send(k(KeyCode::Up))
            .send(k(KeyCode::Up))
            .send(key(KeyCode::Down, KeyModifiers::CONTROL));
        assert_eq!(blank.app.source(), "\nA\nC");

        // The trailing empty line is not a swap target.
        let mut tail = T::new(&root, None, false);
        tail.paste("A\nB\n")
            .send(k(KeyCode::Up))
            .send(key(KeyCode::Down, KeyModifiers::CONTROL));
        assert_eq!(tail.app.source(), "A\nB\n");

        // Ctrl+K consumes a selection instead of discarding it.
        let mut sel = T::new(&root, None, false);
        sel.paste("one two").send(k(KeyCode::Home));
        for _ in 0..3 {
            sel.send(key(KeyCode::Right, KeyModifiers::SHIFT));
        }
        sel.send(ctrl('k'));
        assert_eq!(sel.app.source(), " two");

        // Ctrl+W consumes a selection too.
        let mut sel2 = T::new(&root, None, false);
        sel2.paste("one two").send(k(KeyCode::Home));
        for _ in 0..7 {
            sel2.send(key(KeyCode::Right, KeyModifiers::SHIFT));
        }
        sel2.send(ctrl('w'));
        assert_eq!(sel2.app.source(), "");
        Ok(())
    }

    #[test]
    fn first_save_uses_project_folder() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("# Draft\n").send(ctrl('s'));
        match t.app.prompt() {
            Some(Prompt::Path { base, field, .. }) => {
                assert_eq!(base, &root);
                assert_eq!(field.text, "untitled.md");
            }
            other => panic!("{other:?}"),
        }
        t.send(k(KeyCode::Enter));
        assert_eq!(fs::read(root.join("untitled.md"))?, b"# Draft\n");
        assert!(!t.app.is_dirty());
        assert_eq!(
            t.app.document.path(),
            Some(root.join("untitled.md").as_path())
        );
        Ok(())
    }

    #[test]
    fn save_as_cancel_retry_and_overwrite() -> R {
        for save_as in [k(KeyCode::F(2)), ctrl('o')] {
            let (_g, root) = fixture()?;
            fs::write(root.join("exists.md"), "theirs\n")?;
            let mut t = T::new(&root, None, false);
            t.paste("mine\n");
            t.send(save_as.clone()).answer("missing/a.md");
            assert!(t.app.prompt().is_none());
            assert!(t.status().contains("Not saved"), "{}", t.status());
            assert_eq!(t.app.source(), "mine\n");
            assert_eq!(t.app.document.path(), None);

            t.send(save_as.clone()).send(k(KeyCode::Esc));
            assert!(t.app.prompt().is_none());
            assert_eq!(t.app.source(), "mine\n");

            t.send(save_as.clone()).answer("exists.md");
            assert!(matches!(
                t.app.prompt(),
                Some(Prompt::Confirm {
                    kind: ConfirmKind::Overwrite,
                    ..
                })
            ));
            t.send(k(KeyCode::Enter));
            assert_eq!(fs::read(root.join("exists.md"))?, b"theirs\n");
            assert_eq!(t.app.document.path(), None);

            t.send(save_as.clone())
                .answer("exists.md")
                .send(k(KeyCode::Right))
                .send(k(KeyCode::Enter));
            assert_eq!(fs::read(root.join("exists.md"))?, b"mine\n");
            assert_eq!(
                t.app.document.path(),
                Some(root.join("exists.md").as_path())
            );
            t.typed("x").send(ctrl('s'));
            assert_eq!(fs::read(root.join("exists.md"))?, b"mine\nx");
        }
        Ok(())
    }

    #[test]
    fn dirty_quit_choices() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "a\n")?;

        // Cancel (default selection).
        let mut t = T::new(&root, Some("a.md"), false);
        t.typed("x").send(ctrl('q'));
        assert!(matches!(
            t.app.prompt(),
            Some(Prompt::Confirm {
                kind: ConfirmKind::Quit,
                ..
            })
        ));
        t.send(k(KeyCode::Enter));
        assert!(!t.app.should_exit());
        assert_eq!(t.app.source(), "xa\n");

        // Discard.
        t.send(ctrl('q'))
            .send(k(KeyCode::Left))
            .send(k(KeyCode::Enter));
        assert!(t.app.should_exit());
        assert_eq!(fs::read(root.join("a.md"))?, b"a\n");

        // Save.
        let mut t = T::new(&root, Some("a.md"), false);
        t.typed("y")
            .send(ctrl('q'))
            .send(k(KeyCode::Left))
            .send(k(KeyCode::Left))
            .send(k(KeyCode::Enter));
        assert!(t.app.should_exit());
        assert_eq!(fs::read(root.join("a.md"))?, b"ya\n");

        // Save on an untitled draft, then Esc on the path prompt.
        let mut t = T::new(&root, None, false);
        t.typed("z").send(ctrl('q')).typed("s");
        assert!(matches!(
            t.app.prompt(),
            Some(Prompt::Path {
                purpose: SavePurpose::Quit,
                ..
            })
        ));
        t.send(k(KeyCode::Esc));
        assert!(!t.app.should_exit());
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.source(), "z");

        // In-place conflict during quit-save.
        let mut t = T::new(&root, Some("a.md"), false);
        t.typed("w");
        fs::write(root.join("a.md"), "external\n")?;
        t.send(ctrl('q')).typed("s");
        assert!(!t.app.should_exit());
        assert!(t.status().contains("changed on disk"), "{}", t.status());
        assert_eq!(fs::read(root.join("a.md"))?, b"external\n");
        Ok(())
    }

    #[test]
    fn layouts_focus_and_read_only() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "a\n")?;
        for (cycle, focus) in [(k(KeyCode::F(3)), k(KeyCode::F(6))), (ctrl('p'), ctrl('t'))] {
            let mut t = T::new(&root, Some("a.md"), false);
            t.send(cycle.clone());
            assert_eq!(t.app.layout(), Layout::Split);
            assert_eq!(t.app.focus(), Focus::Source);
            t.send(focus.clone());
            assert_eq!(t.app.focus(), Focus::Preview);
            t.typed("x");
            assert_eq!(t.app.source(), "a\n");
            t.send(Event::Resize(99, 40));
            t.columns = 99;
            assert_eq!(t.app.layout(), Layout::Edit);
            assert_eq!(t.app.focus(), Focus::Source);
            t.send(cycle.clone());
            assert_eq!(t.app.layout(), Layout::Preview);
            t.typed("x").paste("y");
            assert_eq!(t.app.source(), "a\n");
            t.send(cycle.clone());
            assert_eq!(t.app.layout(), Layout::Edit);
        }

        let mut t = T::new(&root, Some("a.md"), true);
        assert_eq!(t.app.layout(), Layout::Preview);
        t.paste("p");
        for event in [
            k(KeyCode::F(2)),
            k(KeyCode::F(3)),
            ctrl('s'),
            ctrl('o'),
            ctrl('l'),
            k(KeyCode::Char('x')),
        ] {
            t.send(event);
        }
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.source(), "a\n");
        assert_eq!(t.app.layout(), Layout::Preview);
        assert_eq!(fs::read(root.join("a.md"))?, b"a\n");
        t.send(k(KeyCode::Char('G')));
        assert!(t.app.follow());
        assert_eq!(t.app.take_preview_scroll(), Some(PreviewScroll::Bottom));
        t.send(k(KeyCode::Char('q')));
        assert!(t.app.should_exit());
        Ok(())
    }

    #[test]
    fn normalizes_terminal_paste() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("a\rb\r\nc\n");
        assert_eq!(t.app.source(), "a\nb\nc\n");
        Ok(())
    }

    #[test]
    fn mac_key_overrides() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.typed("hello world");
        for _ in 0..5 {
            t.send(key(KeyCode::Left, KeyModifiers::SHIFT));
        }
        t.send(ctrl('c'));
        assert_eq!(t.clip.0.borrow().as_slice(), ["world"]);
        assert_eq!(t.app.source(), "hello world");

        // Reselect the word from the end of the line and cut it.
        t.send(k(KeyCode::End));
        for _ in 0..5 {
            t.send(key(KeyCode::Left, KeyModifiers::SHIFT));
        }
        t.send(ctrl('x'));
        assert_eq!(t.app.source(), "hello ");
        assert_eq!(t.clip.0.borrow().last().map(String::as_str), Some("world"));
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "hello world");
        t.send(ctrl('y'));
        assert_eq!(t.app.source(), "hello ");

        let cursor = t.app.editor.cursor();
        t.send(ctrl('v'));
        assert_eq!(t.app.source(), "hello ");
        assert_eq!(t.app.editor.cursor(), cursor);

        t.send(ctrl('c'));
        assert!(t.status().contains("Nothing selected"));
        assert!(!t.app.should_exit());
        Ok(())
    }

    #[test]
    fn markdown_enter_continues_lists() -> R {
        let (_g, root) = fixture()?;
        for (line, next) in [
            ("- a", "- "),
            ("  * a", "  * "),
            ("3. a", "4. "),
            ("- [x] a", "- [ ] "),
            ("> a", "> "),
        ] {
            let mut t = T::new(&root, None, false);
            t.paste(line).send(k(KeyCode::Enter));
            assert_eq!(t.app.source(), format!("{line}\n{next}"), "{line}");
            t.send(ctrl('z'));
            assert_eq!(t.app.source(), line, "undo {line}");
        }
        let mut t = T::new(&root, None, false);
        t.paste("x\n- ").send(k(KeyCode::Enter));
        assert_eq!(t.app.source(), "x\n");
        let mut t = T::new(&root, None, false);
        t.paste("plain").send(k(KeyCode::Enter));
        assert_eq!(t.app.source(), "plain\n");
        Ok(())
    }

    #[test]
    fn find_moves_cursor() -> R {
        let (_g, root) = fixture()?;
        // The plan's fixture used a final `bar`, which can't match `BAR (`; give it a parenthesis.
        fs::write(root.join("f.md"), "foo\nbar (x)\nbar (y)")?;
        let mut t = T::new(&root, Some("f.md"), false);
        t.send(ctrl('f')).typed("BAR (").send(k(KeyCode::Enter));
        assert_eq!(t.app.editor.cursor(), (1, 0));
        assert!(!t.app.status().is_some_and(|s| s.error));
        t.send(k(KeyCode::Enter));
        assert_eq!(t.app.editor.cursor(), (2, 0));
        t.send(key(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(t.app.editor.cursor(), (1, 0));
        t.send(ctrl('u')).typed("zzz").send(k(KeyCode::Enter));
        assert_eq!(t.status(), "No match");
        t.send(k(KeyCode::Esc));
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.source(), "foo\nbar (x)\nbar (y)");
        Ok(())
    }

    #[test]
    fn reloads_or_flags_disk_changes() -> R {
        let (_g, root) = fixture()?;
        let path = root.join("plan.md");
        fs::write(&path, "one\n")?;
        let mut t = T::new(&root, Some("plan.md"), false);
        let start = Instant::now();
        t.app.tick(start);
        fs::write(&path, "two\n")?;
        t.app.tick(start + Duration::from_secs(1));
        assert_eq!(t.app.source(), "two\n");
        assert!(t.status().contains("Reloaded"), "{}", t.status());

        t.typed("x");
        fs::write(&path, "three three\n")?;
        t.app.tick(start + Duration::from_secs(2));
        assert_eq!(t.app.source(), "xtwo\n");
        assert_eq!(t.app.disk_badge(), Some(DiskState::Changed));

        t.send(ctrl('s'));
        assert!(t.status().contains("changed on disk"), "{}", t.status());
        assert_eq!(fs::read(&path)?, b"three three\n");

        t.send(ctrl('l')).send(k(KeyCode::Enter));
        assert_eq!(t.app.source(), "xtwo\n");
        t.send(ctrl('l'))
            .send(k(KeyCode::Right))
            .send(k(KeyCode::Enter));
        assert_eq!(t.app.source(), "three three\n");
        assert!(!t.app.is_dirty());
        assert_eq!(t.app.disk_badge(), None);
        // Undo can't bring back the stale buffer.
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "three three\n");

        fs::remove_file(&path)?;
        t.app.tick(start + Duration::from_secs(3));
        assert_eq!(t.app.disk_badge(), Some(DiskState::Missing));
        assert_eq!(t.app.source(), "three three\n");
        Ok(())
    }

    #[test]
    fn status_expires() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.send(ctrl('c'));
        let start = Instant::now();
        t.app.tick(start);
        assert!(t.app.status().is_some());
        t.app.tick(start + Duration::from_secs(5));
        assert!(t.app.status().is_none());
        Ok(())
    }

    #[test]
    fn applies_config() -> R {
        let (_g, root) = fixture()?;
        let config = Config {
            layout: StartLayout::Split,
            follow: true,
            wrap: false,
            ..Config::default()
        };
        let mut t = T::new(&root, None, false);
        t.app.apply_config(config.clone(), None);
        assert_eq!(t.app.layout(), Layout::Split);
        assert!(!t.app.follow(), "follow applies to --view only");
        t.columns = 80;
        t.send(Event::Resize(80, 24));
        assert_eq!(t.app.layout(), Layout::Edit);

        let mut v = T::new(&root, None, true);
        v.app.apply_config(config, Some("Config ignored: x".into()));
        assert_eq!(v.app.layout(), Layout::Preview);
        assert!(v.app.follow());
        assert!(
            v.app
                .status()
                .is_some_and(|s| s.error && s.text.starts_with("Config ignored"))
        );
        Ok(())
    }

    #[test]
    fn streams_stdin_into_viewer() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, true);
        let (tx, rx) = std::sync::mpsc::channel();
        t.app.attach_stdin(StdinStream::from_receiver(rx));
        assert!(t.app.follow());
        tx.send(b"\xEF\xBB\xBF# Live\n- one\n".to_vec())?;
        t.app.tick(Instant::now());
        assert_eq!(t.app.source(), "# Live\n- one\n");
        assert_eq!(t.app.title(), "stdin · reading…");
        tx.send(b"- two\r\n".to_vec())?;
        drop(tx);
        t.app.tick(Instant::now());
        assert_eq!(t.app.source(), "# Live\n- one\n- two\n");
        assert_eq!(t.app.title(), "stdin");
        assert!(!t.app.is_dirty());
        Ok(())
    }

    #[test]
    fn navigator_jumps_and_links_follow() -> R {
        let (_g, root) = fixture()?;
        let src =
            "See [b](#beta-part) or [site](https://x.dev).\n\n# Alpha\n\n## Beta part\ntext\n";
        fs::write(root.join("o.md"), src)?;
        let mut t = T::new(&root, Some("o.md"), false);
        t.send(ctrl('n'));
        assert!(matches!(t.app.prompt(), Some(Prompt::Navigator(_))));
        t.typed("bet").send(k(KeyCode::Enter));
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.editor.cursor(), (4, 0));

        // Cursor inside an anchor link: Ctrl+N follows it instead of opening the Navigator.
        t.app.editor.move_cursor(CursorMove::Jump(0, 6));
        t.send(ctrl('n'));
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.editor.cursor(), (4, 0));

        // External link: copied to the clipboard.
        t.app.editor.move_cursor(CursorMove::Jump(0, 26));
        t.send(ctrl('n'));
        assert_eq!(
            t.clip.0.borrow().last().map(String::as_str),
            Some("https://x.dev")
        );
        assert!(t.status().contains("Link copied"), "{}", t.status());

        t.send(k(KeyCode::F(5))).send(k(KeyCode::Esc));
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.source(), src);

        let mut v = T::new(&root, Some("o.md"), true);
        v.send(k(KeyCode::Char('o')));
        assert!(matches!(v.app.prompt(), Some(Prompt::Navigator(_))));
        Ok(())
    }

    #[test]
    fn toggles_tasks() -> R {
        let (_g, root) = fixture()?;
        let path = root.join("t.md");
        fs::write(&path, "# Plan\n- [ ] one\n- [x] two\n")?;
        let mut t = T::new(&root, Some("t.md"), false);
        t.send(ctrl('n'))
            .send(k(KeyCode::Tab))
            .send(k(KeyCode::Char(' ')));
        assert_eq!(
            fs::read_to_string(&path)?,
            "# Plan\n- [x] one\n- [x] two\n",
            "a clean buffer saves at once"
        );
        assert!(
            matches!(t.app.prompt(), Some(Prompt::Navigator(_))),
            "stays open for more toggles"
        );
        t.send(k(KeyCode::Down)).send(k(KeyCode::Char('x')));
        assert_eq!(fs::read_to_string(&path)?, "# Plan\n- [x] one\n- [ ] two\n");
        t.send(k(KeyCode::Enter));
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.editor.cursor().0, 2);

        // With unsaved edits, a toggle only edits the buffer and keeps the cursor.
        t.send(k(KeyCode::End)).typed("!");
        t.send(ctrl('n'))
            .send(k(KeyCode::Tab))
            .send(k(KeyCode::Char(' ')));
        assert_eq!(fs::read_to_string(&path)?, "# Plan\n- [x] one\n- [ ] two\n");
        assert_eq!(t.app.source(), "# Plan\n- [ ] one\n- [ ] two!\n");
        assert_eq!(t.app.editor.cursor(), (2, 10));

        let mut v = T::new(&root, Some("t.md"), true);
        v.send(k(KeyCode::Char('t'))).send(k(KeyCode::Char(' ')));
        assert!(v.status().contains("Read-only"), "{}", v.status());
        assert_eq!(fs::read_to_string(&path)?, "# Plan\n- [x] one\n- [ ] two\n");
        Ok(())
    }

    #[test]
    fn tracks_changes_since_last_seen() -> R {
        let (_g, root) = fixture()?;
        let path = root.join("c.md");
        fs::write(&path, "a\nb\nc\n")?;
        let mut t = T::new(&root, Some("c.md"), true);
        let start = Instant::now();
        t.app.tick(start);
        assert!(t.app.changes().is_empty());
        fs::write(&path, "a\nB\nc\n")?;
        t.app.tick(start + Duration::from_secs(1));
        fs::write(&path, "a\nB\nc\nd\n")?;
        t.app.tick(start + Duration::from_secs(2));
        let rows: Vec<_> = t
            .app
            .changes()
            .iter()
            .map(|h| (h.row, h.added, h.removed))
            .collect();
        assert_eq!(
            rows,
            [(1, 1, 1), (3, 1, 0)],
            "both reloads count against the first baseline"
        );

        t.send(k(KeyCode::Char(']')));
        assert_eq!(t.app.editor.cursor().0, 1);
        assert_eq!(t.app.take_preview_scroll(), Some(PreviewScroll::ToRow(1)));
        t.send(k(KeyCode::Char(']')));
        assert_eq!(t.app.editor.cursor().0, 3);
        t.send(k(KeyCode::Char(']')));
        assert_eq!(t.app.editor.cursor().0, 1, "wraps around");
        t.send(k(KeyCode::Char('[')));
        assert_eq!(t.app.editor.cursor().0, 3);

        t.send(k(KeyCode::Char('c'))).send(k(KeyCode::Char('d')));
        assert!(t.app.prompt().is_none());
        assert!(t.app.changes().is_empty());
        assert!(t.status().contains("seen"), "{}", t.status());
        Ok(())
    }

    #[test]
    fn switches_buffers_and_walks_quit() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "a\n")?;
        fs::write(root.join("b.md"), "b\n")?;
        let mut t = T::new(&root, Some("a.md"), false);
        t.app
            .add_buffer(Document::open(root.clone(), Some("b.md".into()), true)?);
        assert_eq!(t.app.buffer_counts(), (2, 0));
        t.typed("1");
        t.app.open_path(&root.join("b.md"))?;
        assert_eq!(t.app.source(), "b\n");
        t.typed("2");
        t.app.open_path(&root.join("a.md"))?;
        assert_eq!(t.app.source(), "1a\n", "unsaved edits survive a switch");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "a\n", "so does undo history");
        t.send(ctrl('y'));
        assert_eq!(t.app.buffer_counts(), (2, 2));

        t.send(ctrl('q'));
        match t.app.prompt() {
            Some(Prompt::Confirm { message, .. }) => {
                assert!(message.contains("2 files unsaved"), "{message}")
            }
            other => panic!("{other:?}"),
        }
        t.typed("s");
        assert!(!t.app.should_exit());
        assert_eq!(fs::read_to_string(root.join("a.md"))?, "1a\n");
        assert_eq!(
            t.app.source(),
            "2b\n",
            "moves on to the next unsaved buffer"
        );
        t.typed("d");
        assert!(t.app.should_exit());
        assert_eq!(fs::read_to_string(root.join("b.md"))?, "b\n");
        Ok(())
    }

    #[test]
    fn inactive_buffer_reloads_when_shown() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "a\n")?;
        fs::write(root.join("b.md"), "b\n")?;
        let mut t = T::new(&root, Some("a.md"), true);
        t.app
            .add_buffer(Document::open(root.clone(), Some("b.md".into()), false)?);
        let now = Instant::now();
        t.app.open_path(&root.join("b.md"))?;
        t.app.tick(now);
        fs::write(root.join("a.md"), "A\n")?;
        t.app.open_path(&root.join("a.md"))?;
        t.app.tick(now);
        assert_eq!(t.app.source(), "A\n");
        assert_eq!(t.app.changes().len(), 1, "the agent's edit shows as unseen");
        Ok(())
    }

    #[test]
    fn file_picker_opens_and_flips_buffers() -> R {
        let (_g, root) = fixture()?;
        fs::create_dir(root.join("docs"))?;
        fs::write(root.join("a.md"), "# A\nsee [plan](docs/plan.md#steps)\n")?;
        fs::write(root.join("docs/plan.md"), "# Plan\n\n## Steps\n- [ ] go\n")?;
        let mut t = T::new(&root, Some("a.md"), false);
        t.send(ctrl('b'));
        assert!(matches!(t.app.prompt(), Some(Prompt::Files(_))));
        t.typed("plan").send(k(KeyCode::Enter));
        assert!(t.app.prompt().is_none());
        assert!(t.app.source().starts_with("# Plan"));
        t.send(ctrl('b')).send(k(KeyCode::Enter));
        assert!(
            t.app.source().starts_with("# A"),
            "Ctrl+B Enter flips to the previous buffer"
        );

        t.app.editor.move_cursor(CursorMove::Jump(1, 6));
        t.send(ctrl('n'));
        assert!(
            t.app.source().starts_with("# Plan"),
            "a relative link opens its file"
        );
        assert_eq!(t.app.editor.cursor(), (2, 0), "and jumps to its #anchor");
        assert_eq!(t.app.buffer_counts(), (2, 0));
        Ok(())
    }

    #[test]
    fn writes_and_offers_recovery() -> R {
        let (_g, root) = fixture()?;
        let dir = root.join("rec");
        fs::write(root.join("n.md"), "disk\n")?;
        let mut t = T::new(&root, Some("n.md"), false);
        t.app.set_recovery_dir(Some(dir.clone()));
        let file = recovery::file_for(&dir, t.app.document.path(), std::process::id());
        let saved = |f: &Path| recovery::read(f).map(|s| s.source);
        t.typed("x");
        let now = Instant::now();
        t.app.tick(now);
        assert_eq!(saved(&file), Some("xdisk\n".into()));
        t.typed("y");
        t.app.tick(now + Duration::from_millis(500));
        assert_eq!(
            saved(&file),
            Some("xdisk\n".into()),
            "throttled to every 2 s"
        );
        t.app.tick(now + Duration::from_secs(3));
        assert_eq!(saved(&file), Some("xydisk\n".into()));
        t.send(ctrl('s'));
        t.app.tick(now + Duration::from_secs(6));
        assert!(!file.exists(), "a clean buffer keeps no recovery file");

        let orphan = dir.join("orphan.md");
        recovery::write(
            &orphan,
            &recovery::Snapshot {
                path: t.app.document.path().map(Path::to_path_buf),
                pid: 999_999,
                saved_at: recovery::now_secs(),
                source: "lost work\n".into(),
            },
        )?;
        let mut t = T::new(&root, Some("n.md"), false);
        t.app.set_recovery_dir(Some(dir.clone()));
        t.app.offer_recovery();
        assert!(matches!(
            t.app.prompt(),
            Some(Prompt::Confirm {
                kind: ConfirmKind::Recover,
                ..
            })
        ));
        t.send(k(KeyCode::Esc));
        assert_eq!(t.app.source(), "lost work\n", "Esc restores");
        assert!(t.app.is_dirty());
        assert!(!orphan.exists());
        Ok(())
    }

    #[test]
    fn find_replace_prompt_edits_and_undos() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("cat dog cat");
        t.send(ctrl('f')).typed("cat");
        match t.app.prompt() {
            Some(Prompt::Find { query, focus, case_sensitive, .. }) => {
                assert_eq!(query.text, "cat");
                assert_eq!(*focus, FindField::Query);
                assert!(!*case_sensitive);
            }
            other => panic!("{other:?}"),
        }
        t.send(k(KeyCode::Tab)).typed("fox").send(ctrl('r'));
        assert_eq!(t.app.source(), "fox dog cat");
        assert_eq!(t.status(), "Replaced 1 match");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "cat dog cat", "one undo step");
        t.send(ctrl('y'));
        assert_eq!(t.app.source(), "fox dog cat");
        t.send(key(
            KeyCode::Char('R'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert_eq!(t.app.source(), "fox dog fox");
        assert_eq!(t.status(), "Replaced 1 match");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "fox dog cat");
        t.send(k(KeyCode::Esc));
        assert!(t.app.prompt().is_none());
        Ok(())
    }

    #[test]
    fn case_toggle_and_read_only_replace() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("c.md"), "Cat cat")?;
        let mut t = T::new(&root, Some("c.md"), false);
        t.send(ctrl('f'))
            .typed("cat")
            .send(k(KeyCode::Tab))
            .send(k(KeyCode::Tab))
            .send(k(KeyCode::Char(' ')));
        match t.app.prompt() {
            Some(Prompt::Find { focus, case_sensitive, .. }) => {
                assert_eq!(*focus, FindField::Case);
                assert!(*case_sensitive);
            }
            other => panic!("{other:?}"),
        }
        t.send(k(KeyCode::Esc));

        let mut v = T::new(&root, Some("c.md"), true);
        v.send(ctrl('f')).typed("Cat").send(ctrl('r'));
        assert_eq!(v.status(), "Read-only — open without --view to edit");
        assert_eq!(v.app.source(), "Cat cat");

        let mut d = T::new(&root, None, false);
        d.paste("nothing here")
            .send(ctrl('f'))
            .typed("zzz")
            .send(ctrl('r'));
        assert_eq!(d.status(), "No match");
        Ok(())
    }

    #[test]
    fn fast_edit_move_line_is_one_undo_step() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("alpha\nbeta")
            .send(k(KeyCode::Home))
            .send(k(KeyCode::Up))
            .send(key(KeyCode::Down, KeyModifiers::CONTROL));
        assert_eq!(t.app.source(), "beta\nalpha");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "alpha\nbeta", "one undo step");
        t.send(ctrl('y'));
        assert_eq!(t.app.source(), "beta\nalpha");
        Ok(())
    }

    #[test]
    fn replace_all_handles_multibyte_text() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        // Cursor at char col 1 of "Xé" is byte offset 1. After replacing `X`
        // with an empty replacement the new source is "é" (2 bytes), so
        // restoring the cursor must clamp to a UTF-8 char boundary, not slice
        // mid-character.
        t.paste("Xé")
            .send(k(KeyCode::Left))
            .send(ctrl('f'))
            .typed("X")
            .send(k(KeyCode::Tab))
            .send(key(
                KeyCode::Char('R'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ));
        assert_eq!(t.app.source(), "é");
        Ok(())
    }

    #[test]
    fn consecutive_replacements_undo_one_at_a_time() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("cat dog cat");
        t.send(ctrl('f')).typed("cat");
        t.send(k(KeyCode::Tab)).typed("fox").send(ctrl('r'));
        assert_eq!(t.app.source(), "fox dog cat");
        t.send(ctrl('r'));
        assert_eq!(t.app.source(), "fox dog fox");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "fox dog cat", "first Ctrl+Z undoes the second replace");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "cat dog cat", "second Ctrl+Z undoes the first replace");
        t.send(ctrl('y'));
        assert_eq!(t.app.source(), "fox dog cat");
        t.send(ctrl('y'));
        assert_eq!(t.app.source(), "fox dog fox");
        t.send(k(KeyCode::Esc));
        Ok(())
    }

    #[test]
    fn typing_between_replacement_and_undo_is_one_step() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("cat dog cat");
        t.send(ctrl('f')).typed("cat");
        t.send(k(KeyCode::Tab)).typed("fox").send(ctrl('r'));
        assert_eq!(t.app.source(), "fox dog cat");
        t.send(k(KeyCode::Esc)).send(k(KeyCode::End)).typed("!");
        assert_eq!(t.app.source(), "fox dog cat!");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "fox dog cat", "first undo removes the typed '!'");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "cat dog cat", "second undo restores the original");
        Ok(())
    }

    #[test]
    fn picker_creates_new_notes() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("plan.md"), "# Plan\n")?;
        let mut t = T::new(&root, Some("plan.md"), false);
        t.app.set_root(root.clone());

        t.send(ctrl('b')).typed("ideas/todo").send(k(KeyCode::Enter));
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.document.path(), Some(root.join("ideas/todo.md").as_path()));
        assert!(root.join("ideas").is_dir(), "parent folders are created at once");
        assert!(!root.join("ideas/todo.md").exists(), "the file waits for its first save");
        t.typed("x").send(ctrl('s'));
        assert_eq!(fs::read_to_string(root.join("ideas/todo.md"))?, "x");

        t.send(ctrl('b')).typed("../x").send(k(KeyCode::Enter));
        assert!(t.status().contains("must stay inside"), "{}", t.status());
        assert!(matches!(t.app.prompt(), Some(Prompt::Files(_))), "the picker stays open");
        t.send(k(KeyCode::Esc));

        fs::create_dir(root.join("old"))?;
        fs::write(root.join("old/a.md"), "archived\n")?;
        t.app.config.files.ignore = vec!["old".into()];
        t.send(ctrl('b')).typed("old/a").send(k(KeyCode::Enter));
        assert_eq!(t.app.source(), "archived\n", "an existing but unscanned file opens");

        let mut v = T::new(&root, Some("plan.md"), true);
        v.app.set_root(root.clone());
        v.send(ctrl('b')).typed("zzz").send(k(KeyCode::Enter));
        assert!(matches!(v.app.prompt(), Some(Prompt::Files(_))), "--view never creates");
        Ok(())
    }

    #[test]
    fn autosave_saves_after_a_quiet_second() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("n.md"), "")?;
        let mut t = T::new(&root, Some("n.md"), false);
        t.app.enable_autosave();
        let t0 = Instant::now();
        t.typed("hi");
        t.app.tick(t0);
        t.app.tick(t0 + Duration::from_millis(900));
        assert_eq!(fs::read_to_string(root.join("n.md"))?, "", "not before a second");
        t.app.tick(t0 + Duration::from_millis(1000));
        assert_eq!(fs::read_to_string(root.join("n.md"))?, "hi");
        assert!(!t.app.is_dirty());
        assert!(t.app.status().is_none(), "autosave does not flash a status");

        let mut normal = T::new(&root, Some("n.md"), false);
        normal.typed("!");
        normal.app.tick(t0);
        normal.app.tick(t0 + Duration::from_secs(5));
        assert!(normal.app.is_dirty(), "normal sessions never autosave");
        Ok(())
    }

    #[test]
    fn autosave_flushes_on_switch_and_quit_and_pauses_on_conflict() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "a")?;
        fs::write(root.join("b.md"), "b")?;
        let mut t = T::new(&root, Some("a.md"), false);
        t.app.set_root(root.clone());
        t.app.enable_autosave();
        t.send(k(KeyCode::End)).typed("1");
        t.app.open_path(&root.join("b.md"))?;
        assert_eq!(fs::read_to_string(root.join("a.md"))?, "a1", "saved before switching");
        t.send(k(KeyCode::End)).typed("2").send(ctrl('q'));
        assert_eq!(fs::read_to_string(root.join("b.md"))?, "b2", "saved before quitting");
        assert!(t.app.should_exit(), "no quit prompt");

        let mut c = T::new(&root, Some("a.md"), false);
        c.app.enable_autosave();
        c.typed("x");
        fs::write(root.join("a.md"), "elsewhere")?;
        let t0 = Instant::now();
        c.app.tick(t0);
        assert!(c.app.disk_badge().is_some());
        c.app.tick(t0 + Duration::from_secs(2));
        assert_eq!(
            fs::read_to_string(root.join("a.md"))?,
            "elsewhere",
            "autosave never overwrites a file changed on disk"
        );
        Ok(())
    }

    /// Make `dir` unwritable; the returned guard restores it on drop.
    struct Locked(PathBuf);
    impl Locked {
        fn new(dir: &Path) -> Self {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
            Self(dir.to_path_buf())
        }
        fn unlock(&self) {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    impl Drop for Locked {
        fn drop(&mut self) {
            self.unlock();
        }
    }

    #[test]
    fn create_note_keeps_a_failed_save_error_visible() -> R {
        let (_g, root) = fixture()?;
        fs::create_dir(root.join("locked"))?;
        fs::write(root.join("locked/n.md"), "")?;
        let mut t = T::new(&root, Some("locked/n.md"), false);
        t.app.set_root(root.clone());
        t.app.enable_autosave();
        t.typed("x");
        let _lock = Locked::new(&root.join("locked"));
        t.send(ctrl('b')).typed("fresh").send(k(KeyCode::Enter));
        assert!(t.status().starts_with("Not saved"), "{}", t.status());
        Ok(())
    }

    #[test]
    fn create_note_on_an_open_buffer_does_not_claim_creation() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "a")?;
        let mut t = T::new(&root, Some("a.md"), false);
        t.app.set_root(root.clone());
        t.app.create_note(&root.join("fresh.md"));
        t.app.open_path(&root.join("a.md"))?;
        t.app.set_status("marker", false);
        t.app.create_note(&root.join("fresh.md"));
        assert_eq!(t.app.document.path(), Some(root.join("fresh.md").as_path()));
        assert!(!t.status().contains("created on first save"), "{}", t.status());
        Ok(())
    }

    #[test]
    fn autosave_drops_a_save_to_keep_status() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("n.md"), "")?;
        let mut t = T::new(&root, Some("n.md"), false);
        t.app.enable_autosave();
        t.typed("hi");
        t.app.set_status("Restored unsaved edits \u{2014} save to keep them", false);
        let t0 = Instant::now();
        t.app.tick(t0);
        t.app.tick(t0 + Duration::from_secs(1));
        assert_eq!(fs::read_to_string(root.join("n.md"))?, "hi");
        assert!(!t.status().contains("save to keep"), "{}", t.status());
        Ok(())
    }

    #[test]
    fn tab_on_blank_selected_lines_says_nothing_to_indent() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("\n\n");
        t.send(key(KeyCode::Up, KeyModifiers::SHIFT));
        t.send(key(KeyCode::Up, KeyModifiers::SHIFT));
        assert!(t.app.editor.selection_range().is_some());
        t.send(k(KeyCode::Tab));
        assert_eq!(t.status(), "Nothing to indent");
        Ok(())
    }

    #[test]
    fn a_failed_autosave_is_not_retried_until_the_source_changes() -> R {
        let (_g, root) = fixture()?;
        fs::create_dir(root.join("locked"))?;
        fs::write(root.join("locked/n.md"), "")?;
        let mut t = T::new(&root, Some("locked/n.md"), false);
        t.app.enable_autosave();
        t.typed("a");
        let lock = Locked::new(&root.join("locked"));
        let t0 = Instant::now();
        t.app.tick(t0);
        t.app.tick(t0 + Duration::from_secs(1));
        assert!(t.status().starts_with("Not saved"), "{}", t.status());

        t.app.set_status("marker", false);
        t.app.tick(t0 + Duration::from_secs(3));
        t.app.tick(t0 + Duration::from_secs(5));
        assert_eq!(t.status(), "marker", "no retry for the same source");

        lock.unlock();
        t.typed("b");
        t.app.tick(t0 + Duration::from_secs(6));
        t.app.tick(t0 + Duration::from_secs(8));
        assert_eq!(fs::read_to_string(root.join("locked/n.md"))?, "ab");
        Ok(())
    }

    #[test]
    fn second_format_press_unwraps() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("hello world").send(k(KeyCode::Home));
        for _ in 0..5 {
            t.send(key(KeyCode::Right, KeyModifiers::SHIFT));
        }
        t.send(ctrl('d')).send(k(KeyCode::Char('b')));
        assert_eq!(t.app.source(), "**hello** world");
        t.send(ctrl('d')).send(k(KeyCode::Char('b')));
        assert_eq!(t.app.source(), "hello world");

        let mut t = T::new(&root, None, false);
        t.paste("hello world");
        t.send(ctrl('d')).send(k(KeyCode::Char('s')));
        assert_eq!(t.app.source(), "hello ~~world~~");
        t.send(ctrl('d')).send(k(KeyCode::Char('s')));
        assert_eq!(t.app.source(), "hello world");
        Ok(())
    }

    #[test]
    fn prefix_shows_status_and_paste_cancels_it() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.send(ctrl('d'));
        assert_eq!(t.status(), "Ctrl+D …");
        assert!(!t.app.status().unwrap().error);
        t.paste("zz").typed("b");
        assert_eq!(t.app.source(), "zzb");
        Ok(())
    }

    #[test]
    fn formatting_prefix_wraps_and_undos() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("hello world").send(k(KeyCode::Home));
        for _ in 0..5 {
            t.send(key(KeyCode::Right, KeyModifiers::SHIFT));
        }
        t.send(ctrl('d')).send(k(KeyCode::Char('b')));
        assert_eq!(t.app.source(), "**hello** world");
        t.send(ctrl('z'));
        assert_eq!(t.app.source(), "hello world", "one undo step");
        t.send(ctrl('y'));
        assert_eq!(t.app.source(), "**hello** world");
        t.send(ctrl('d')).send(k(KeyCode::Esc));
        assert_eq!(t.app.source(), "**hello** world", "Esc cancels a prefix");
        t.send(ctrl('d')).send(k(KeyCode::Char('q')));
        assert!(t.status().starts_with("Unknown editing key"));
        Ok(())
    }

    #[test]
    fn formatting_word_link_and_heading_commands() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("say hi").send(ctrl('d')).send(k(KeyCode::Char('i')));
        assert_eq!(t.app.source(), "say *hi*");

        let mut l = T::new(&root, None, false);
        l.paste("Title").send(ctrl('d')).send(k(KeyCode::Char('l')));
        assert_eq!(l.app.source(), "[Title]()");
        assert_eq!(l.app.editor.cursor(), (0, 8), "cursor inside the parentheses");
        l.send(ctrl('d')).send(k(KeyCode::Char('l')));
        assert_eq!(l.app.source(), "Title", "Link unwraps");

        let mut h = T::new(&root, None, false);
        h.paste("Title")
            .send(ctrl('d'))
            .send(k(KeyCode::Char('h')));
        assert_eq!(h.app.source(), "# Title");
        h.send(ctrl('d'))
            .send(key(KeyCode::Char('H'), KeyModifiers::SHIFT));
        assert_eq!(h.app.source(), "Title");
        Ok(())
    }

    #[test]
    fn view_rejects_formatting_prefix() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("v.md"), "text")?;
        let mut v = T::new(&root, Some("v.md"), true);
        v.send(ctrl('d'));
        assert_eq!(v.status(), "Read-only — open without --view to edit");
        assert_eq!(v.app.source(), "text");
        Ok(())
    }

    #[test]
    fn formatting_prefix_needs_source_focus() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false);
        t.paste("hello");
        t.send(ctrl('p'));
        t.send(ctrl('p'));
        assert_eq!(t.app.layout(), Layout::Preview);
        t.send(ctrl('d')).send(k(KeyCode::Char('b')));
        assert_eq!(t.app.source(), "hello");
        assert_eq!(t.status(), "Focus the source to edit — F6 switches focus");
        Ok(())
    }
}
