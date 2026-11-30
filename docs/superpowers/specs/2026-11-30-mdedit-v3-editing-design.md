# mdedit v3 editing design specification

Draft for review · 2026-11-30

## Goal

A v3 editing release that makes mdedit a comfortable place to *write* Markdown, not just watch it. It has three parts: land the fast-edit keys already in progress, add find & replace, and add selection-aware inline formatting shortcuts. v3 does not change saving, previewing, file management, recovery or the read-only viewer.

The baseline is the [v1 design specification](2026-11-25-mdedit-design.md) and the [v1 implementation plan](../plans/2026-11-25-mdedit-implementation.md), whose key map and conventions stay in force, plus the [v2.0 implementation plan](../plans/2026-11-29-mdedit-v2.md) as shipped. Where this document and the shipped plans differ, this document wins.

## Current state

- `mdedit` 2.0.0: Rust 2024 TUI, Ratatui 0.30, `ratatui-textarea` 0.9, `tui-markdown` 0.3, `pulldown-cmark` 0.13. One synchronous event loop; `App` owns all editor state and does no terminal I/O; `ui.rs` draws; `document.rs` alone owns disk writes.
- `cargo test`: 63 tests passing.
- Text editing today: selection, undo/redo, multiline paste, markdown-aware Enter (list/task/quote continuation and renumbering), literal case-insensitive Find with next/previous, copy/cut to `pbcopy`, task toggles, soft wrap.
- The working tree contains uncommitted "fast edit keys" work in `README.md`, `src/app.rs` and `src/ui.rs`. It is user work: v3 Task 1 finishes, verifies and commits it, and does not overwrite it.
- v2 explicitly deferred **find and replace** and **formatting shortcuts** to a follow-up plan. Those, plus the in-progress work, are v3.

## Approaches considered

- **A — small pure modules with thin `App` wiring (chosen).** A new `src/editing.rs` owns the text rules; `App` translates them into `TextArea` operations. This matches v2's "one small module per concern", keeps the tricky logic deterministic and unit-testable without a terminal, and stops `app.rs` (already 1700+ lines) from growing another large block. The cost is a small translation layer between plain text data and the widget's cursor/selection.
- **B — everything directly on `TextArea` inside `App`.** Fastest to write, but editing rules become tangled with terminal state, tests need the widget, and it contradicts v2's architecture. Rejected.
- **C — a new buffer/command engine with its own undo stack, with `TextArea` as a view.** Cleanest long-term and would enable multi-cursor, but it is a large refactor of v1/v2 behaviour with high regression risk. A separate project, not v3.

## Global constraints

Carried over from the v2 plan:

- Prefix every shell command with `rtk`, e.g. `rtk cargo test`.
- Use only key chords macOS Terminal and iTerm2 send without extra configuration. Do not depend on Option-as-Meta, `Cmd`, or the kitty protocol. Never bind `Ctrl+H`, `Ctrl+I`, `Ctrl+J` or `Ctrl+M`. Every F-key action also has a `Ctrl` alias.
- `--view` stays strictly read-only; nothing in a `--view` session writes to the document.
- Expose cross-module items with `pub(crate)`. No `unwrap()` outside tests, except on invariants established in the same function.
- Keep v1/v2 behaviour and tests green. Add no new dependencies.
- Each task updates the `HELP` table in `src/ui.rs` and `USAGE` in `src/cli.rs` for the keys it adds (v3 adds no new CLI flags).
- Run `rtk cargo clippy --all-targets -- -D warnings` and `rtk cargo test` before every commit.
- No mouse support, so the terminal's own text selection keeps working.
- Work on a `v3` branch.

### Key-chord policy

v3 keeps the strict rule. Every new command has a canonical plain `Ctrl` alias; `Opt`/`Cmd` chords from the in-progress work that verifiably arrive on macOS Terminal and iTerm2 may remain as **secondary aliases only**, never required and never the documented primary. Task 1 verifies every chord on both terminals; any canonical chord a terminal does not deliver receives an explicit `Ctrl+D`-prefix alias before the plan is executed.

Formatting commands use a `Ctrl+D` command prefix (two strokes: `Ctrl+D` then a letter), so no chord is stolen from v1/v2. Line moves use the direct `Ctrl+↑`/`Ctrl+↓` chords and only fall back to prefix aliases if verification shows those chords are not delivered. A pending prefix is cancelled by `Esc`; an unrecognised second key shows a hint and changes nothing.

## Architecture

