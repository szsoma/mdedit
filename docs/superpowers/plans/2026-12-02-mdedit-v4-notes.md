# mdedit v4 notes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add indent/outdent, `Ctrl+D x` task ticks, picker note creation, autosave and `mdedit --scratch` to mdedit.

**Architecture:** Pure text rules go in `editing.rs` (indent), `outline.rs` (task line detection), `picker.rs` (create row and name rules) and a new `notes.rs` (scratch folder). `App` in `app.rs` turns their results into widget operations through the existing `apply_edit`, `toggle_task`, `save` and buffer-switching code. `ui.rs` only draws. `document.rs` is not changed.

**Tech Stack:** Rust 2024 (1.88+), ratatui 0.30, ratatui-textarea 0.9, crossterm 0.29, pulldown-cmark 0.13, walkdir, serde/toml, tempfile (tests).

**Spec:** `docs/superpowers/specs/2026-12-02-mdedit-v4-notes-design.md`

## Global Constraints

- **Start condition:** v3 is merged and tagged 3.0.0 first. Task 2 needs `pending_prefix` and `handle_editing_key` from v3 Task 3 (`docs/superpowers/plans/2026-11-30-mdedit-v3-editing.md`). Create the branch `v4` from that state.
- Keep every v1–v3 behaviour, key and test. The one intentional change: `Tab` in the source pane indents the line instead of inserting spaces at the cursor.
- All text edits go through `App::apply_edit` (or the existing `toggle_task` path) so each command is exactly one undo step and the dirty marker, recovery, conflict checks, multiple buffers and quit-walk keep working.
- Autosave uses the same conflict-checked atomic save as `Ctrl+S`. No new disk-write code in `document.rs`.
- `--view` sessions never modify text; every new editing command shows `Read-only — open without --view to edit`.
- Every task ends with `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings` green before its commit.
- Commit messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## File map

| File | Change | Task |
| --- | --- | --- |
| `src/editing.rs` | `Indent` enum, `indent_edit` | 1 |
| `src/app.rs` | `Tab`/`BackTab` routing, `indent`; `Ctrl+D x`; picker create handling; autosave | 1, 2, 3, 4 |
| `src/outline.rs` | `task_on_line` | 2 |
| `src/picker.rs` | `allow_create`, `create_name`, `create_target`, `FileAction::Create`/`Invalid` | 3 |
| `src/ui.rs` | Create row in `draw_files`; footer badge; `HELP` rows | 3, 4, 6 |
| `src/cli.rs` | `Launch::Scratch`, `USAGE` | 5 |
| `src/config.rs` | `ScratchConfig` | 5 |
| `src/notes.rs` | New: notes folder resolution, creation, first note | 5 |
| `src/main.rs` | `mod notes`, scratch launch, earlier config load | 5 |
| `README.md`, `Cargo.toml` | Docs, 4.0.0 | 6 |

---

### Task 1: Indent and outdent with Tab / Shift+Tab (V4-01)

**Files:**
- Modify: `src/editing.rs` (add after `word_at`, tests in its `mod tests`)
- Modify: `src/app.rs` (`handle_source_key`, `handle_viewer_key`, new `indent` method, tests)

**Interfaces:**
- Consumes: `editing::{Position, Selection, Edit}`, `App::apply_edit(Edit)` (existing).
- Produces: `pub(crate) enum Indent { In, Out }`, `pub(crate) fn indent_edit(lines: &[String], cursor: Position, selection: Option<Selection>, dir: Indent) -> Option<Edit>`, `App::indent(&mut self, dir: editing::Indent)`.

- [ ] **Step 1: Write the failing pure tests** in `src/editing.rs` `mod tests`:

```rust
    fn sel(a: (usize, usize), b: (usize, usize)) -> Option<Selection> {
        Some(Selection { start: Position::new(a.0, a.1), end: Position::new(b.0, b.1) })
    }

    #[test]
    fn indents_the_cursor_line() {
        let l = lines("- a\n- b");
        let e = indent_edit(&l, Position::new(1, 3), None, Indent::In).unwrap();
        assert_eq!((e.start, e.end), (Position::new(1, 0), Position::new(1, 3)));
        assert_eq!(e.text, "  - b");
        assert_eq!(e.cursor, Position::new(1, 5));
        assert_eq!(e.selection, None);
        let e = indent_edit(&lines(""), Position::new(0, 0), None, Indent::In).unwrap();
        assert_eq!(e.text, "  ", "a single empty line is still indented");
    }

    #[test]
    fn outdents_spaces_or_one_tab() {
        let e = indent_edit(&lines("   x"), Position::new(0, 1), None, Indent::Out).unwrap();
        assert_eq!(e.text, " x");
        assert_eq!(e.cursor, Position::new(0, 0), "the cursor never moves before column 0");
        let e = indent_edit(&lines("\t\tx"), Position::new(0, 2), None, Indent::Out).unwrap();
        assert_eq!(e.text, "\tx");
        assert_eq!(e.cursor, Position::new(0, 1));
        let e = indent_edit(&lines(" é"), Position::new(0, 2), None, Indent::Out).unwrap();
        assert_eq!((e.text.as_str(), e.cursor), ("é", Position::new(0, 1)));
        assert_eq!(indent_edit(&lines("x"), Position::new(0, 0), None, Indent::Out), None);
    }

    #[test]
    fn indents_every_selected_line() {
        let l = lines("a\n\nb\nc");
        let e = indent_edit(&l, Position::new(2, 1), sel((0, 1), (2, 1)), Indent::In).unwrap();
        assert_eq!((e.start, e.end), (Position::new(0, 0), Position::new(2, 1)));
        assert_eq!(e.text, "  a\n\n  b", "blank lines in a multi-line selection are skipped");
        assert_eq!(e.selection, sel((0, 3), (2, 3)));

        let e = indent_edit(&l, Position::new(2, 0), sel((0, 0), (2, 0)), Indent::In).unwrap();
        assert_eq!(e.end, Position::new(1, 0), "a selection ending at column 0 leaves that line alone");
        assert_eq!(e.text, "  a\n");
        assert_eq!(e.selection, sel((0, 2), (2, 0)));

        let l = lines("  a\nb");
        let e = indent_edit(&l, Position::new(1, 1), sel((0, 0), (1, 1)), Indent::Out).unwrap();
        assert_eq!(e.text, "a\nb", "lines with nothing to remove are left alone");
    }
```

