# mdedit v3 Editing Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Land the in-progress fast-edit keys, then add literal find & replace and selection-aware inline Markdown formatting, producing mdedit 3.0.0.

**Architecture:** Keep v2's shape — one synchronous event loop, `App` owning editor state, `ui.rs` drawing, `document.rs` owning disk writes. A new pure `src/editing.rs` owns every text rule (match finding, replace planning, format wrap/unwrap, heading cycling); `App::apply_edit(Edit)` is the single translator to `TextArea` operations, and an `EditGroup` makes each command one undo step. No new dependencies.

**Tech Stack:** Rust 2024 (MSRV 1.88), Ratatui 0.30, `ratatui-textarea` 0.9.4, `tui-markdown` 0.3, `regex` 1 (already used in `src/app.rs`), `rtk` command proxy. Tests use the existing `T` fixture harnesses in `src/app.rs` and `src/ui.rs`.

**Spec:** [2026-11-30-mdedit-v3-editing-design.md](../specs/2026-11-30-mdedit-v3-editing-design.md). Where the plan and spec differ in a low-level detail (a helper name, an extra function argument), the plan wins; behaviour and acceptance criteria are the spec's.

**Scope check:** The three feature groups share `src/editing.rs` and `App::apply_edit`, so they are not independent subsystems. One plan produces working, testable software at each task boundary. Each task leaves `rtk cargo test` and `rtk cargo clippy --all-targets -- -D warnings` green.

---

## Before you start

- Work on a branch: `rtk git switch -c v3`.
- Baseline: `rtk cargo test` must pass (63 tests) before Task 1.
- The working tree currently has uncommitted "fast edit keys" work in `README.md`, `src/app.rs` and `src/ui.rs`. Task 1 finishes and commits it. Do not discard or overwrite it.
- The macOS Terminal/iTerm2 manual checks in Task 1 Step 8 need a real terminal; everything else is automated.

## Global constraints

- Prefix every shell command with `rtk`.
- Only key chords macOS Terminal and iTerm2 send without extra configuration. No reliance on Option-as-Meta, `Cmd` or the kitty protocol. Never bind `Ctrl+H`, `Ctrl+I`, `Ctrl+J`, `Ctrl+M`. Every F-key action keeps a `Ctrl` alias.
- `--view` stays strictly read-only. Read-only refusals use the status `Read-only — open without --view to edit`.
- Cross-module items are `pub(crate)`. No `unwrap()` outside tests except on invariants established in the same function.
- Keep v1/v2 behaviour and tests green. No new dependencies, no mouse support.
- Every task runs `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings` before its commit.
- Each task updates `HELP` in `src/ui.rs` for the keys it adds. Tasks 1 and 2 update `USAGE` in `src/cli.rs`; Task 4 re-checks both. v3 adds no CLI flags.

## Key map additions (all canonical `Ctrl` chords)

| Action | Key |
| --- | --- |
| Delete previous / next word | `Ctrl+W` / `Ctrl+Delete` |
| Delete to line start / end | `Ctrl+U` / `Ctrl+K` |
| Move line up / down | `Ctrl+↑` / `Ctrl+↓` |
| Word / line jumps | `Ctrl+←` `Ctrl+→` / `Ctrl+A` `Ctrl+E` |
| Find & Replace prompt | `Ctrl+F` (edit and `--view`) |
| Prompt: switch field / toggle case / next / previous | `Tab` `Shift+Tab` / `Space` / `Enter` / `Shift+Enter` |
| Prompt: replace current / replace all | `Ctrl+R` / `Ctrl+Shift+R` (edit sessions only) |
| Editing command prefix | `Ctrl+D` |
| Bold / italic / code / strikethrough / link | `Ctrl+D b` `i` `c` `s` `l` |
| Heading promote / demote | `Ctrl+D h` / `Ctrl+D H` |

## File map

| Path | Status | Responsibility |
| --- | --- | --- |
| `src/editing.rs` | new | Pure text rules: `Position`, `Selection`, `Match`, `Edit`, `Format`, offsets, `word_at`, `find_matches`, `replace_all_edit`, `format_edit`, `heading_edit`. |
| `src/app.rs` | modify | Fast-edit keys, `EditGroup` and `apply_edit`, `Ctrl+D` prefix, Find/Replace prompt state and commands, read-only refusals. |
| `src/ui.rs` | modify | Two-field prompt with match count and case toggle, `HELP` rows. |
| `src/main.rs` | modify | `mod editing;`. |
| `src/cli.rs` | modify | `USAGE` Keys line. |
| `README.md` | modify | Keys, features, known limits, spec/plan links. |
| `Cargo.toml`, `Cargo.lock` | modify | `3.0.0` bump. |
| All other modules | unchanged | No CLI, save, preview, Navigator, recovery or picker changes. |

---

### Task 1: Land the fast-edit keys (V3-01)

**Files:**
- Modify: `src/app.rs` (`handle_source_key`, `delete_to_line_start`, `move_line`, and the `fast_edit_keys` tests)
- Modify: `src/ui.rs:30-71` (`HELP`), `src/cli.rs:17-19` (`USAGE`), `README.md:69-95` (Keys table)
- Commit: `README.md`, `src/app.rs`, `src/ui.rs`, `src/cli.rs`

The uncommitted work already implements these commands behind `Opt`/`Cmd` chords. This task keeps those chords as **optional secondary aliases only** and makes the documented, canonical chords plain `Ctrl` keys. No new modules. This task also includes the code-review fixes: `move_line` becomes a single two-row replacement (preserving blank lines and trailing newlines) and delete chords consume an active selection instead of discarding it. Multi-step undo for a line move is grouped in Task 2.

- [ ] **Step 1: Note the baseline**

Run: `rtk cargo test`
Expected: 63 tests pass (the uncommitted `fast_edit_keys` test is among them).

- [ ] **Step 2: Replace `handle_source_key`, `delete_to_line_start` and `move_line` in `src/app.rs` with the canonical versions**