| Path | Status | Responsibility |
| --- | --- | --- |
| `src/editing.rs` | new | Pure text rules: format wrap/unwrap, heading cycling, literal match finding, replace planning. No `crossterm`, `ratatui`, `App` or `TextArea` imports. |
| `src/app.rs` | modify | Task-1 fast-edit keys, the `Ctrl+D` pending-prefix state, `apply_edit(Edit)` translator, Find/Replace prompt state and routing. |
| `src/ui.rs` | modify | Two-field Find/Replace prompt, match-count and case rows, `HELP` entries. |
| `src/main.rs` | modify | `mod editing;`. |
| `README.md`, `docs/superpowers/` | modify | Keys, known limits, spec and plan. |
| `src/cli.rs`, `src/document.rs` and all other modules | unchanged | No change to CLI parsing, saves or file management. |

**New pure types in `editing.rs`:** `Position { row, col }`, `Selection { start, end }`, `Match { start, end }`, `Format` (Bold, Italic, Code, Strikethrough, Link) and `Edit { start, end, text, cursor, selection }` — plain data describing exactly one text replacement. Functions:

- `format_edit(lines, selection, cursor, Format) -> Option<Edit>` — inline markers only.
- `heading_edit(lines, row, promote: bool) -> Option<Edit>` — heading levels are not a `Format` variant.
- `find_matches(source, query, case_sensitive) -> Vec<Match>`
- `replace_all_edit(source, query, replacement, case_sensitive) -> Option<Edit>`
- helpers for the word under the cursor and for clamping positions.

**Boundary rule:** all text-in/text-out logic lives in `editing.rs`; `App` is the only translator to widget operations; `ui.rs` only draws state. `App::apply_edit(Edit)` performs each command as one widget operation (cancel selection → jump → select → insert → restore cursor and selection), so every command is exactly one undo step.

## Feature spec

| ID | Feature | Behaviour |
| --- | --- | --- |
| V3-01 | Fast-edit keys | Land the in-progress work: verify chords on macOS Terminal and iTerm2, keep only reliable chords, add tests, a green clippy run, README/`HELP` rows and a commit. Commands: delete previous/next word, delete to line start/end, move line up/down, word jumps, line start/end jumps. Each is one undo step and does nothing in `--view`. |
| V3-02 | Find & replace | `Ctrl+F` opens a two-field prompt (Find prefilled with the last query, Replace empty). `Tab`/`Shift+Tab` cycles focus Find → Replace → *Match case* toggle; `Space` flips the case toggle only when it has focus, and inserts a space in either text field. Case-insensitive is the default, matching v1; the toggle switches to case-sensitive. `Enter`/`Shift+Enter` find next/previous, wrapping, from either field; `Ctrl+F` while the prompt is open also finds next (v1 behaviour). `Ctrl+R` replaces the currently highlighted match — the first match at or after the cursor when nothing has been searched yet — and then selects the next match, wrapping. `Ctrl+Shift+R` replaces all and reports `Replaced N matches`. `Esc` closes and clears the highlight. Matching is literal (`regex::escape`), with a live `N matches` count; `No match` is a red status. Replace-one and replace-all are each one undo step. `--view` keeps find but rejects replacing. |
| V3-03 | Inline formatting | Bold, Italic, Code and Strikethrough wrap the selection, or the word under the cursor when there is none; with no word they insert empty markers with the cursor between them (`**`, `*`, a backtick, `~~`). Re-pressing the same command unwraps it. Link produces `[selection]()` with the cursor inside the parentheses, or `[word]()` with no selection; pressing Link again on an existing link removes the `[...](...)` wrapper and leaves the label. Heading promote/demote cycles plain → H1 … → H6 → plain on the cursor's line; it does not unwrap and has no empty-marker case. Every command is one undo step; all are rejected in `--view`. |

## Key map additions

These extend the v1 key map and the v2 additions. They do not replace any existing binding.

| Action | Canonical key | Where |
| --- | --- | --- |
| Delete previous / next word | `Ctrl+W` (also `Ctrl+Backspace`) / `Ctrl+Delete` | Edit sessions |
| Delete to line start / end | `Ctrl+U` / `Ctrl+K` | Edit sessions |
| Move line up / down | `Ctrl+↑` / `Ctrl+↓` | Edit sessions |
| Word / line jumps | `Ctrl+←` `Ctrl+→` / `Ctrl+A` `Ctrl+E` | Edit sessions |
| Find & Replace prompt | `Ctrl+F` | Edit sessions and `--view` (find only) |
| Switch prompt focus / toggle case | `Tab` `Shift+Tab` / `Space` | Inside the prompt |
| Next / previous match | `Enter` / `Shift+Enter` | Inside the prompt |
| Replace current / replace all | `Ctrl+R` / `Ctrl+Shift+R` | Inside the prompt, edit sessions |
| Editing command prefix | `Ctrl+D` | Edit sessions |
| Bold / italic / code / strikethrough / link | `Ctrl+D b` / `i` / `c` / `s` / `l` | Edit sessions |
| Heading promote / demote | `Ctrl+D h` / `Ctrl+D H` | Edit sessions |
| Cancel prefix / close prompt | `Esc` | Edit sessions |