- [ ] **Step 2: Run them to see them fail**

Run: `rtk cargo test editing::`
Expected: FAIL to compile — `indent_edit` and `Indent` not found.

- [ ] **Step 3: Implement `indent_edit`** in `src/editing.rs` after `word_at`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Indent {
    In,
    Out,
}

const INDENT: &str = "  ";

/// Indent or outdent the cursor's line, or every line a selection touches.
/// A selection ending at column 0 of a later line does not touch that line.
/// `None` means nothing changes (outdenting lines that have no indentation).
pub(crate) fn indent_edit(
    lines: &[String],
    cursor: Position,
    selection: Option<Selection>,
    dir: Indent,
) -> Option<Edit> {
    let (first, mut last) = match selection {
        Some(s) => (s.start.row, s.end.row),
        None => (cursor.row, cursor.row),
    };
    if let Some(s) = selection
        && s.end.row > s.start.row
        && s.end.col == 0
    {
        last -= 1;
    }
    if lines.is_empty() || first >= lines.len() {
        return None;
    }
    let last = last.min(lines.len() - 1);
    let multi = last > first;
    let mut deltas: Vec<isize> = Vec::with_capacity(last - first + 1);
    let mut out: Vec<String> = Vec::with_capacity(last - first + 1);
    for line in &lines[first..=last] {
        let (new, delta) = match dir {
            Indent::In if multi && line.is_empty() => (line.clone(), 0),
            Indent::In => (format!("{INDENT}{line}"), INDENT.len() as isize),
            Indent::Out => {
                let n = if line.starts_with('\t') {
                    1
                } else {
                    line.chars().take(INDENT.len()).take_while(|&c| c == ' ').count()
                };
                (line.chars().skip(n).collect(), -(n as isize))
            }
        };
        deltas.push(delta);
        out.push(new);
    }
    if deltas.iter().all(|&d| d == 0) {
        return None;
    }
    let shift = |p: Position| {
        if p.row < first || p.row > last {
            return p;
        }
        let d = deltas[p.row - first];
        let col = if d >= 0 {
            p.col + d.unsigned_abs()
        } else {
            p.col.saturating_sub(d.unsigned_abs())
        };
        Position::new(p.row, col)
    };
    Some(Edit {
        start: Position::new(first, 0),
        end: Position::new(last, lines[last].chars().count()),
        text: out.join("\n"),
        cursor: shift(cursor),
        selection: selection.map(|s| Selection {
            start: shift(s.start),
            end: shift(s.end),
        }),
    })
}
```

- [ ] **Step 4: Run the pure tests**

Run: `rtk cargo test editing::`
Expected: PASS.

- [ ] **Step 5: Write the failing App test** in `src/app.rs` `mod tests`:

```rust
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
```

- [ ] **Step 6: Run it to see it fail**

Run: `rtk cargo test tab_indents_and_shift_tab_outdents`
Expected: FAIL — the source is `"- a\n- b    "` or similar, because `Tab` still reaches the textarea.

- [ ] **Step 7: Wire the keys in `src/app.rs`**

At the top of `handle_source_key`, right after the `let sup = …;` line and before the `Enter` check, add:

```rust
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) && !ctrl && !alt && !sup {
            self.indent(if key.code == KeyCode::BackTab {
                editing::Indent::Out
            } else {
                editing::Indent::In
            });
            return;
        }
```

In `handle_viewer_key`, add this arm just before the final `else if let Some(intent) = Self::scroll_intent(&key, true)` arm:

```rust
        } else if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.set_status("Read-only — open without --view to edit", true);
```

Add the method next to `move_line`:

```rust
    /// Tab / Shift+Tab: indent or outdent the cursor's line or the selected lines.
    fn indent(&mut self, dir: editing::Indent) {
        let lines = self.editor.lines().to_vec();
        let (row, col) = self.editor.cursor();
        let selection = self
            .editor
            .selection_range()
            .map(|((sr, sc), (er, ec))| editing::Selection {
                start: editing::Position::new(sr, sc),
                end: editing::Position::new(er, ec),
            });
        match editing::indent_edit(&lines, editing::Position::new(row, col), selection, dir) {
            Some(edit) => self.apply_edit(edit),
            None => self.set_status("Nothing to outdent", false),
        }
    }