```rust
    fn handle_source_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let sup = key.modifiers.contains(KeyModifiers::SUPER);
        if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            self.markdown_enter();
            return;
        }
        match key.code {
            // Canonical Ctrl+U and Ctrl+K; secondary Cmd aliases pending manual verification.
            KeyCode::Char('u') if ctrl && !alt => self.delete_to_line_start(),
            KeyCode::Backspace if sup => self.delete_to_line_start(),
            KeyCode::Char('k') if ctrl && !alt => {
                self.editor.delete_line_by_end();
            }
            KeyCode::Delete if sup => {
                self.editor.delete_line_by_end();
            }
            // Ctrl+W (and optional Opt/Cmd+Backspace aliases): previous word.
            KeyCode::Char('w') if ctrl && !alt => {
                self.editor.delete_word();
            }
            KeyCode::Backspace if alt || ctrl => {
                self.editor.delete_word();
            }
            // Ctrl+Delete (and optional Opt+Delete alias): next word.
            KeyCode::Delete if alt || ctrl => {
                self.editor.delete_next_word();
            }
            // Optional Cmd+arrow aliases, pending manual verification; Ctrl+arrows and
            // Ctrl+A/E are the canonical jumps.
            KeyCode::Left if sup => self.editor.move_cursor(CursorMove::Head),
            KeyCode::Right if sup => self.editor.move_cursor(CursorMove::End),
            KeyCode::Up if sup => self.editor.move_cursor(CursorMove::Top),
            KeyCode::Down if sup => self.editor.move_cursor(CursorMove::Bottom),
            KeyCode::Up if alt || ctrl => self.move_line(true),
            KeyCode::Down if alt || ctrl => self.move_line(false),
            _ => {
                self.editor.input(key);
            }
        }
    }

    fn delete_to_line_start(&mut self) {
        self.editor.delete_line_by_head();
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
```

`TextArea::input` returns `bool`, so the default arm uses a block to keep the match's type `()`. `Ctrl+A`, `Ctrl+E`, `Ctrl+←` and `Ctrl+→` reach `self.editor.input(key)` in the default arm and map to the textarea's line-start, line-end and word-jump bindings. **No delete arm calls `cancel_selection()`**: each widget delete method begins with `delete_selection(false)`, so an active selection is consumed instead of silently discarded. `move_line` legitimately cancels the selection because it operates on rows. These bodies replace the WIP versions (the old `move_line` chained `delete_line_by_end()`/`delete_char()`, which joined and dropped blank lines, and the old delete arms discarded selections).

- [ ] **Step 3: Replace the `fast_edit_keys` test and add the regression test in `src/app.rs`**

```rust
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
```

The `kill` fixture is deliberately not named `k`, because `k()` is the test module's key-helper function; shadowing it would break `send(k(KeyCode::Home))`. The second test is the regression gate for the review findings: blank lines, trailing newlines and selection consumption.

- [ ] **Step 4: Run the test**

Run: `rtk cargo test app::tests::fast_edit`
Expected: PASS.

- [ ] **Step 5: Replace the four uncommitted `HELP` rows in `src/ui.rs` (lines 38-42)**

```rust
    ("Ctrl+W / Ctrl+Delete", "Delete previous / next word"),
    ("Ctrl+U / Ctrl+K", "Delete to line start / end"),
    ("Ctrl+↑ / Ctrl+↓", "Move the line up / down"),
    ("Ctrl+A / Ctrl+E · Ctrl+← →", "Line start/end · word jumps"),
```

- [ ] **Step 6: Replace the four uncommitted rows in the README Keys table**

```markdown
| Delete previous / next word | `Ctrl+W` / `Ctrl+Delete` |
| Delete to line start / end | `Ctrl+U` / `Ctrl+K` |
| Move line up / down | `Ctrl+↑` / `Ctrl+↓` |
| Word / line jumps | `Ctrl+←` `Ctrl+→` · `Ctrl+A` / `Ctrl+E` |
```

Replace the whole README "Mac-friendly keys" bullet with exactly this one bullet (the old "Every F-key action also has a `Ctrl` alias" claim is intentionally dropped; the new sentence is appended to the same bullet, not a new bullet):

```markdown
- **Mac-friendly keys.** Copy and cut go to the macOS clipboard, and multiline paste with `Cmd+V` works. Editing keys use plain `Ctrl` chords that need no terminal configuration; `Opt`/`Cmd` variants are optional accents where a terminal sends them.
```

Replace the `Keys:` block in `src/cli.rs` (lines 17-19) with:

```rust
Keys: Ctrl+S save, F2/Ctrl+O save as, F3/Ctrl+P layout, F6/Ctrl+T focus,
      Ctrl+N navigate, Ctrl+B files, Ctrl+F find, Ctrl+W/U/K edit text,
      Ctrl+↑/↓ move lines, Ctrl+L reload, Ctrl+Q quit, Ctrl+G help.
```

- [ ] **Step 7: Verify everything**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: all tests pass, no warnings.

- [ ] **Step 8: Manually verify the chords (macOS Terminal and iTerm2)**

Run: `rtk cargo run -- dev` and check each of `Ctrl+W`, `Ctrl+Delete`, `Ctrl+U`, `Ctrl+K`, `Ctrl+↑`, `Ctrl+↓`, `Ctrl+←`, `Ctrl+→`, `Ctrl+A`, `Ctrl+E` does what the table says. Record which `Opt`/`Cmd` aliases (if any) are delivered by each terminal in `README.md` under "Configuration" as a short note; remove any alias that fails on both terminals. Also verify `Cmd+V` paste, bracketed paste and terminal restoration still work.

- [ ] **Step 9: Commit**

```bash
rtk git add README.md src/app.rs src/ui.rs src/cli.rs
rtk git commit -m "feat: fast edit keys with plain Ctrl chords"
```

---

### Task 2: Pure replacement model + the Find/Replace prompt (V3-02)

**Files:**
- Create: `src/editing.rs` (foundation: types, offsets, `word_at`, `find_matches`, `replace_all_edit`)
- Modify: `src/main.rs:1-13` (`mod editing;`)
- Modify: `src/app.rs` (Prompt::Find state, `EditGroup`, `apply_edit`, Ctrl+Z/Y, find/replace commands, paste and prompt routing, viewer Ctrl+F)
- Modify: `src/ui.rs:22-28` (imports), `src/ui.rs:429` (`draw_prompt` call), `src/ui.rs:611-640` (Find arm), `src/ui.rs:30-71` (`HELP`)
- Modify: `src/cli.rs:17-19` (`USAGE` Keys line)

