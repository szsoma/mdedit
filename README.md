# mdedit

A terminal Markdown editor with a live preview, for macOS.

mdedit opens Markdown files in your terminal, shows the rendered result next to the source, and saves into the folder you launched it from. It's also a workspace for watching and steering the Markdown that AI coding agents write (plans, specs, READMEs). The view reloads by itself when a file changes on disk, and shows you exactly what changed since you last looked.

```
 mdedit  docs/plan.md ●                                         Split
╭ Source ──────────────────────────╮╭ Preview ─────────────────────────╮
│# Plan                            ││# Plan                            │
│                                  ││                                  │
│- [x] Parse the CLI               ││- [x] Parse the CLI               │
│- [ ] Save atomically             ││- [ ] Save atomically             │
╰──────────────────────────────────╯╰──────────────────────────────────╯
 Ln 4, Col 22 · 9 words   ^S save · ^P layout · ^B files · ^N navigate
```

## Features

- **Live preview.** Edit, Split and Preview layouts. Split needs at least 100 columns. The preview renders headings, emphasis, lists, tables, links and fenced code blocks.
- **Safe saves.** Every write goes to a temporary file in the same folder, is synced to disk, then replaces the original atomically. A save is refused if the file changed on disk since you opened it, so you can't overwrite someone else's edit by accident. Saves keep file permissions, symlinks, a UTF-8 BOM and CRLF line endings.
- **Live reload.** mdedit checks the file every 250 ms.
  - With no unsaved edits, it reloads by itself.
  - With unsaved edits, it shows `[changed on disk]` and leaves your text alone.
  - In `--view`, `G` turns on follow mode, which keeps the view pinned to the end as the file grows.
- **Mac-friendly keys.** Copy and cut go to the macOS clipboard, and multiline paste with `Cmd+V` works. Editing keys use plain `Ctrl` chords that need no terminal configuration; `Opt`/`Cmd` variants are optional accents where a terminal sends them.
- **Markdown-aware Enter.** Pressing Enter continues lists, numbered items, task boxes and quotes. On an empty item, Enter removes the marker instead. `Tab` and `Shift+Tab` indent and outdent the line, or every selected line, by two spaces.
- **Find & replace.** A two-field prompt with next/previous, replace one or several, a match count and a case-sensitivity toggle. Every replacement is a single undo step.
- **Inline formatting.** `Ctrl+D` then a letter toggles bold, italic, inline code, strikethrough or a link around the selection (or the word under the cursor), and promotes or demotes headings. The prefix works only with the source focused (`F6` switches focus).
- **Several files and a file picker.** Open several files at once, or a whole folder with `mdedit DIR`. `Ctrl+B` opens a fuzzy picker of the `.md`, `.markdown` and `.mdx` files in the workspace. Open buffers come first, then the most recently modified files. `Ctrl+B` `Enter` flips between two files. Switching keeps unsaved edits, undo history and scroll position. On quit, mdedit asks about each file with unsaved edits. Type a name that doesn't exist and press Enter on `+ Create <name>` to start a new note; it's written on first save.
- **Changes since last seen.** When a reload brings in new content, the header shows `Δ +A −R` against what you saw before. The Navigator's Changes tab lists each hunk, `]` and `[` jump between them, and `d` marks everything as seen.
- **Outline and links.** `Ctrl+N` opens the Navigator on a fuzzy-filtered outline of the headings. `Enter` jumps there in both the source and the preview. With the cursor inside a link, `Ctrl+N` follows it instead. `#anchor` links jump to the heading, relative `.md` links open the file, and other links are copied to the clipboard.
- **Task checkboxes.** The Navigator's Tasks tab lists every `- [ ]` item. `Space` ticks it. If you have no unsaved edits, the file saves at once, so an agent sees the tick straight away. The preview footer shows progress, such as `3/7 tasks`. In the editor, `Ctrl+D x` ticks or unticks the task on the cursor's line.
- **Streaming stdin viewer.** `cmd | mdedit --view -` renders Markdown as it arrives.
- **Crash recovery.** mdedit writes unsaved edits to a private recovery folder every 2 seconds. After a crash, reopening the file offers to restore them, and `mdedit --recover` lists everything left behind.
- **Scratch notes.** `mdedit -s` opens a private notes folder (`[scratch] notes_dir`, else `$XDG_DATA_HOME/mdedit/notes`, else `~/.local/share/mdedit/notes`) on your most recent note. Notes save by themselves a second after you stop typing, and before you switch notes or quit.