```

- [ ] **Step 8: Run all tests and clippy**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 9: Commit**

```bash
rtk git add src/editing.rs src/app.rs
rtk git commit -m "feat: indent and outdent lines with Tab and Shift+Tab

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 2: Tick a task from the source with Ctrl+D x (V4-02)

**Files:**
- Modify: `src/outline.rs` (new function, tests)
- Modify: `src/app.rs` (`handle_editing_key` from v3 Task 3, new `toggle_task_at_cursor`, tests)

**Interfaces:**
- Consumes: `App::toggle_task(&TaskItem)`, `outline::TaskItem { row, col, checked, text }`, `App::handle_editing_key` and `pending_prefix` (v3 Task 3).
- Produces: `pub(crate) fn task_on_line(line: &str) -> Option<(usize, bool)>` (char column of the box character, checked).

- [ ] **Step 1: Write the failing pure test** in `src/outline.rs` `mod tests`:

```rust
    #[test]
    fn finds_the_task_on_a_line() {
        assert_eq!(task_on_line("- [ ] one"), Some((3, false)));
        assert_eq!(task_on_line("* [x] done"), Some((3, true)));
        assert_eq!(task_on_line("+ [X] done"), Some((3, true)));
        assert_eq!(task_on_line("    - [ ] nested"), Some((7, false)));
        assert_eq!(task_on_line("\t- [ ]"), Some((4, false)));
        assert_eq!(task_on_line("- plain item"), None);
        assert_eq!(task_on_line("text with - [ ] inside"), None);
        assert_eq!(task_on_line("- [y] no"), None);
        assert_eq!(task_on_line("- [ ]x"), None);
        assert_eq!(task_on_line(""), None);
    }
```

- [ ] **Step 2: Run it to see it fail**

Run: `rtk cargo test outline::`
Expected: FAIL to compile — `task_on_line` not found.

- [ ] **Step 3: Implement it** in `src/outline.rs` after `parse`:

```rust
/// The box of a `- [ ]` / `* [x]` / `+ [X]` task item on one source line, at any indent:
/// (char column of the character between the brackets, checked).
pub(crate) fn task_on_line(line: &str) -> Option<(usize, bool)> {
    let indent = line.chars().take_while(|&c| c == ' ' || c == '\t').count();
    let mut c = line.chars().skip(indent);
    let (bullet, space, open, mark, close) = (c.next()?, c.next()?, c.next()?, c.next()?, c.next()?);
    if !matches!(bullet, '-' | '*' | '+') || space != ' ' || open != '[' || close != ']' {
        return None;
    }
    let checked = match mark {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    if c.next().is_some_and(|after| after != ' ') {
        return None;
    }
    Some((indent + 3, checked))
}
```

- [ ] **Step 4: Run the pure test**

Run: `rtk cargo test outline::`
Expected: PASS.

- [ ] **Step 5: Write the failing App test** in `src/app.rs` `mod tests`:

```rust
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

        t.typed("!");
        t.send(k(KeyCode::Up)).send(ctrl('d')).send(k(KeyCode::Char('x')));
        assert_eq!(t.app.source(), "- [x] one\n!text\n");
        assert_eq!(
            fs::read_to_string(root.join("t.md"))?,
            "- [x] one\ntext\n",
            "a dirty buffer is only marked, not saved"
        );
        Ok(())
    }
```

- [ ] **Step 6: Run it to see it fail**

Run: `rtk cargo test ctrl_d_x_ticks`
Expected: FAIL — the status is the v3 `Unknown editing key …` message and the source is unchanged.

- [ ] **Step 7: Wire `x` into the v3 prefix router**

In `handle_editing_key` (added by v3 Task 3), add this arm to the `match key.code` next to the `'b'` arm:

```rust
            KeyCode::Char('x') if !shift => self.toggle_task_at_cursor(),
```

and change its unknown-key status text from `"Unknown editing key — Ctrl+D b/i/c/s/l/h/H"` to `"Unknown editing key — Ctrl+D b/i/c/s/l/h/H/x"`.

Add the method next to `toggle_task`:

```rust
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
```

`--view` needs nothing new: v3 already answers `Ctrl+D` in `handle_viewer_key` with the read-only status.

- [ ] **Step 8: Run all tests and clippy**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 9: Commit**