`ratatui-textarea` 0.9.4 is already confirmed to expose `start_selection`, `selection_range`, `set_search_pattern`, `search_forward`, `search_back`, `insert_str`, `move_cursor`, `undo` and `redo`. Replacing a selection pushes **two** history entries (delete + insert), so `apply_edit` records an `EditGroup` and `Ctrl+Z`/`Ctrl+Y` consume the group in one step.

- [ ] **Step 1: Write the failing foundation tests** — create `src/editing.rs` with only its test module, and add `mod editing;` to `src/main.rs`.

```rust
//! Pure text rules for v3 editing commands. No terminal or widget types here.

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.split('\n').map(String::from).collect()
    }

    #[test]
    fn offsets_round_trip_with_unicode() {
        let l = lines("é🐱\nsecond");
        let off = to_offset(&l, Position::new(0, 2));
        assert_eq!(off, "é🐱".len());
        assert_eq!(from_offset(&l.join("\n"), off), Position::new(0, 2));
        assert_eq!(from_offset(&l.join("\n"), off + 1), Position::new(1, 0));
        assert!(at_or_before(Position::new(0, 1), Position::new(1, 0)));
        assert!(!at_or_before(Position::new(1, 2), Position::new(1, 1)));
    }

    #[test]
    fn finds_literal_matches() {
        let src = "foo\nBAR bar\nbar";
        assert!(find_matches(src, "", false).is_empty());
        let m = find_matches(src, "bar", false);
        assert_eq!(m.len(), 3);
        assert_eq!((m[0].start.row, m[0].start.col), (1, 0));
        assert_eq!((m[1].start.row, m[1].start.col), (1, 4));
        assert_eq!((m[2].start.row, m[2].start.col), (2, 0));
        assert_eq!(find_matches(src, "bar", true).len(), 2);
        assert_eq!(find_matches("é é", "é", false).len(), 2);
    }

    #[test]
    fn replaces_all_literally() {
        let src = "aXbXc";
        assert_eq!(replace_all_edit(src, "X", "?", false).unwrap().text, "a?b?c");
        assert!(replace_all_edit(src, "z", "?", false).is_none());
        assert_eq!(replace_all_edit("x", "x", "", false).unwrap().text, "");
        assert_eq!(
            replace_all_edit("x", "x", "$0", false).unwrap().text,
            "$0",
            "replacement is literal, not a capture expansion"
        );
    }

    #[test]
    fn finds_word_under_cursor() {
        let l = lines("one two-three");
        assert_eq!(
            word_at(&l, Position::new(0, 5)),
            Some(Selection { start: Position::new(0, 4), end: Position::new(0, 7) })
        );
        assert_eq!(
            word_at(&l, Position::new(0, 3)),
            Some(Selection { start: Position::new(0, 0), end: Position::new(0, 3) }),
            "a cursor just after a word still formats that word"
        );
        assert_eq!(
            word_at(&l, Position::new(0, 7)),
            Some(Selection { start: Position::new(0, 4), end: Position::new(0, 7) })
        );
        assert_eq!(word_at(&lines("  "), Position::new(0, 1)), None);
    }
}
```

- [ ] **Step 2: Run them and confirm they fail to compile**

Run: `rtk cargo test editing::`
Expected: FAIL with `cannot find type Position` and friends.

- [ ] **Step 3: Implement the foundation above the test module in `src/editing.rs`**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Position {
    pub(crate) row: usize,
    pub(crate) col: usize,
}

impl Position {
    pub(crate) fn new(row: usize, col: usize) -> Self {
        Self { row, col }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) start: Position,
    pub(crate) end: Position,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Match {
    pub(crate) start: Position,
    pub(crate) end: Position,
}

/// One replacement. `start..end` become `text`; `cursor` and `selection`
/// are char positions in the buffer *after* the replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pub(crate) start: Position,
    pub(crate) end: Position,
    pub(crate) text: String,
    pub(crate) cursor: Position,
    pub(crate) selection: Option<Selection>,
}

fn byte_col(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map_or(line.len(), |(i, _)| i)
}

/// Byte offset of a char position in `lines.join("\n")`.
pub(crate) fn to_offset(lines: &[String], p: Position) -> usize {
    let mut off = 0;
    for (i, line) in lines.iter().enumerate() {
        if i == p.row {
            return off + byte_col(line, p.col);
        }
        off += line.len() + 1;
    }
    off
}

/// Char position of a byte offset in `source`.
pub(crate) fn from_offset(source: &str, off: usize) -> Position {
    let prefix = &source[..off.min(source.len())];
    let row = prefix.matches('\n').count();
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    Position::new(row, prefix[line_start..].chars().count())
}

pub(crate) fn at_or_before(a: Position, b: Position) -> bool {
    (a.row, a.col) <= (b.row, b.col)
}

fn matcher(query: &str, case_sensitive: bool) -> Option<regex::Regex> {
    regex::RegexBuilder::new(&regex::escape(query))
        .case_insensitive(!case_sensitive)
        .build()
        .ok()
}

/// Literal, non-overlapping, non-empty matches in source order.
pub(crate) fn find_matches(source: &str, query: &str, case_sensitive: bool) -> Vec<Match> {
    if query.is_empty() {
        return Vec::new();
    }
    let Some(re) = matcher(query, case_sensitive) else {
        return Vec::new();
    };
    re.find_iter(source)
        .map(|m| Match {
            start: from_offset(source, m.start()),
            end: from_offset(source, m.end()),
        })
        .collect()
}

/// Replace every literal match, with no capture expansion. `None` means no match.
pub(crate) fn replace_all_edit(
    source: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
) -> Option<Edit> {
    if find_matches(source, query, case_sensitive).is_empty() {
        return None;
    }
    let text = matcher(query, case_sensitive)?
        .replace_all(source, regex::NoExpand(replacement))
        .into_owned();
    Some(Edit {
        start: Position::new(0, 0),
        end: from_offset(source, source.len()),
        text,
        cursor: Position::new(0, 0),
        selection: None,
    })
}