## Requirements

- macOS, in Terminal or iTerm2. The clipboard uses `pbcopy`.
- Rust 1.88 or newer, to build.

## Install

```sh
cargo install --path .
```

This puts the `mdedit` binary in `~/.cargo/bin`.

## Usage

```sh
mdedit                   # blank draft; the first save goes to the current folder
mdedit notes.md          # edit notes.md (created on first save if it doesn't exist)
mdedit a.md b.md         # open several files; the first is active
mdedit docs              # open the file picker on docs/ (a new draft saves there)
mdedit -s                # scratch notes folder with autosave
mdedit --view plan.md    # read-only rendered view with live reload
mdedit --view docs       # browse docs/ read-only
cmd | mdedit --view -    # render Markdown from stdin as it arrives
mdedit --recover         # list unsaved work from crashed sessions
mdedit --recover 1       # reopen entry 1 from that list
mdedit --help
mdedit --version
```

Paths can be absolute or relative to the current folder. The Save As prompt also accepts `~/` paths.

## Keys

| Action | Keys |
| --- | --- |
| Save | `Ctrl+S` |
| Save As | `F2` · `Ctrl+O` |
| Cycle Edit / Split / Preview | `F3` · `Ctrl+P` |
| Switch focus in Split | `F6` · `Ctrl+T` |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y` |
| Copy / Cut | `Ctrl+C` / `Ctrl+X` |
| Paste | `Cmd+V` |
| Delete previous / next word | `Ctrl+W` / `Ctrl+Delete` |
| Delete to line start / end | `Ctrl+U` / `Ctrl+K` |
| Move line up / down | `Ctrl+↑` / `Ctrl+↓` · `Ctrl+D ↑` / `Ctrl+D ↓` |
| Indent / outdent line or selection | `Tab` / `Shift+Tab` |
| Word / line jumps | `Ctrl+←` `Ctrl+→` · `Ctrl+A` / `Ctrl+E` |
| Find & Replace | `Ctrl+F` |
| Replace current / replace all | `Ctrl+R` / `Ctrl+Shift+R` |
| Prompt: next / previous / switch field / case toggle | `Enter` / `Shift+Enter` · `Tab` · `Space` |
| Editing prefix (source focus only; `Esc` cancels) | `Ctrl+D` |
| Bold / italic / code / strikethrough / link | `Ctrl+D b` `i` `c` `s` `l` |
| Heading promote / demote | `Ctrl+D h` / `Ctrl+D H` |
| Tick or untick the task on the cursor's line | `Ctrl+D x` |
| Reload from disk | `Ctrl+L` |
| Navigator (Outline), or follow the link under the cursor | `F5` · `Ctrl+N` |
| File picker | `F4` · `Ctrl+B` |
| Next / previous change (preview focus) | `]` / `[` |
| Help | `Ctrl+G` · `F1` |
| Quit (asks about unsaved edits) | `Ctrl+Q` |
| Dismiss a prompt | `Esc` |

When the preview has focus, `↑` `↓` `PgUp` `PgDn` `Home` `End` scroll it. In `--view`, you can also use `j` `k` `b` `Space` `g` `G`, and `q` or `Esc` quits.

In `--view`, single letters open the overlays: `o` Outline, `t` Tasks, `c` Changes and `f` the file picker. `]` and `[` step through changes.

Inside the Navigator, `Tab` and `Shift+Tab` switch tabs, `↑` `↓` select, `Enter` jumps, typing filters the outline, `Space` or `x` ticks a task, `d` marks changes as seen, and `Esc` closes it. Inside the file picker, typing filters, `↑` `↓` select, `Enter` opens and `Esc` closes.

## Configuration

mdedit reads `~/.config/mdedit/config.toml`, or `$XDG_CONFIG_HOME/mdedit/config.toml` when that's set. Every key is optional:

```toml
layout = "split"      # "edit" (default), "split" or "preview"; split needs 100 columns
wrap = true           # soft-wrap long source lines
follow = false        # start --view pinned to the end of the file
recovery = true       # write crash-recovery copies of unsaved edits

[files]
ignore = ["archive", "docs/old"]   # extra names or relative paths the file picker skips

[scratch]
notes_dir = "~/notes"              # where mdedit -s keeps notes; else $XDG_DATA_HOME/mdedit/notes, else ~/.local/share/mdedit/notes
```

A missing file means defaults. If the file is invalid or has an unknown key, mdedit uses the defaults and shows `Config ignored: …` in the footer.

Recovery files go to `~/.local/state/mdedit/recovery/`, or `$XDG_STATE_HOME/mdedit/recovery/`, and only you can read them.

## Using mdedit next to an AI agent

Keep the agent's plan open in a second terminal pane while it works:

```sh
mdedit --view docs/plan.md   # press G to follow new lines as the agent writes them
mdedit --view docs           # or watch the whole folder
```

When you come back, the header's `Δ +A −R` says how much changed. `c` lists the changes, `]` steps through them, and `d` marks them as seen.

Or keep the plan open for editing. While your buffer has no unsaved edits, mdedit picks up the agent's changes, and ticking a task box saves at once. Once you start typing, a badge in the header tells you the file changed underneath you. `Ctrl+L` reloads it, and `F2` saves your version somewhere else.

You can also pipe an agent's output straight in: `agent-cmd | mdedit --view -`.

## Known limits

- The file picker doesn't read `.gitignore`, and it skips symlinked files.
- Jumps to tasks and changes put the preview near the line, not exactly on it. Only heading jumps are exact.
- If another process reuses a crashed session's PID, its recovery file stays hidden until that process exits.
- Recovery doesn't work for files whose path contains a newline.
- Saving replaces the file, which breaks hard links to it and drops extended attributes.
- `Tab` always indents the whole line; it no longer inserts spaces in the middle of a line.
- Autosave runs only in `--scratch` sessions. It pauses while the file has changed on disk under unsaved edits, until you reload with `Ctrl+L` or save elsewhere with `F2`.
- Find & replace is literal; there is no regex mode or replace-within-selection.
- Formatting commands wrap a selection or a word; block-level formatting (quotes, fenced code, tables) is not included.
- No mouse support, on purpose, so the terminal's own text selection keeps working.

## Development

```sh
cargo test                                   # unit and rendering tests
cargo clippy --all-targets -- -D warnings
cargo run -- --view docs/superpowers/specs/2026-11-25-mdedit-design.md
```

| Path | Responsibility |
| --- | --- |
| `src/main.rs`, `src/cli.rs` | Argument parsing, startup errors, terminal checks |
| `src/document.rs` | Opening, saving, conflict checks, disk-change detection |
| `src/app.rs` | Editor state, key routing, prompts, save and reload flows |
| `src/ui.rs` | Terminal lifecycle, event loop, drawing and the preview |
| `src/clipboard.rs` | `pbcopy` wrapper behind a trait for tests |
| `src/config.rs` | `config.toml` location, parsing and defaults |
| `src/stdin.rs` | Background stdin reader for `--view -` |
| `src/outline.rs` | Headings, tasks and links from the Markdown parser |
| `src/navigator.rs` | Navigator tabs: Outline, Tasks, Changes |
| `src/picker.rs` | Fuzzy ranking and the file picker |
| `src/workspace.rs` | Markdown file scan under the workspace root |
| `src/diff.rs` | Line diff for "changes since last seen" |
| `src/recovery.rs` | Crash-recovery snapshots and `--recover` |
| `src/notes.rs` | Scratch notes folder and the first note to open |

Design documents:

- [v1 design specification](docs/superpowers/specs/2026-11-25-mdedit-design.md)
- [v1 implementation plan](docs/superpowers/plans/2026-11-25-mdedit-implementation.md)
- [v2.0 implementation plan](docs/superpowers/plans/2026-11-29-mdedit-v2.md)
- [v3 editing design specification](docs/superpowers/specs/2026-11-30-mdedit-v3-editing-design.md)
- [v3 editing implementation plan](docs/superpowers/plans/2026-11-30-mdedit-v3-editing.md)
- [v4 notes design specification](docs/superpowers/specs/2026-12-02-mdedit-v4-notes-design.md)
- [v4 notes implementation plan](docs/superpowers/plans/2026-12-02-mdedit-v4-notes.md)