```bash
rtk git add src/outline.rs src/app.rs
rtk git commit -m "feat: tick the task on the cursor's line with Ctrl+D x

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 3: Create a note from the file picker (V4-04)

**Files:**
- Modify: `src/picker.rs` (fields, methods, `handle`, tests)
- Modify: `src/app.rs` (`open_files`, `handle_prompt_key` `Prompt::Files` arm, new `create_note`, tests)
- Modify: `src/ui.rs` (`draw_files`, one rendering test)

**Interfaces:**
- Consumes: `workspace::is_markdown`, `Document::open(launch_dir, Some(rel), true)`, `App::add_buffer`, `App::switch_to`, `App::open_and_report`.
- Produces: `FilePicker::allow_create(self, root: PathBuf) -> Self`, `FilePicker::create_name(&self) -> Option<String>`, `pub(crate) fn create_target(root: &Path, name: &str) -> Result<PathBuf, String>`, `FileAction::Create(PathBuf)`, `FileAction::Invalid(String)`.

- [ ] **Step 1: Write the failing picker tests** in `src/picker.rs` `mod tests` (add `use crate::app::LineField; use ratatui::crossterm::event::{KeyCode, KeyEvent}; use std::path::Path;` to the test module's imports):

```rust
    fn press(p: &mut FilePicker, code: KeyCode) -> FileAction {
        p.handle(&KeyEvent::from(code))
    }

    #[test]
    fn offers_to_create_unknown_names() {
        let entries = vec![entry("plan.md"), entry("docs/spec.md")];
        let mut p = FilePicker::new(entries.clone(), vec![], None).allow_create(PathBuf::from("/r"));
        assert_eq!(p.create_name(), None, "empty filter");
        p.filter = LineField::new("plan");
        assert_eq!(p.create_name(), None, "exact match without the extension");
        p.filter = LineField::new("docs/spec.md");
        assert_eq!(p.create_name(), None, "exact match");
        p.filter = LineField::new(" ideas/todo ");
        assert_eq!(p.create_name().as_deref(), Some("ideas/todo.md"));
        p.filter = LineField::new("notes.markdown");
        assert_eq!(p.create_name().as_deref(), Some("notes.markdown"));

        let mut view = FilePicker::new(entries, vec![], None);
        view.filter = LineField::new("zzz");
        assert_eq!(view.create_name(), None, "no create row without allow_create");
    }

    #[test]
    fn create_targets_stay_inside_the_root() {
        let root = Path::new("/r");
        assert_eq!(create_target(root, "ideas/todo.md"), Ok(PathBuf::from("/r/ideas/todo.md")));
        for bad in ["/etc/x.md", "../x.md", "a/../x.md", "./x.md", ".hidden.md", "dir/.md"] {
            assert!(create_target(root, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn enter_on_the_create_row_creates() {
        let mut p = FilePicker::new(vec![entry("plan.md")], vec![], None)
            .allow_create(PathBuf::from("/r"));
        for c in "zzz".chars() {
            press(&mut p, KeyCode::Char(c));
        }
        assert_eq!(press(&mut p, KeyCode::Enter), FileAction::Create("/r/zzz.md".into()));

        p.filter = LineField::new("../x");
        p.selected = 0;
        assert!(matches!(press(&mut p, KeyCode::Enter), FileAction::Invalid(_)));

        p.filter = LineField::new("pl");
        p.selected = 0;
        assert_eq!(press(&mut p, KeyCode::Enter), FileAction::Open("/r/plan.md".into()));
        press(&mut p, KeyCode::Down);
        assert_eq!(p.selected, 1, "the create row follows the matches");
        assert_eq!(press(&mut p, KeyCode::Enter), FileAction::Create("/r/pl.md".into()));
    }
```

- [ ] **Step 2: Run them to see them fail**

Run: `rtk cargo test picker::`
Expected: FAIL to compile — `allow_create`, `create_name`, `create_target`, `FileAction::Create` not found.

- [ ] **Step 3: Implement the picker side** in `src/picker.rs`

Change the imports to:

```rust
use std::path::{Component, Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::{app::LineField, workspace::{self, FileEntry}};
```

Extend `FileAction`:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileAction {
    Stay,
    Close,
    Open(PathBuf),
    /// Create this new note (an absolute path under the workspace root).
    Create(PathBuf),
    /// The typed name was refused; the message says why.
    Invalid(String),
}
```

Add a field to `FilePicker` and initialize it as `create_root: None` in `new`:

```rust
    /// Set when typing an unknown name may create a note under this root.
    pub(crate) create_root: Option<PathBuf>,
```

Add the methods to `impl FilePicker`:

```rust
    pub(crate) fn allow_create(mut self, root: PathBuf) -> Self {
        self.create_root = Some(root);
        self
    }

    /// The note the create row would make, or `None` when no create row is shown.
    pub(crate) fn create_name(&self) -> Option<String> {
        self.create_root.as_ref()?;
        let name = self.filter.text.trim();
        if name.is_empty() {
            return None;
        }
        let exact = self.entries.iter().any(|e| {
            e.rel == name || Path::new(&e.rel).with_extension("").to_string_lossy() == name
        });
        if exact {
            return None;
        }
        Some(if workspace::is_markdown(Path::new(name)) {
            name.to_owned()
        } else {
            format!("{name}.md")
        })
    }
```

Add a free function after `rank`:

```rust
/// Resolve a typed note name under `root`. Only plain, non-hidden path components are allowed.
pub(crate) fn create_target(root: &Path, name: &str) -> Result<PathBuf, String> {
    let rel = Path::new(name);
    let plain = rel.components().all(|c| match c {
        Component::Normal(part) => !part.to_string_lossy().starts_with('.'),
        _ => false,
    });
    if name.is_empty() || !plain {
        return Err(format!("Note names must stay inside {}", root.display()));
    }
    Ok(root.join(rel))
}
```

Replace the `Down` and `Enter` arms of `handle`:

```rust
            KeyCode::Down => {
                let rows = visible.len() + usize::from(self.create_name().is_some());
                self.selected = (self.selected + 1).min(rows.saturating_sub(1))
            }
            KeyCode::Enter => {
                if self.selected >= visible.len()
                    && let (Some(name), Some(root)) = (self.create_name(), &self.create_root)
                {
                    return match create_target(root, &name) {
                        Ok(path) => FileAction::Create(path),
                        Err(message) => FileAction::Invalid(message),
                    };
                }
                return visible.get(self.selected).map_or(FileAction::Stay, |&i| {
                    FileAction::Open(self.entries[i].path.clone())
                });
            }
```

- [ ] **Step 4: Run the picker tests**

Run: `rtk cargo test picker::`
Expected: PASS. (The build fails in `app.rs` with a non-exhaustive match until Step 7; if so, do Step 7's match arms first, then re-run.)

- [ ] **Step 5: Write the failing App test** in `src/app.rs` `mod tests`:

```rust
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
```

- [ ] **Step 6: Run it to see it fail**

Run: `rtk cargo test picker_creates_new_notes`
Expected: FAIL — the picker has no create row, so `Enter` stays in the picker.

- [ ] **Step 7: Handle creation in `src/app.rs`**

In `open_files`, build the picker with the create row for edit sessions:

```rust
        let picker = FilePicker::new(entries, self.open_buffers(), previous);
        self.prompt = Some(Prompt::Files(if self.read_only {
            picker
        } else {
            picker.allow_create(self.root.clone())
        }));
```

(replacing the existing `self.prompt = Some(Prompt::Files(FilePicker::new(…)));` statement).

In `handle_prompt_key`, replace the `Prompt::Files` arm with:

```rust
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
```

Add the method next to `open_and_report`:

```rust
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
            Some(i) => self.switch_to(i),
            None => {
                self.add_buffer(document);
                self.switch_to(self.parked.len() - 1);
            }
        }
        self.set_status(
            format!("New note {} — created on first save", rel.display()),
            false,
        );
    }
```

- [ ] **Step 8: Draw the create row** in `src/ui.rs` `draw_files`

Change `let items = picker` to `let mut items: Vec<Line> = picker` and, right after that `.collect();`, add:

```rust
    if let Some(name) = picker.create_name() {
        items.push(Line::from(vec![
            Span::raw("+ ").fg(Color::Green),
            Span::raw(format!("Create {name}")).fg(Color::Green),
        ]));
    }
```

Add a rendering test in `src/ui.rs` `mod tests`:

```rust
    #[test]
    fn picker_shows_the_create_row() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "a\n")?;
        let mut t = T::new(&root, Some("a.md"), false, None, 120, 20);
        t.app.set_root(root.clone());
        t.send(Event::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)));
        for c in "idea".chars() {
            t.send(Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)));
        }
        let text = screen(t.draw());
        assert!(text.contains("+ Create idea.md"), "{text}");
        Ok(())
    }
```

If the `ui.rs` test module does not already import `KeyEvent`, `KeyCode` and `KeyModifiers`, add `use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};` to it.

- [ ] **Step 9: Run all tests and clippy**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 10: Commit**

```bash
rtk git add src/picker.rs src/app.rs src/ui.rs
rtk git commit -m "feat: create a note by typing a new name in the file picker

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 4: Autosave for scratch sessions (V4-05)

**Files:**
- Modify: `src/app.rs` (fields, `enable_autosave`, `autosave`, `autosave_tick`, `flush_autosave`, hooks in `tick`, `switch_to`, `swap_active`, `begin_quit`, tests)
- Modify: `src/ui.rs` (`draw_footer`, one rendering test)

**Interfaces:**
- Consumes: `App::save(SavePurpose::Save)`, `App::is_dirty`, `App::tick(now)`, `disk_badge`.
- Produces: `App::enable_autosave(&mut self)`, `App::autosave(&self) -> bool` (Task 5 calls `enable_autosave` for `--scratch`).

- [ ] **Step 1: Write the failing App tests** in `src/app.rs` `mod tests`:

```rust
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
```

Add `use std::time::{Duration, Instant};` to the test module if it is not already imported there.

- [ ] **Step 2: Run them to see them fail**

Run: `rtk cargo test autosave_`
Expected: FAIL to compile — `enable_autosave` not found.

- [ ] **Step 3: Add the state** in `src/app.rs`

Next to the other constants:

```rust
const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);
```

Add fields to `App` (after `pending_recovery`) and initialize them in `App::new` as `autosave: false, autosave_seen: None, autosave_tried: None,`:

```rust
    /// Scratch sessions save by themselves (V4-05).
    autosave: bool,
    /// The source the last tick saw, and when it last changed.
    autosave_seen: Option<(String, Instant)>,
    /// The source the last autosave tried to write; not retried until it changes.
    autosave_tried: Option<String>,
```

- [ ] **Step 4: Implement autosave**

Add these methods after `set_root`:

```rust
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
        if !self.is_dirty() {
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
```

Hook it in:

- In `tick`, right after `self.write_recovery(now, false);`, add `self.autosave_tick(now);`.
- In `switch_to`, make `self.flush_autosave();` the first line.
- In `swap_active`, after `self.last_poll = None;`, add `self.autosave_seen = None;` and `self.autosave_tried = None;`.
- In `begin_quit`, make `self.flush_autosave();` the first line.

- [ ] **Step 5: Run the autosave tests**

Run: `rtk cargo test autosave_`
Expected: PASS.

- [ ] **Step 6: Show the footer badge** in `src/ui.rs` `draw_footer`

Replace the `Focus::Source` branch with:

```rust
    } else if app.focus() == Focus::Source {
        let cursor = app.editor.cursor();
        let words = source.split_whitespace().count();
        let scratch = if app.autosave() { " · Scratch · autosave" } else { "" };
        Line::from(format!(
            " Ln {}, Col {} · {words} words{scratch}",
            cursor.0 + 1,
            cursor.1 + 1
        ))
```

Add a test in `src/ui.rs` `mod tests`:

```rust
    #[test]
    fn footer_shows_scratch_autosave() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "two words\n")?;
        let mut t = T::new(&root, Some("a.md"), false, None, 120, 10);
        assert!(!screen(t.draw()).contains("autosave"));
        t.app.enable_autosave();
        let text = screen(t.draw());
        assert!(text.contains("2 words · Scratch · autosave"), "{text}");
        Ok(())
    }
```

- [ ] **Step 7: Run all tests and clippy**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings. `enable_autosave` is only called from tests until Task 5; if clippy reports it as dead code in the non-test build, add `#[cfg_attr(not(test), allow(dead_code))]` above it and remove that attribute in Task 5.

- [ ] **Step 8: Commit**

```bash
rtk git add src/app.rs src/ui.rs
rtk git commit -m "feat: autosave a second after typing stops, when enabled

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 5: `mdedit --scratch` and the notes folder (V4-03)

**Files:**
- Create: `src/notes.rs`
- Modify: `src/cli.rs` (`Launch::Scratch`, `USAGE`, test)
- Modify: `src/config.rs` (`ScratchConfig`, test)
- Modify: `src/main.rs` (`mod notes`, config loaded before documents, scratch launch)

**Interfaces:**
- Consumes: `workspace::scan(root, ignore) -> Vec<FileEntry>` (newest first), `App::enable_autosave` (Task 4), `Config.files.ignore`.
- Produces: `notes::notes_dir(configured: Option<&str>, xdg_data: Option<&Path>, home: Option<&Path>) -> Option<PathBuf>`, `notes::ensure_dir(dir: &Path) -> io::Result<()>`, `notes::initial_note(dir: &Path, ignore: &[String]) -> PathBuf`, `cli::Launch::Scratch`, `config::ScratchConfig { notes_dir: Option<String> }`.

- [ ] **Step 1: Write the failing CLI and config tests**

In `src/cli.rs` `mod tests`:

```rust
    #[test]
    fn parses_scratch() {
        assert_eq!(parse_args(["--scratch".into()]), Ok(Launch::Scratch));
        assert_eq!(parse_args(["-s".into()]), Ok(Launch::Scratch));
        assert!(parse_args(["-s".into(), "x.md".into()]).is_err());
    }
```

In `src/config.rs` `mod tests`:

```rust
    #[test]
    fn parses_scratch_notes_dir() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("s.toml"), "[scratch]\nnotes_dir = \"~/notes\"\n")?;
        let (c, w) = load(Some(&root.join("s.toml")));
        assert_eq!(w, None);
        assert_eq!(c.scratch.notes_dir.as_deref(), Some("~/notes"));
        assert_eq!(Config::default().scratch.notes_dir, None);
        Ok(())
    }
```

- [ ] **Step 2: Run them to see them fail**

Run: `rtk cargo test cli:: config::`
Expected: FAIL to compile — `Launch::Scratch` and `scratch` field not found.

- [ ] **Step 3: Implement CLI and config**

In `src/cli.rs`, add `Scratch,` to `enum Launch`, and add a third entry to the flag table in `parse_args`:

```rust
    for (flags, launch) in [
        (["--help", "-h"], Launch::Help),
        (["--version", "-V"], Launch::Version),
        (["--scratch", "-s"], Launch::Scratch),
    ] {
```

In `USAGE`, add after the `mdedit --view -` lines:

```
  mdedit -s, --scratch
                     Open the scratch notes folder; notes autosave
```

In `src/config.rs`, add:

```rust
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ScratchConfig {
    /// Notes folder for `--scratch`; `~/` expands, a relative value is under home.
    pub(crate) notes_dir: Option<String>,
}
```

Add `pub(crate) scratch: ScratchConfig,` to `Config` after `files`, and `scratch: ScratchConfig::default(),` to `Config::default()`.

- [ ] **Step 4: Run them**

Run: `rtk cargo test cli:: config::`
Expected: PASS. (`main.rs` fails to compile on the non-exhaustive `match launch` until Step 9; if it blocks the test build, add `cli::Launch::Scratch => (Vec::new(), false, false),` to that match now.)

- [ ] **Step 5: Write the failing notes tests** — create `src/notes.rs` with only the test module, and add `mod notes;` to `src/main.rs` after `mod navigator;`:

```rust
//! The scratch notes folder for `mdedit --scratch` (V4-03).

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::fixture;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::Path,
        time::{Duration, SystemTime},
    };

    type R = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn resolves_the_notes_folder() {
        let home = Some(Path::new("/h"));
        let xdg = Some(Path::new("/x"));
        assert_eq!(notes_dir(Some("~/n"), xdg, home), Some("/h/n".into()));
        assert_eq!(notes_dir(Some("/abs/n"), xdg, home), Some("/abs/n".into()));
        assert_eq!(notes_dir(Some("rel"), xdg, home), Some("/h/rel".into()));
        assert_eq!(notes_dir(Some("~"), xdg, home), Some("/h".into()));
        assert_eq!(notes_dir(Some("  "), xdg, home), Some("/x/mdedit/notes".into()));
        assert_eq!(notes_dir(None, xdg, home), Some("/x/mdedit/notes".into()));
        assert_eq!(
            notes_dir(None, Some(Path::new("rel")), home),
            Some("/h/.local/share/mdedit/notes".into()),
            "a relative XDG value is ignored"
        );
        assert_eq!(notes_dir(None, None, None), None);
    }

    #[test]
    fn creates_a_private_folder() -> R {
        let (_g, root) = fixture()?;
        let dir = root.join("a/notes");
        ensure_dir(&dir)?;
        assert!(dir.is_dir());
        assert_eq!(fs::metadata(&dir)?.permissions().mode() & 0o777, 0o700);
        ensure_dir(&dir)?;
        Ok(())
    }

    #[test]
    fn opens_the_newest_note_or_scratch() -> R {
        let (_g, root) = fixture()?;
        assert_eq!(initial_note(&root, &[]), root.join("scratch.md"));
        fs::write(root.join("old.md"), "")?;
        fs::write(root.join("new.md"), "")?;
        fs::File::options()
            .write(true)
            .open(root.join("old.md"))?
            .set_modified(SystemTime::now() - Duration::from_secs(60))?;
        assert_eq!(initial_note(&root, &[]), root.join("new.md"));
        Ok(())
    }
}
```

- [ ] **Step 6: Run them to see them fail**

Run: `rtk cargo test notes::`
Expected: FAIL to compile — `notes_dir`, `ensure_dir`, `initial_note` not found.

- [ ] **Step 7: Implement `src/notes.rs`** above the test module:

```rust
use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use crate::workspace;

/// `notes_dir` from the config (`~/` expands; relative values are under home), else
/// `$XDG_DATA_HOME/mdedit/notes` when that is absolute, else `~/.local/share/mdedit/notes`.
pub(crate) fn notes_dir(
    configured: Option<&str>,
    xdg_data: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = configured.map(str::trim).filter(|d| !d.is_empty()) {
        if dir == "~" {
            return home.map(Path::to_path_buf);
        }
        let dir = dir.strip_prefix("~/").unwrap_or(dir);
        return if Path::new(dir).is_absolute() {
            Some(PathBuf::from(dir))
        } else {
            home.map(|h| h.join(dir))
        };
    }
    xdg_data
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| home.map(|h| h.join(".local").join("share")))
        .map(|base| base.join("mdedit").join("notes"))
}