/// The word containing `cursor`, in char positions, or `None` on whitespace/punctuation.
pub(crate) fn word_at(lines: &[String], cursor: Position) -> Option<Selection> {
    let line = lines.get(cursor.row)?;
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let col = cursor.col.min(chars.len().saturating_sub(1));
    let i = if is_word(chars[col]) {
        col
    } else if col > 0 && is_word(chars[col - 1]) {
        col - 1
    } else {
        return None;
    };
    let mut start = i;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = i + 1;
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    Some(Selection {
        start: Position::new(cursor.row, start),
        end: Position::new(cursor.row, end),
    })
}
```

`word_at` is used by Task 3 and by the tests, but not yet by the binary, so mark it `#[allow(dead_code)]` (with a short comment that Task 3 will use it) to keep `clippy -D warnings` green. Do **not** add `#[cfg(test)]` — Task 3 needs it compiled.

- [ ] **Step 4: Run the foundation tests**

Run: `rtk cargo test editing::`
Expected: PASS (4 tests).

- [ ] **Step 5: Wire the prompt state into `src/app.rs`.** Add `use crate::editing;` near the other `use crate::{...}` imports. Add this enum just above `Prompt`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindField {
    Query,
    Replacement,
    Case,
}
```

Replace `Prompt::Find { field: LineField }` (line 163) with:

```rust
    Find {
        query: LineField,
        replacement: LineField,
        focus: FindField,
        case_sensitive: bool,
    },
```

Add these fields to `App` (after `last_query: String,`):

```rust
    /// Per-edit undo stack: every user-visible edit (v3 command, fast-edit key,
    /// typing, paste, Enter, cut, task toggle) pushes one entry. `Vec` so
    /// consecutive edits survive (the previous single `Option` only kept the
    /// most recent edit and tore the document on multi-edit undo).
    edit_groups: Vec<EditGroup>,
    /// Per-edit redo stack, parallel to `edit_groups`.
    edit_redos: Vec<EditGroup>,
```

Define `EditGroup` just above `struct Parked` (it is needed by both `Parked` and `App`):

```rust
struct EditGroup {
    before: String,
    after: String,
}
```

Initialize both as `Vec::new()` in `App::new`. `Parked` (in `src/app.rs`) also gains `edit_groups: Vec<EditGroup>` and `edit_redos: Vec<EditGroup>` fields (empty for freshly added buffers); `swap_active` swaps them alongside the editor so undo history follows the buffer. The `pending_prefix` field and `Ctrl+D` routing arrive in Task 3.

Clear `edit_groups`/`edit_redos` whenever the editor is rebuilt (see Step 6 `reload_from_disk`, `restore_draft`, recovery Restore and `pump_stdin`).

- [ ] **Step 6: Add `apply_edit`, undo grouping and find/replace commands to `src/app.rs`** (place near `find`, around line 1180). **Delete** the existing `fn find` wrapper — Step 9 rewires the prompt to `find_with`, so it has no remaining callers — and add:

```rust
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

    /// Record one user-visible edit. `Vec` stacks so consecutive edits (and the
    /// per-primitive history entries a single edit may push) are each one undo
    /// step; `clear()` on the redo stack implements the standard "new edit
    /// invalidates redo" rule. No-op edits (source unchanged) push nothing.
    fn record_group(&mut self, before: String) {
        let after = self.source();
        if after != before {
            self.edit_groups.push(EditGroup { before, after });
            self.edit_redos.clear();
        }
    }

    /// One user-visible undo step: pop the most recent edit and walk the widget's
    /// history back to its `before` source. A stale top (source no longer matches
    /// `after`, e.g. after an ungrouped edit) degrades to a single raw undo.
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

    /// One user-visible redo step, symmetric to `undo_edit`.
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
        self.set_status(format!("Replaced {n} matches"), false);
    }
```

Add one helper near `ctrl_char`:

```rust
fn ctrl_letter(key: &KeyEvent, c: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char(x) if x.eq_ignore_ascii_case(&c))
}
```

- [ ] **Step 7: Change key bindings in `src/app.rs`.** Leave `handle_key` unchanged in this task.

Replace `handle_source_key` (the Task 1 version) with this grouped version, so each fast-edit command is one undo step through `record_group`:

```rust
    fn handle_source_key(&mut self, key: KeyEvent) {
        let before = self.source();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let sup = key.modifiers.contains(KeyModifiers::SUPER);
        if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            self.markdown_enter();
            self.record_group(before);
            return;
        }
        match key.code {
            KeyCode::Char('u') if ctrl && !alt => {
                self.delete_to_line_start();
            }
            KeyCode::Backspace if sup => {
                self.delete_to_line_start();
            }
            KeyCode::Char('k') if ctrl && !alt => {
                self.editor.delete_line_by_end();
            }
            KeyCode::Delete if sup => {
                self.editor.delete_line_by_end();
            }
            KeyCode::Char('w') if ctrl && !alt => {
                self.editor.delete_word();
            }
            KeyCode::Backspace if alt || ctrl => {
                self.editor.delete_word();
            }
            KeyCode::Delete if alt || ctrl => {
                self.editor.delete_next_word();
            }
            KeyCode::Left if sup => {
                self.editor.move_cursor(CursorMove::Head);
            }
            KeyCode::Right if sup => {
                self.editor.move_cursor(CursorMove::End);
            }
            KeyCode::Up if sup => {
                self.editor.move_cursor(CursorMove::Top);
            }
            KeyCode::Down if sup => {
                self.editor.move_cursor(CursorMove::Bottom);
            }
            KeyCode::Up if alt || ctrl => {
                self.move_line(true);
            }
            KeyCode::Down if alt || ctrl => {
                self.move_line(false);
            }
            _ => {
                self.editor.input(key);
            }
        }
        self.record_group(before);
    }