## Data flow

Keys route modal-prompt first, then app shortcuts, then the focused pane, as v1 specifies. For a formatting command, `App` sets the pending-prefix flag on `Ctrl+D`, resolves the second key to a `Format` or a heading direction, snapshots `editor.lines()`, cursor and selection, calls `editing::format_edit` or `heading_edit`, and passes the `Option<Edit>` to `apply_edit`. For find, `find_matches` supplies the match count and next/previous targets while the textarea's existing `set_search_pattern` supplies highlighting; the case toggle rebuilds the escaped pattern. Replace-one and replace-all build `Edit`s (replace-all spans the whole buffer) and go through the same `apply_edit`.

Because every edit funnels through that helper, undo/redo, the dirty marker, crash-recovery snapshots, disk-conflict checks, multiple buffers, the quit-walk and preview refresh keep working without changes. Nothing in v3 calls `document.rs` directly, so save conflicts, CRLF/BOM/permission preservation, symlinks and atomic replacement keep their exact v1/v2 behaviour.

## Error handling

- No match, an empty query, an unknown prefix key, or a no-op edit (no word under the cursor, heading already at the cycle boundary) shows a status message and changes nothing. Pure functions return `Option<Edit>` for no-ops and clamp positions before `App` applies them.
- `read_only` rejects replace and formatting with `Read-only — open without --view to edit`.
- Closing the prompt clears the search highlight but keeps the last query for the next `Ctrl+F`.
- Edits are ordinary buffer edits: failure of an edit never affects the file on disk; save failures still use v2's existing status and conflict messaging.

## Testing

- `src/editing.rs`: wrap and unwrap of every inline format, selection vs word vs empty, link cursor placement and unwrap, heading cycle including H6 → plain, Unicode and case-insensitive literal matching, multi-line selections, match counts and position clamping.
- `src/app.rs` (existing `T` fixture harness): extend `fast_edit_keys`; replace one/all/undo, match count, case toggle, prompt focus and `Esc`; formatting with a selection and its undo; `--view` rejection; prefix cancellation; dirty marker and save after formatting; quit-walk with an unsaved formatted buffer.
- `src/ui.rs`: one rendering test for the two-field prompt, the match-count row and the case toggle.
- Every task runs `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings` before commit; all 63 existing tests stay green.
- Final manual checklist on macOS Terminal and iTerm2: every new chord, `Ctrl+↑/↓`, `Ctrl+Shift+R`, bracketed paste, `Cmd+V` paste, terminal restoration, and no regressions to task toggling, recovery or Save As.

## Acceptance criteria

| ID | Check |
| --- | --- |
| V3-A1 | Every canonical chord works on macOS Terminal and iTerm2 with no configuration; verified Opt/Cmd secondary aliases are documented as optional. |
| V3-A2 | Replace-current and replace-all each revert with a single `Ctrl+Z`; an empty query, no match and a case toggle behave as specified. |
| V3-A3 | Bold/Italic/Code/Strikethrough each wrap a selection, wrap a word, insert empty markers with the cursor between them, and unwrap on a second press. Link wraps to `[text]()` with the cursor in the URL and unwraps a link under the cursor. |
| V3-A4 | Heading promote/demote cycles plain → H1 … → H6 → plain, one undo step per press. |
| V3-A5 | `--view` allows find but refuses every replace and format command with a read-only status; the document is not modified. |
| V3-A6 | All fast-edit commands are one undo step, keep the cursor sensible, and leave the dirty marker, recovery and save flows correct. |
| V3-A7 | All 63 v1/v2 tests plus the new tests pass; `clippy --all-targets -- -D warnings` is clean; no disk-write behaviour changes. |
| V3-A8 | README keys, known limits, `HELP` and `USAGE` match the shipped behaviour; 3.0.0 is tagged after the manual checklist passes. |

## Non-goals (YAGNI)

Regex search, capture groups or replace-within-selection; multi-cursor; configurable key remapping; block-level formatting menus (blockquote, fenced code, list conversion, tables); themes; Linux clipboard; mouse mode; export; heading-level scroll sync. These remain deferred from v2.

## Deliverables

- This design specification, committed to `docs/superpowers/specs/`.
- A task-by-task implementation plan at `docs/superpowers/plans/2026-11-30-mdedit-v3-editing.md`: Task 1 land fast-edit keys, Task 2 find & replace, Task 3 inline formatting, Task 4 docs/`HELP`/`USAGE`, 3.0.0 bump, manual verification and tag.