/// Create the folder, readable only by the user, if it is missing.
pub(crate) fn ensure_dir(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// The most recently modified note, or `scratch.md` (created on first save) in an empty folder.
pub(crate) fn initial_note(dir: &Path, ignore: &[String]) -> PathBuf {
    workspace::scan(dir, ignore)
        .into_iter()
        .next()
        .map_or_else(|| dir.join("scratch.md"), |e| e.path)
}
```

- [ ] **Step 8: Run the notes tests**

Run: `rtk cargo test notes::`
Expected: PASS.

- [ ] **Step 9: Wire the launch in `src/main.rs`**

Right after the `launch_dir` block, load the config there instead of after the `App` is built, and resolve the scratch folder:

```rust
    let xdg = env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from);
    let (config, warning) =
        config::load(config::config_path(xdg.as_deref(), home.as_deref()).as_deref());
    let scratch_dir = if matches!(launch, cli::Launch::Scratch) {
        let xdg_data = env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from);
        let Some(dir) = notes::notes_dir(
            config.scratch.notes_dir.as_deref(),
            xdg_data.as_deref(),
            home.as_deref(),
        ) else {
            eprintln!("mdedit: no notes folder: set HOME or [scratch] notes_dir in config.toml");
            return ExitCode::FAILURE;
        };
        if let Err(error) = notes::ensure_dir(&dir) {
            eprintln!("mdedit: can't create notes folder {}: {error}", dir.display());
            return ExitCode::FAILURE;
        }
        Some(dir.canonicalize().unwrap_or(dir))
    } else {
        None
    };