```

In `handle_shortcut`, change the `ctrl_char(key, 'f')` arm to `} else if ctrl_char(key, 'f') { self.open_find();`, and replace `self.editor.undo();` in the `ctrl_char(key, 'z')` arm with `self.undo_edit();` and `self.editor.redo();` in the `ctrl_char(key, 'y')` arm with `self.redo_edit();`. Do **not** add a `Ctrl+D` arm yet; that arrives in Task 3.

In `handle_viewer_key` add, before the scroll fallback:

```rust
        } else if ctrl_char(&key, 'f') {
            self.open_find();
```

- [ ] **Step 7b: Instrument the remaining mutation sites in `src/app.rs`.** (These keep the undo stack honest so consecutive edits do not tear the document.)
  - In `copy_selection`, capture `let before = self.source();` at the top; when `cut`, call `self.editor.cut()` then `self.record_group(before)` (copy is a no-op for source, so `record_group` does nothing there).
  - In `toggle_task`, capture `before` before the edit and call `self.record_group(before)` after restoring the cursor and before the optional save.
  - In `reload_from_disk`, `restore_draft`, the `ConfirmKind::Recover` Restore branch, and `pump_stdin`, clear `edit_groups` and `edit_redos` right after `self.editor = build_editor(...)` (the editor's history is reset, so the stacks must be too).
  - In `swap_active`, swap `edit_groups` and `edit_redos` alongside the editor, so undo history follows the buffer. `Parked` gains `edit_groups: Vec<EditGroup>` and `edit_redos: Vec<EditGroup>` fields (empty for freshly added buffers); `add_buffer` initializes them.

- [ ] **Step 7c: Minor correctness fixes in `src/app.rs` and `src/editing.rs`.**
  - `replace_all` status: `self.set_status(format!("Replaced {} match{}", n, if n == 1 { "" } else { "es" }), false);`.
  - `ctrl_letter`: require `!key.modifiers.contains(KeyModifiers::ALT) && !key.modifiers.contains(KeyModifiers::SUPER)`.
  - Space-on-Case branch: `key.code == KeyCode::Char(' ') && key.modifiers.is_empty() && focus == FindField::Case`.
  - `from_offset` in `src/editing.rs`: clamp `off` to the nearest char boundary at or below `off` before slicing.

- [ ] **Step 8: Replace `handle_paste`'s Find arm in `src/app.rs`**

```rust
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
                let before = self.source();
                self.editor.insert_str(text);
                self.record_group(before);
            }
            None => {}
        }
    }
```

- [ ] **Step 9: Replace the `Prompt::Find` arm in `handle_prompt_key` (lines 1095-1106)**

```rust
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
                } else if key.code == KeyCode::Char(' ') && focus == FindField::Case {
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
```

Also update the remaining `Prompt::Find` mentions elsewhere in `src/app.rs` (search `Prompt::Find`) — after Steps 5-9 the only ones left are the enum and the two arms above.

The `Ctrl+Z`/`Ctrl+Y` branches are required because `handle_key` routes every key to the open prompt first, so `handle_shortcut` never sees undo/redo while Find is open. The six Tab/BackTab arms are exhaustive (`handle_prompt_key` only reaches them for `Tab`/`BackTab`), so no `_ => focus` fallback arm is needed — clippy rejects it as unreachable.

- [ ] **Step 10: Draw the two-field prompt in `src/ui.rs`.** In the `use crate::{...}` block (lines 22-28), add `FindField` to the inner `app::{...}` list and add `editing,` as a top-level item. Change line 429 to:

```rust
        Some(prompt) => draw_prompt(frame, prompt, &app.source(), preview.home.as_deref()),
```

Change `draw_prompt`'s signature to:

```rust
fn draw_prompt(
    frame: &mut Frame<'_>,
    prompt: &Prompt,
    source: &str,
    home: Option<&Path>,
) {
```

Replace the `Prompt::Find { field }` arm (lines 632-640) with:

```rust
        Prompt::Find { query, replacement, focus, case_sensitive } => {
            let count = editing::find_matches(source, &query.text, *case_sensitive).len();
            let case_color = if *focus == FindField::Case {
                Color::Cyan
            } else {
                Color::DarkGray
            };
            let cursor = match *focus {
                FindField::Query => Some(("Find    ", query, 0)),
                FindField::Replacement => Some(("Replace ", replacement, 1)),
                FindField::Case => None,
            };
            (
                "Find & Replace",
                vec![
                    field_line("Find    ", query),
                    field_line("Replace ", replacement),
                    Line::from(vec![
                        Span::raw("Match case ").fg(Color::DarkGray),
                        Span::raw(if *case_sensitive { "[x] on" } else { "[ ] off" })
                            .fg(case_color),
                        Span::raw(format!("   {count} matches")).fg(Color::DarkGray),
                    ]),
                    Line::default(),
                    Line::from(
                        "Enter next · Shift+Enter previous · Ctrl+R replace · Ctrl+Shift+R all",
                    )
                    .fg(Color::DarkGray),
                    Line::from("Tab switch field · Space toggles case · Esc close")
                        .fg(Color::DarkGray),
                ],
                cursor,
            )
        }
```

The `PromptView` tuple's third element is `Option<(&'a str, &'a LineField, u16)>`; `0` and `1` are `u16` row offsets inferred from that type. If the compiler needs help, annotate: `let cursor: Option<(&str, &LineField, u16)> = match focus { ... };`.

Replace the existing `Ctrl+F` `HELP` row with the first line below, and add the second line (one `Ctrl+F` row only — do not create a duplicate):

```rust
    ("Ctrl+F", "Find & Replace (Tab switches field)"),
    ("Ctrl+R / Ctrl+Shift+R", "Replace current / replace all"),
```

- [ ] **Step 11: Update `USAGE` in `src/cli.rs`** — replace the Keys block (lines 17-19) with:

```rust
Keys: Ctrl+S save, F2/Ctrl+O save as, F3/Ctrl+P layout, F6/Ctrl+T focus,
      Ctrl+N navigate, Ctrl+B files, Ctrl+F find/replace, Ctrl+D format,
      Ctrl+W/U/K edit text, Ctrl+↑/↓ move lines, Ctrl+L reload,
      Ctrl+Q quit, Ctrl+G help.
```

- [ ] **Step 12: Write the failing app tests** — append to `src/app.rs` `mod tests`:

```rust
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
        assert_eq!(t.status(), "Replaced 1 matches");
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
```

- [ ] **Step 13: Write the failing UI rendering test** — append to `src/ui.rs` `mod tests`:

```rust
    #[test]
    fn draws_find_replace_prompt() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false, None, 120, 20);
        t.send(Event::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)));
        t.send(Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)));
        let buf = t.draw().clone();
        assert!(find(&buf, 0..120, "Find & Replace").is_some(), "{}", screen(&buf));
        assert!(find(&buf, 0..120, "Replace").is_some(), "{}", screen(&buf));
        assert!(find(&buf, 0..120, "Match case").is_some(), "{}", screen(&buf));
        Ok(())
    }
