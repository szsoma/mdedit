# mdedit v4 notes design specification

## Goal

Bring four ideas from the mak notepad (inns.studio/mak) into mdedit without weakening its safe-save and agent-workspace strengths:

1. **Indent and outdent** lines and list items with `Tab` / `Shift+Tab`.
2. **Tick a task from the source pane** with `Ctrl+D x`.
3. **Scratch notes**: `mdedit --scratch` opens a persistent notes folder that autosaves.
4. **Create a note from the file picker** by typing a name that does not exist yet (mak's `go:name`).

## Current state

- v3 (fast-edit keys, find & replace, inline formatting under the `Ctrl+D` prefix) is in progress on the `v3` branch. **v4 starts after v3 ships**; V4-02 depends on the `Ctrl+D` prefix from v3 Task 3.
- `Tab` in the source pane falls through to the textarea widget, which inserts spaces at the cursor.
- Task toggling exists only in the Navigator's Tasks tab (`App::toggle_task`), which saves at once when the buffer was clean.
- `mdedit DIR` opens a folder workspace on the file picker (`picker.rs`, `workspace.rs`). The picker can only open files that the scan found.
- Every save is manual (`Ctrl+S`); crash recovery snapshots unsaved edits every 2 seconds.

## Approaches considered

| Option | Verdict |
| --- | --- |
| **A. `Launch::Scratch` reusing the folder-workspace path, with a session-scoped autosave flag** | **Chosen.** Small surface: one launch variant, one resolver for the notes folder, one autosave timer. Everything else (picker, buffers, saves, recovery) is reused. |
| B. Document a shell alias (`alias notes='mdedit ~/notes'`) | Free, but cannot create the folder, pick the most recent note, or autosave — the parts that make it feel like mak. |
| C. Global `autosave` setting for every file | Pulls in a separate feature (#5) and changes behaviour for agent-watched files. Deferred. |

## Global constraints

- Keep every v1–v3 behaviour, key and test. The one intentional change: `Tab` in the source pane indents the line instead of inserting spaces at the cursor.
- All text edits go through `App::apply_edit` (or the existing `toggle_task` path) so each command is exactly one undo step and the dirty marker, recovery, conflict checks, multiple buffers and quit-walk keep working.
- Autosave uses the same conflict-checked atomic save as `Ctrl+S`. No new disk-write code in `document.rs`.
- `--view` sessions never modify text; every new editing command shows `Read-only — open without --view to edit`.
- Pure logic lives in `editing.rs`, `outline.rs`, `picker.rs` and a new `notes.rs`; `App` translates results into widget operations; `ui.rs` only draws.

## Architecture

| Unit | Change |
| --- | --- |
| `src/editing.rs` | `indent_edit(lines, cursor, selection, Direction) -> Option<Edit>` |
| `src/outline.rs` | `task_on_line(line: &str) -> Option<(usize, bool)>` (char column of the box character, checked), a line-level helper next to the pulldown-cmark Tasks parser |
| `src/picker.rs` | Create row: `FilePicker::allow_create(root)`, `FilePicker::create_name() -> Option<String>`, `create_target(root, name) -> Result<PathBuf, String>`, `FileAction::Create(PathBuf)` and `FileAction::Invalid(String)` |
| `src/notes.rs` (new) | `notes_dir(configured, xdg_data, home) -> Option<PathBuf>`, `ensure_dir(path)` (mode `0700`), `initial_note(dir, ignore) -> PathBuf` |
| `src/cli.rs` | `Launch::Scratch`, parsed from `--scratch` / `-s` (no other arguments) |
| `src/config.rs` | `[scratch] notes_dir = "…"` (optional, `~/` expanded) |
| `src/app.rs` | `Tab`/`Shift+Tab` routing, `Ctrl+D x`, `FileAction::Create`/`Invalid` handling, autosave state driven by the `now` passed to `App::tick` |
| `src/ui.rs` | Picker create row, `Scratch · autosave` footer badge |

## Feature spec

| ID | Feature | Behaviour |
| --- | --- | --- |
| V4-01 | Indent / outdent | With the source pane focused, `Tab` adds 2 spaces at the start of the cursor's line, or of every non-empty line the selection touches (a single empty line is still indented). `Shift+Tab` removes up to 2 leading spaces from each such line, or one leading tab character if the line starts with a tab. Lines with nothing to remove are left alone; if no line changes, the status shows `Nothing to outdent` and the undo history is untouched. The cursor and selection shift with their lines' text and never move before column 0. Ordered-list numbers are left as typed. Each press is one undo step. Prompts keep their own `Tab` handling because keys route to an open prompt first. With the preview focused, `Tab` does nothing. In `--view`, it shows the read-only status. |
| V4-02 | Tick a task from the source | `Ctrl+D x` on a task line (`-`, `*` or `+` bullet, any indent, then `[ ]`, `[x]` or `[X]`) flips the box using the same path as `App::toggle_task`: one undo step, the cursor stays where it was, and a buffer that had no unsaved edits and has a path saves at once. On any other line, the status shows `No task on this line` and nothing changes. In `--view`, it shows the read-only status. |
| V4-03 | Scratch notes | `mdedit --scratch` (or `-s`) resolves the notes folder: `[scratch] notes_dir` from the config if set (`~/` expands to home; a relative value is resolved under home), else `$XDG_DATA_HOME/mdedit/notes`, else `~/.local/share/mdedit/notes`. It creates the folder with mode `0700` if missing; failure to create it is a startup error with the path and reason. The folder becomes the workspace root. The session opens the most recently modified Markdown note in it, or `scratch.md` (created on its first save) if there is none. `Ctrl+B` lists the notes. The footer shows `Scratch · autosave`. Autosave is on for this session only (see V4-05). |
| V4-04 | Create from the picker | When the filter text is non-empty and does not exactly match an entry's relative path (with or without its extension), the picker shows a final row `+ Create <name>`. When no entry matches, it is the only row, so `Enter` creates. Name rules: trim whitespace; append `.md` unless the name ends in `.md`, `.markdown` or `.mdx`; `/` subfolders are allowed; an absolute path, a `.` or `..` component, a component starting with `.`, or an empty name is rejected with a status message (`Note names must stay inside <root>`). If the resolved path already exists on disk (for example an ignored or symlinked file the scan skipped), mdedit opens it instead of creating. Otherwise mdedit creates any missing parent folders at once (`Document::open` needs the folder to exist) and opens the path as a new, empty buffer; the file itself is created on first save. Creating a name that is already open as an unsaved new buffer switches to that buffer. The row is not offered in `--view`. |
| V4-05 | Autosave (scratch sessions) | Only active in `--scratch` sessions. When the active buffer is dirty, has a path and is not in a disk-conflict state, a save runs 1 second after the last edit, through the normal `SavePurpose::Save` flow. Autosave also flushes the active buffer before switching to another note and before quitting, so the quit-walk only asks about buffers that failed to save. A disk conflict stops autosave for that buffer: the `[changed on disk]` badge shows and the user resolves it with `Ctrl+L` (reload) or `F2` (save elsewhere), after which autosave resumes. A failed save shows the normal error status and is retried after the next edit. Crash recovery keeps running underneath. |

## Key map additions

These extend the v1–v3 key maps. `Tab` in the source pane is the only changed binding.

| Action | Key | Where |
| --- | --- | --- |
| Indent line(s) | `Tab` | Source pane, edit sessions |
| Outdent line(s) | `Shift+Tab` | Source pane, edit sessions |
| Tick / untick the task on the cursor's line | `Ctrl+D x` | Edit sessions |
| Create the typed note | `Enter` on `+ Create <name>` | File picker, edit sessions |

## CLI and configuration

```
mdedit -s, --scratch     Open the scratch notes folder with autosave
```

```toml
[scratch]
notes_dir = "~/notes"    # default: $XDG_DATA_HOME/mdedit/notes or ~/.local/share/mdedit/notes
```

An invalid `notes_dir` value follows the existing rule: defaults are used and the footer shows `Config ignored: …`.

## Data flow

- **Indent:** `App` snapshots `editor.lines()`, the cursor and the selection, calls `editing::indent_edit`, and passes the `Option<Edit>` to `apply_edit`, which restores the shifted cursor and selection.
- **Task tick:** `Ctrl+D x` reads the cursor's line, calls `outline::task_on_line`, builds the `TaskItem` (row, column, checked) and calls `toggle_task`.
- **Create:** `FilePicker::handle` returns `FileAction::Create(path)` for the create row, or `FileAction::Invalid(message)` for a refused name. `App` opens the path if it exists on disk; otherwise it runs `create_dir_all` on the missing parent folders (inside the workspace root) and opens a new buffer through `Document::open`, the same path as `mdedit missing.md`. `document.rs` is unchanged.
- **Autosave:** `App::tick(now)` (called every ≤250 ms by the event loop, and with explicit instants by tests) remembers the source and the instant it last changed. When the source has been unchanged for 1 second, the buffer is dirty, has a path, shows no disk badge and no prompt is open, `App` calls `save(SavePurpose::Save)`, keeping whatever status was showing when the save succeeds. A source that already failed to save is not retried until it changes. `switch_to` and `begin_quit` call `flush_autosave()` first.

## Error handling

- No-op edits (nothing to outdent, no task on the line) show a status and leave the undo history untouched.
- Invalid note names show a status and keep the picker open with the filter intact.
- A notes folder that cannot be created stops startup with `mdedit: can't create notes folder <path>: <reason>`.
- Autosave never overwrites a file that changed on disk; it relies on the existing conflict check and stops for that buffer until the conflict is resolved.
- `read_only` rejects indent, outdent and task ticks with the read-only status; the picker hides the create row.

## Testing

- `src/editing.rs`: indent and outdent of one line, a multi-line selection, a selection ending at column 0 of the next line (that line is not touched), leading tabs, lines shorter than 2 spaces, Unicode text, cursor and selection shifts, and the no-op case.
- `src/outline.rs`: `task_on_line` for each bullet, indented tasks, `[x]` vs `[X]`, a plain list item, and text containing `[ ]` mid-line.
- `src/picker.rs`: create row shown or hidden (empty filter, exact match, extension-less match), name normalisation, rejection of absolute paths, `..` and empty names.
- `src/notes.rs`: folder resolution order (config, `XDG_DATA_HOME`, home), most-recent note selection, empty-folder fallback to `scratch.md`.
- `src/cli.rs`: `--scratch` and `-s` parse to `Launch::Scratch`; extra arguments are an error.
- `src/app.rs` (existing `T` harness): `Tab`/`Shift+Tab` with undo; `Tab` inside the find prompt still switches fields; `Ctrl+D x` saves a clean buffer and only marks a dirty one; picker creation of a new and of an existing-but-unscanned file; autosave fires 1 s after the last change (explicit `tick` instants), not before, flushes on buffer switch and quit, and stops on a conflict; `--view` rejections.
- `src/ui.rs`: one rendering test for the create row and one for the scratch footer badge.
- Every task runs `rtk cargo test && rtk cargo clippy --all-targets -- -D warnings` before commit; all v1–v3 tests stay green.

## Acceptance criteria

| ID | Check |
| --- | --- |
| V4-A1 | `Tab` / `Shift+Tab` indent and outdent the cursor's line or every selected line by 2 spaces, as one undo step each, and do nothing harmful in prompts, the preview or `--view`. |
| V4-A2 | `Ctrl+D x` ticks and unticks a task on the cursor's line with one `Ctrl+Z` to revert, saves at once when the buffer was clean, and reports `No task on this line` otherwise. |
| V4-A3 | `mdedit -s` creates the notes folder with mode `0700` when missing, opens the most recent note (or `scratch.md`), and shows `Scratch · autosave`. |
| V4-A4 | Typing a new name in the picker and pressing `Enter` opens a new note that is created on first save; invalid names are refused with a status. |
| V4-A5 | In a scratch session, edits save 1 s after typing stops, before switching notes and before quitting; a disk conflict pauses autosave and shows the badge; normal sessions never autosave. |
| V4-A6 | All v1–v3 tests plus the new tests pass; clippy is clean; README keys, configuration, known limits, `HELP` and `USAGE` match the shipped behaviour; 4.0.0 is tagged after a manual check on macOS Terminal and iTerm2. |

## Non-goals (YAGNI)

Turning a plain list item into a task; autosave for normal files (#5); renumbering ordered lists on indent; note sync or sharing; renaming or deleting notes from the picker; a command palette; mouse-click task toggling.

## Deliverables

- This design specification, committed to `docs/superpowers/specs/`.
- A task-by-task implementation plan at `docs/superpowers/plans/2026-12-02-mdedit-v4-notes.md`: Task 1 indent/outdent, Task 2 `Ctrl+D x`, Task 3 picker create row, Task 4 scratch launch and notes folder, Task 5 autosave, Task 6 docs/`HELP`/`USAGE`, 4.0.0 bump, manual verification and tag.