```

Delete the later three lines that loaded the config (`let xdg = …`, `let (config, warning) = …`), keeping `app.apply_config(config, warning);` where it is.

In the `let (paths, read_only, from_stdin) = match launch` match, add:

```rust
        cli::Launch::Scratch => (Vec::new(), false, false),
```

Replace the `base` and `targets` definitions with:

```rust
    let base = scratch_dir
        .clone()
        .or_else(|| dir_root.clone())
        .unwrap_or_else(|| launch_dir.clone());
    // Open every document first so file errors win over the terminal check.
    let targets: Vec<Option<std::path::PathBuf>> = if let Some(dir) = &scratch_dir {
        let note = notes::initial_note(dir, &config.files.ignore);
        vec![Some(note.strip_prefix(dir).map_or(note.clone(), Path::to_path_buf))]
    } else if dir_root.is_some() || paths.is_empty() {
        vec![None]
    } else {
        paths.into_iter().map(Some).collect()
    };
```

(add `path::Path` to the `std` imports at the top of `main.rs`).

Replace the `app.set_root(…)` call with:

```rust
    app.set_root(scratch_dir.clone().or_else(|| dir_root.clone()).unwrap_or_else(|| {
        launch_dir.canonicalize().unwrap_or(launch_dir)
    }));
    if scratch_dir.is_some() {
        app.enable_autosave();
    }