```

- [ ] **Step 14: Run all tests and clippy**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: 75 tests pass (64 baseline + 4 editing foundation + 6 app + 1 ui), including the existing `find_moves_cursor` (the `Ctrl+F`/`Ctrl+U`/`Esc` prompt path is unchanged). Fix any compile error before continuing.

- [ ] **Step 15: Commit**

```bash
rtk git add Cargo.lock src/editing.rs src/main.rs src/app.rs src/ui.rs src/cli.rs
rtk git commit -m "feat: literal find & replace with undo-safe edits"
```

---

### Task 3: Inline formatting and heading commands (V3-03)

**Files:**
- Modify: `src/editing.rs` (append `Format`, `delimiters`, `link_span`, `unwrap_link`, `format_edit`, `heading_edit` and their tests)
- Modify: `src/app.rs` (`pending_prefix` field, prefix routing, `handle_editing_key`, `apply_format`, `apply_heading`)
- Modify: `src/ui.rs:30-71` (`HELP`)
- Modify: `README.md` (Features, Keys)
- Modify: `src/cli.rs:17-19` (no new flags; leave the Keys line from Task 2)

- [ ] **Step 1: Write the failing tests** — append to `src/editing.rs`'s `mod tests`:

```rust
    #[test]
    fn wraps_and_unwraps_a_selection() {
        let l = lines("hello world");
        let sel = Selection { start: Position::new(0, 0), end: Position::new(0, 5) };
        let e = format_edit(&l, Some(sel), Position::new(0, 0), Format::Bold).unwrap();
        assert_eq!(e.text, "**hello**");
        let new_source = format!("{}{}{}", "", e.text, &l.join("\n")[5..]);
        let l2 = lines(&new_source);
        let inner = Selection { start: Position::new(0, 2), end: Position::new(0, 7) };
        let e2 = format_edit(&l2, Some(inner), Position::new(0, 2), Format::Bold).unwrap();
        assert_eq!(e2.text, "hello");
    }

    #[test]
    fn wraps_word_and_inserts_empty_markers() {
        let l = lines("say hi");
        let e = format_edit(&l, None, Position::new(0, 5), Format::Italic).unwrap();
        assert_eq!(e.text, "*hi*");
        let empty = lines("");
        let e2 = format_edit(&empty, None, Position::new(0, 0), Format::Bold).unwrap();
        assert_eq!(e2.text, "****");
        assert_eq!((e2.cursor.row, e2.cursor.col), (0, 2));
        let e3 = format_edit(&empty, None, Position::new(0, 0), Format::Code).unwrap();
        assert_eq!(e3.text, "``");
    }

    #[test]
    fn link_cursor_and_unwrap() {
        let l = lines("see docs");
        let sel = Selection { start: Position::new(0, 4), end: Position::new(0, 8) };
        let e = format_edit(&l, Some(sel), Position::new(0, 4), Format::Link).unwrap();
        assert_eq!(e.text, "[docs]()");
        assert_eq!((e.cursor.row, e.cursor.col), (0, 7), "inside the parentheses");
        let l2 = lines("[docs](https://x.dev)");
        let e2 = format_edit(&l2, None, Position::new(0, 3), Format::Link).unwrap();
        assert_eq!(e2.text, "docs");
        let e3 = format_edit(&lines(""), None, Position::new(0, 0), Format::Link).unwrap();
        assert_eq!(e3.text, "[]()");
        assert_eq!((e3.cursor.row, e3.cursor.col), (0, 3));
    }

    #[test]
    fn heading_cycles() {
        assert_eq!(heading_edit(&lines("Title"), 0, true).unwrap().text, "# Title");
        assert_eq!(heading_edit(&lines("###### Max"), 0, true).unwrap().text, "Max");
        assert_eq!(heading_edit(&lines("## Mid"), 0, false).unwrap().text, "# Mid");
        assert!(heading_edit(&lines("Plain"), 0, false).is_none());
    }

    #[test]
    fn formatting_handles_multiline_selections() {
        let l = lines("one\ntwo");
        let sel = Selection { start: Position::new(0, 1), end: Position::new(1, 2) };
        let e = format_edit(&l, Some(sel), Position::new(0, 1), Format::Strikethrough).unwrap();
        assert_eq!(e.text, "~~ne\ntw~~");
        assert_eq!(e.start, Position::new(0, 1));
        assert_eq!(e.end, Position::new(1, 2));
    }
```

- [ ] **Step 2: Run them and confirm they fail to compile**

Run: `rtk cargo test editing::tests::wraps`
Expected: FAIL with `cannot find type Format`.

- [ ] **Step 3: Implement the formatting rules** — append above `#[cfg(test)] mod tests` in `src/editing.rs`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Bold,
    Italic,
    Code,
    Strikethrough,
    Link,
}

fn delimiters(format: Format) -> (&'static str, &'static str) {
    match format {
        Format::Bold => ("**", "**"),
        Format::Italic => ("*", "*"),
        Format::Code => ("`", "`"),
        Format::Strikethrough => ("~~", "~~"),
        Format::Link => ("[", "]()"),
    }
}

/// Byte offsets of the `[label](dest)` spanning `off`, on `off`'s line.
fn link_span(source: &str, off: usize) -> Option<(usize, usize)> {
    let line_start = source[..off].rfind('\n').map_or(0, |i| i + 1);
    let line_end = source[off..].find('\n').map_or(source.len(), |i| off + i);
    let line = &source[line_start..line_end];
    let rel = off.saturating_sub(line_start).min(line.len());
    let open = line[..rel].rfind('[')?;
    let close = line[open..].find("](").map(|i| open + i)?;
    let paren = close + 2;
    let end = line[paren..].find(')').map(|i| paren + i + 1)?;
    if rel > end {
        return None;
    }
    Some((line_start + open, line_start + end))
}

fn unwrap_link(source: &str, off: usize) -> Option<Edit> {
    let (a, b) = link_span(source, off)?;
    let close = source[a + 1..].find("](").map(|i| a + 1 + i)?;
    let label = &source[a + 1..close];
    let new_source = format!("{}{}{}", &source[..a], label, &source[b..]);
    Some(Edit {
        start: from_offset(source, a),
        end: from_offset(source, b),
        text: label.to_owned(),
        cursor: from_offset(&new_source, a + label.len()),
        selection: None,
    })
}

pub(crate) fn format_edit(
    lines: &[String],
    selection: Option<Selection>,
    cursor: Position,
    format: Format,
) -> Option<Edit> {
    let source = lines.join("\n");
    if format == Format::Link && selection.is_none() {
        if let Some(edit) = unwrap_link(&source, to_offset(lines, cursor)) {
            return Some(edit);
        }
    }
    let (start, end) = match selection {
        Some(s) if s.start != s.end => (s.start, s.end),
        _ => match word_at(lines, cursor) {
            Some(w) => (w.start, w.end),
            None => (cursor, cursor),
        },
    };
    let a = to_offset(lines, start);
    let b = to_offset(lines, end);
    let inner = &source[a..b];
    let (open, close) = delimiters(format);
    let can_unwrap = format != Format::Link
        && a >= open.len()
        && source.get(a - open.len()..a) == Some(open)
        && source.get(b..b + close.len()) == Some(close);

    let (edit_start, edit_end, text, cursor_off) = if can_unwrap {
        (
            from_offset(&source, a - open.len()),
            from_offset(&source, b + close.len()),
            inner.to_owned(),
            a - open.len() + inner.len(),
        )
    } else if format == Format::Link {
        let text = format!("[{inner}]()");
        (start, end, text, a + 1 + inner.len() + 2)
    } else {
        let text = format!("{open}{inner}{close}");
        let cursor_off = if inner.is_empty() {
            a + open.len()
        } else {
            a + open.len() + inner.len() + close.len()
        };
        (start, end, text, cursor_off)
    };

    let new_source = format!(
        "{}{}{}",
        &source[..to_offset(lines, edit_start)],
        text,
        &source[to_offset(lines, edit_end)..]
    );
    Some(Edit {
        start: edit_start,
        end: edit_end,
        text,
        cursor: from_offset(&new_source, cursor_off),
        selection: None,
    })
}