```

Remove the `#[cfg_attr(not(test), allow(dead_code))]` from `enable_autosave` if Task 4 added it.

- [ ] **Step 10: Run all tests and clippy**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 11: Smoke-test the launch in a throwaway data folder**

Run: `XDG_DATA_HOME="$(mktemp -d)" rtk cargo run -- -s`
Expected: the editor opens `scratch.md` with `Scratch · autosave` in the footer. Type a word, wait a second, then quit with `Ctrl+Q` (no prompt). Check that `"$XDG_DATA_HOME"/mdedit/notes/scratch.md` holds the word and that the `notes` folder mode is `drwx------`.

- [ ] **Step 12: Commit**

```bash
rtk git add src/notes.rs src/cli.rs src/config.rs src/main.rs src/app.rs
rtk git commit -m "feat: mdedit --scratch opens an autosaving notes folder

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 6: Docs, help, 4.0.0 and manual verification

**Files:**
- Modify: `src/ui.rs` (`HELP`)
- Modify: `src/cli.rs` (`USAGE` key summary line)
- Modify: `README.md`
- Modify: `Cargo.toml`, `Cargo.lock` (version)

**Interfaces:**
- Consumes: everything from Tasks 1–5.
- Produces: user-facing docs that match the shipped behaviour.

- [ ] **Step 1: Update `HELP`** in `src/ui.rs`. Insert after the `("Ctrl+↑ / Ctrl+↓", "Move the line up / down"),` row:

```rust
    ("Tab / Shift+Tab", "Indent / outdent the line or selection"),
    ("Ctrl+D x", "Tick or untick the task on this line"),