/// Promote (plain → H1 … → H6 → plain) or demote (H1 → plain; plain is a no-op).
pub(crate) fn heading_edit(lines: &[String], row: usize, promote: bool) -> Option<Edit> {
    let line = lines.get(row)?;
    let trimmed = line.trim_start_matches('#');
    let level = (line.len() - trimmed.len()).min(6);
    let next = if promote {
        if level >= 6 { 0 } else { level + 1 }
    } else if level == 0 {
        return None;
    } else {
        level - 1
    };
    let body = trimmed.trim_start_matches(' ');
    let text = if next == 0 {
        body.to_owned()
    } else {
        format!("{} {}", "#".repeat(next), body)
    };
    let start = Position::new(row, 0);
    let end = Position::new(row, line.chars().count());
    let source = lines.join("\n");
    let new_source = format!(
        "{}{}{}",
        &source[..to_offset(lines, start)],
        text,
        &source[to_offset(lines, end)..]
    );
    Some(Edit {
        start,
        end,
        text: text.clone(),
        cursor: from_offset(&new_source, to_offset(lines, start) + text.len()),
        selection: None,
    })
}
```

- [ ] **Step 4: Run the pure tests**

Run: `rtk cargo test editing::`
Expected: PASS (10 tests).

- [ ] **Step 5: Wire the `Ctrl+D` prefix in `src/app.rs`, add the real router, and add `apply_format`/`apply_heading`**

Add the field `pending_prefix: bool` to `App` (after `edit_redo`), initialized as `false` in `App::new`.

Replace `handle_key` with:

```rust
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
```

In `handle_shortcut`, add `} else if ctrl_char(key, 'd') { self.pending_prefix = true;` before the `ctrl_char(key, 'g')` arm. In `handle_viewer_key`, add this arm before the scroll fallback:

```rust
        } else if ctrl_char(&key, 'd') {
            self.set_status("Read-only — open without --view to edit", true);
```

Then add the router and the two command helpers:

```rust
    fn handle_editing_key(&mut self, key: KeyEvent) {
        self.pending_prefix = false;
        if key.code == KeyCode::Esc {
            return;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            self.set_status("Unknown editing key — Ctrl+D b/i/c/s/l/h/H", true);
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
            _ => self.set_status("Unknown editing key — Ctrl+D b/i/c/s/l/h/H", true),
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
```

- [ ] **Step 6: Add `HELP` rows in `src/ui.rs`**

```rust
    ("Ctrl+D b i c s l", "Bold · italic · code · strikethrough · link"),
    ("Ctrl+D h / Ctrl+D H", "Heading promote / demote"),
```

- [ ] **Step 7: Write the failing app tests** — append to `src/app.rs` `mod tests`:

```rust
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
```

Note: `l.app.editor.cursor()` — the field is `pub(crate) editor`, reachable from the sibling test module in the same crate.

- [ ] **Step 8: Run all tests and clippy**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings`
Expected: all tests pass, no warnings. If `formatting_word_link_and_heading_commands` disagrees on a cursor column, fix the test to the observed correct value from `editing::format_edit` and re-run.

- [ ] **Step 9: Update README**

In the Features list add two bullets:

```markdown
- **Find & replace.** A two-field prompt with next/previous, replace one or several, a match count and a case-sensitivity toggle. Every replacement is a single undo step.
- **Inline formatting.** `Ctrl+D` then a letter toggles bold, italic, inline code, strikethrough or a link around the selection (or the word under the cursor), and promotes or demotes headings.
```

In the Keys table add:

```markdown
| Find & Replace | `Ctrl+F` |
| Replace current / replace all | `Ctrl+R` / `Ctrl+Shift+R` |
| Prompt: next / previous / switch field / case toggle | `Enter` / `Shift+Enter` · `Tab` · `Space` |
| Editing prefix | `Ctrl+D` |
| Bold / italic / code / strikethrough / link | `Ctrl+D b` `i` `c` `s` `l` |
| Heading promote / demote | `Ctrl+D h` / `Ctrl+D H` |
```

- [ ] **Step 10: Commit**

```bash
rtk git add src/editing.rs src/app.rs src/ui.rs README.md
rtk git commit -m "feat: inline Markdown formatting and heading shortcuts"
```

---

### Task 4: Release 3.0.0, docs and manual verification

**Files:**
- Modify: `Cargo.toml:3`, `Cargo.lock` (`mdedit` version), `README.md` (spec/plan links, known limits)
- Modify: `src/ui.rs:30-71` (`HELP` final review), `src/cli.rs:17-19` (`USAGE` final review)

- [ ] **Step 1: Bump the version** — in `Cargo.toml` set `version = "3.0.0"`. Run `rtk cargo check` so `Cargo.lock`'s `mdedit` package entry becomes `3.0.0`.

- [ ] **Step 2: Update README docs**

Replace the "Design documents" list at the bottom with:

```markdown
Design documents:

- [v1 design specification](docs/superpowers/specs/2026-11-25-mdedit-design.md)
- [v1 implementation plan](docs/superpowers/plans/2026-11-25-mdedit-implementation.md)
- [v2.0 implementation plan](docs/superpowers/plans/2026-11-29-mdedit-v2.md)
- [v3 editing design specification](docs/superpowers/specs/2026-11-30-mdedit-v3-editing-design.md)
- [v3 editing implementation plan](docs/superpowers/plans/2026-11-30-mdedit-v3-editing.md)
```

In "Known limits", remove `Undoing a task toggle takes two Ctrl+Z presses.` and add:

```markdown
- Find & replace is literal; there is no regex mode or replace-within-selection.
- Formatting commands wrap a selection or a word; block-level formatting (quotes, fenced code, tables) is not included.
```

- [ ] **Step 3: Final review of key docs**

Check `HELP` in `src/ui.rs` and `USAGE` in `src/cli.rs` list exactly the shipped chords: `Ctrl+F`, `Ctrl+R`, `Ctrl+Shift+R`, `Ctrl+D`, `Ctrl+W`, `Ctrl+Delete`, `Ctrl+U`, `Ctrl+K`, `Ctrl+↑`, `Ctrl+↓`, `Ctrl+F` find, `Ctrl+D` format. Update any stale row.

- [ ] **Step 4: Full verification**

Run: `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings && rtk cargo run -- --version`
Expected: all tests pass, no warnings, `mdedit 3.0.0`.

- [ ] **Step 5: Manual verification checklist** (macOS Terminal **and** iTerm2)

Open `rtk cargo run -- dev` and check:

| Check | Expected |
| --- | --- |
| `Ctrl+F`, type, `Enter`, `Shift+Enter` | Two-field prompt, `N matches`, next/previous wrapping |
| `Tab`, `Space`, `Tab` | Focus cycles Find → Replace → Case; Space flips case only on the Case row |
| `Ctrl+R`, `Ctrl+Z`, `Ctrl+Y`, `Ctrl+Shift+R` | Replace one; one undo/redo step; replace all with `Replaced N matches` |
| `Ctrl+D b/i/c/s/l`, `Ctrl+D h/H` | Wrap a selection, wrap a word, insert empty markers, unwrap on second press, heading cycle |
| Every fast-edit chord from Task 1 | Works without terminal configuration; `Ctrl+Z` after a line move restores the text in one step |
| `mdedit --view dev` | `Ctrl+F` finds; `Ctrl+R` and `Ctrl+D` show the read-only status; document unchanged |
| Undo after `find`, task toggling, `Cmd+V` paste, Save As, file picker | No regressions; terminal restores on quit |

- [ ] **Step 6: Update the spec and plan checkboxes if the manual pass changes a chord**

If verification shows a canonical chord is not delivered, add its `Ctrl+D` prefix alias as described in the spec's Key-chord policy, update `HELP`, `USAGE`, README and this plan's tables, then re-run Step 4.

- [ ] **Step 7: Commit and tag**

```bash
rtk git add Cargo.toml Cargo.lock README.md src/ui.rs src/cli.rs docs/superpowers/
rtk git commit -m "chore: release mdedit 3.0.0 with v3 editing features"
rtk git tag v3.0.0
```

---

## Spec coverage map

| Spec section | Tasks |
| --- | --- |
| Goal, current state, approaches | Documented above; Approach A implemented by `src/editing.rs` |
| Global constraints, key-chord policy | Before you start, Global constraints, Task 1 Step 8, Task 4 Step 5 |
| V3-01 Fast-edit keys | Task 1 (aliases, tests, docs); Task 2 Step 7 (one-undo grouping) |
| V3-02 Find & replace | Task 2 (foundation, prompt, commands, tests) |
| V3-03 Inline formatting | Task 3 |
| Architecture / file map / boundary rule | File map, `src/editing.rs` and `App::apply_edit` in Tasks 2-3 |
| Data flow / error handling | `apply_edit`, `EditGroup`, `find_with`, read-only arms, status messages in Tasks 2-3 |
| Testing / acceptance V3-A1..A8 | Task steps 4, 8, 14 (Task 2), 4, 8 (Task 3), Task 4 Steps 4-5 |
| Non-goals | Nowhere implemented (regex, multi-cursor, remapping, block menus, themes, Linux clipboard, mouse, export) |
| Deliverables | Spec committed at `docs/superpowers/specs/2026-11-30-mdedit-v3-editing-design.md`; this plan; `v3.0.0` tag in Task 4 |