```

and change the file picker row to:

```rust
    ("F4 · Ctrl+B", "File picker (typing filters, Enter opens or creates)"),
```

- [ ] **Step 2: Update the `USAGE` key summary** in `src/cli.rs`: change `Ctrl+W/U/K edit text, Ctrl+↑/↓ move lines, Ctrl+L reload,` to `Ctrl+W/U/K edit text, Ctrl+↑/↓ move lines, Tab indent, Ctrl+L reload,`.

- [ ] **Step 3: Update `README.md`**

- In **Features**, add:
  - `- **Scratch notes.** \`mdedit -s\` opens a private notes folder (\`~/.local/share/mdedit/notes\` by default) on your most recent note. Notes save by themselves a second after you stop typing, and before you switch notes or quit.`
  - Append to the file picker bullet: `Type a name that doesn't exist and press Enter on \`+ Create <name>\` to start a new note; it's written on first save.`
  - Append to the task checkboxes bullet: `In the editor, \`Ctrl+D x\` ticks the task on the cursor's line.`
  - Append to the Markdown-aware Enter bullet: `\`Tab\` and \`Shift+Tab\` indent and outdent the line, or every selected line, by two spaces.`
- In **Usage**, add `mdedit -s                # scratch notes folder with autosave` after the `mdedit docs` line.
- In **Keys**, add rows `| Indent / outdent line or selection | \`Tab\` / \`Shift+Tab\` |` and `| Tick the task on the cursor's line | \`Ctrl+D x\` |`.
- In **Configuration**, add to the TOML block:

```toml
[scratch]
notes_dir = "~/notes"              # where mdedit -s keeps notes
```

- In **Known limits**, add: `- \`Tab\` always indents the whole line; it no longer inserts spaces in the middle of a line.` and `- Autosave runs only in \`--scratch\` sessions.`
- In the **Development** table, add `| \`src/notes.rs\` | Scratch notes folder and the first note to open |`.
- Remove the `Undoing a task toggle takes two Ctrl+Z presses.` limit if Task 2's one-undo-step assertion passed (it does with the v3 undo grouping).

- [ ] **Step 4: Bump the version** in `Cargo.toml` to `version = "4.0.0"`, then run `rtk cargo build` so `Cargo.lock` updates.

- [ ] **Step 5: Run all tests and clippy**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 6: Commit**

```bash
rtk git add src/ui.rs src/cli.rs README.md Cargo.toml Cargo.lock
rtk git commit -m "chore: release mdedit 4.0.0

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

- [ ] **Step 7: Manual checklist** on macOS Terminal and iTerm2 (record results in the PR description):

  - `Tab`/`Shift+Tab` on a list item, a plain line, a multi-line selection; one `Ctrl+Z` each. `Shift+Tab` arrives as `BackTab` in both terminals.
  - `Tab` inside the find prompt still cycles fields; `Tab` in the Navigator still switches tabs.
  - `Ctrl+D x` on `- [ ]`, `- [x]`, a plain line; a clean file saves at once.
  - `Ctrl+B`, type `ideas/new`, `Enter`: new buffer, `ideas/` exists, file written on `Ctrl+S`. `../x` is refused. `--view` shows no create row.
  - `mdedit -s` with an empty data folder, then again with notes: opens the newest. Autosave after a pause, on `Ctrl+B` switch and on `Ctrl+Q`. Edit the note from another shell while it has unsaved edits: the badge shows and autosave stops until `Ctrl+L`.
  - No regressions: Save As, crash recovery (`kill -9` then reopen), task ticks from the Navigator, bracketed paste.

- [ ] **Step 8: Tag** only after the checklist passes and the user approves: `rtk git tag v4.0.0`.
