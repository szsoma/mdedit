# mdedit Implementation Plan

> **For agentic workers:** Use superpowers:executing-plans for inline execution or superpowers:subagent-driven-development when delegated execution is selected. Track progress with the checkboxes.

**Goal** — Build a macOS terminal command that edits a Markdown document, saves it in the launch folder or to a chosen path, and renders a live preview. It should also work as a live viewer for Markdown files that AI coding agents write (plans, specs, READMEs).

**Architecture** — Parse and validate the launch request before entering raw mode. Keep document paths and disk writes independent of the terminal. Run a synchronous event loop over one editor buffer. The loop polls for input with a timeout so it can also watch the file on disk. Render the preview from the buffer.

**Tech stack** — Rust (edition 2024, MSRV 1.88), Cargo, Ratatui 0.30, Crossterm 0.29 (via Ratatui), `ratatui-textarea` 0.9, `tui-markdown` 0.3, `regex` (literal search escaping), and `tempfile` for same-directory staged writes and test fixtures.

**Spec** — [mdedit design specification](../specs/2026-11-25-mdedit-design.md). The [vibe-coder extensions](#vibe-coder-extensions) below add to the spec without changing anything it requires. Where the two differ, the plan wins for those extensions only.

## Revision notes (2026-11-25 review)

Bugs fixed in this revision. Each one names the task that now owns it.

| # | Bug in the previous plan | Fix | Task |
| --- | --- | --- | --- |
| B1 | On Mac keyboards, `F2`, `F3` and `F6` default to brightness, Mission Control and keyboard backlight, so many users can't send them. | Add `Ctrl` aliases for every F-key action. The F-keys still work. | 3 |
| B2 | macOS Terminal's bracketed paste separates lines with a bare `\r`. `insert_str` splits only on `\n`, so a multiline paste becomes one line with stray `\r` characters. | Change `\r\n` and lone `\r` to `\n` before inserting. Add a test. | 3 |
| B3 | On macOS, `tempdir()` returns paths under `/var/…`, which canonicalize to `/private/var/…`. As written, `doc.path() == Some(new.as_path())` fails. | Canonicalize the fixture root once and build every expected path from it. | 2 |
| B4 | `NamedTempFile` creates files with mode `0600`, so every new document would be private to its owner, unlike files from other editors. | For new files, stage with `tempfile::Builder::permissions(0o666)` so the umask applies. Copy the existing bits for replacements. | 2 |
| B5 | A panic left the terminal in raw mode with bracketed paste on. The plan only restored the terminal on returned errors. | Install a panic hook that disables bracketed paste and calls `ratatui::restore()` before the default hook runs. | 4 |
| B6 | In full-width Preview, keys went to the hidden editor, which could change text the user can't see. After a resize collapsed Split, focus could stay on a preview pane that no longer exists. | Derive focus from the layout. Edit → Source, Preview → Preview, Split → the stored focus. Collapsing Split resets focus to Source. | 3 |
| B7 | The textarea's default bindings surprise users. `Ctrl+V` pages down, `Ctrl+Y` pastes an internal yank buffer, `Ctrl+Z` does nothing, and `Ctrl+C` copies to an internal buffer only. | Intercept these in the app layer. See the [key map](#key-map). | 3 |
| B8 | The plan's preview test expected the heading text without its `#` marker. `tui-markdown` keeps the `#` prefix on headings, so that test could never pass. | Assert on `**bold**`, which loses its asterisks in the preview and gains `Modifier::BOLD`, and on heading styling instead. | 4 |
| B9 | If Save As was given the active file under another spelling (`./notes.md`, or a symlink to it), the plan showed an overwrite confirmation against the file's own stale bytes. | `prepare_save` compares canonical paths. A match returns the ordinary in-place ticket. | 2 |
| B10 | The staged file wasn't synced before `persist`, so a power loss could leave a zero-length file after a "successful" save. | Call `as_file().sync_all()` before persisting. | 2 |
| B11 | A UTF-8 BOM came through as an invisible `\u{FEFF}` at the start of the buffer, which broke rendering of a first-line heading. | Strip the BOM on open and restore it on serialization. The bytes still round-trip. | 2 |
| B12 | Task 4 depends on `unstable-rendered-line-info`, but no task enabled it. The textarea's `search` feature was also missing. | Set the full feature list when the dependencies are added in Task 3. | 3 |
| B13 | A blocking `event::read()` can't watch the file, and it redraws after every key during autorepeat or a burst of events. | Use `event::poll(250 ms)` and drain every queued event before each draw. | 4 |
| B14 | Nothing tested a directory passed as the document, which the spec requires to fail. | Add directory cases to `rejects_invalid_view_targets` and to edit mode. | 2 |
| B15 | The plan said both "canonicalize the parent" and "preserve path spelling", which contradict each other for new files. | Canonicalize existing files and the parent directory of a new file. Keep the new leaf name exactly as the user typed it. | 2 |
| B16 | The header would show the canonical symlink target, for example `/private/var/…/real.md`, instead of the path the user typed. | Keep a separate display path, as typed, with `$HOME` shortened to `~`. Use the canonical path only for I/O. | 2 |
| B17 | The parser didn't accept `--version`, which users and install scripts often run. | Add `-V` and `--version`. | 1 |

## Global constraints

- One local UTF-8 document per invocation. Resolve CLI paths against the captured shell working directory.
- Support `mdedit`, `mdedit PATH`, `mdedit --view PATH`, `mdedit --help`, and `mdedit --version`.
- Every F-key action also has a `Ctrl` alias. See the [key map](#key-map). Support Split at 100 columns or wider.
- Use only key chords that macOS Terminal and iTerm2 send without extra configuration. Don't depend on Option-as-Meta, `Cmd`, or the kitty keyboard protocol. Avoid `Ctrl+H`, `Ctrl+I`, `Ctrl+J` and `Ctrl+M`, which arrive as Backspace, Tab, Enter and Enter.
- Run the commands below from the project root unless the command explicitly enters a fixture. Keep checkpoints scoped to each task if working in a Git checkout.

## Key map

The app layer handles these keys before the focused pane sees them. The textarea's other default bindings still work, including arrows with `Shift` for selection, `Ctrl+←` and `Ctrl+→` by word, `Ctrl+A` and `Ctrl+E` for line start and end, `Ctrl+K` and `Ctrl+W`, and `Ctrl+U` and `Ctrl+R` for undo and redo.

| Action | Keys | Notes |
| --- | --- | --- |
| Save | `Ctrl+S` | |
| Save As | `F2`, `Ctrl+O` | `Ctrl+O` is the save key in nano. |
| Cycle layout | `F3`, `Ctrl+P` | Cycles Edit → Split → Preview, or Edit ↔ Preview below 100 columns. `Ctrl+P` replaces the textarea's "cursor up", which the arrow keys already cover. |
| Switch focus in Split | `F6`, `Ctrl+T` | |
| Quit | `Ctrl+Q` | Shows Save, Discard and Cancel when there are unsaved edits. |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y` | These override the textarea's yank paste on `Ctrl+Y`. |
| Copy / Cut | `Ctrl+C` / `Ctrl+X` | Copies to the macOS clipboard through `pbcopy` and also to the textarea's yank buffer. With no selection, `Ctrl+C` shows "Nothing selected — Ctrl+Q quits". |
| Paste | `Cmd+V` (terminal bracketed paste) | `Ctrl+V` is unbound so it can't jump the view by surprise. |
| Find | `Ctrl+F` | Opens a literal search field. `Enter` and `Ctrl+F` find the next match, `Shift+Enter` finds the previous one, and `Esc` closes the field. |
| Reload from disk | `Ctrl+L` | Asks for confirmation (Cancel selected) when there are unsaved edits. |
| Help overlay | `Ctrl+G`, `F1` | Lists this table. Any key closes it. |
| Dismiss prompt | `Esc` | |
| Viewer (read-only, or preview focus) | `↑`/`k`, `↓`/`j`, `PgUp`/`b`, `PgDn`/`Space`, `Home`/`g`, `End`/`G` | The letter keys apply only in `--view`, where nothing is editable. |
| Viewer quit | `q`, `Esc`, `Ctrl+Q` | Only in `--view`. |

## Vibe-coder extensions

These features are for people who keep Markdown plans, specs and prompts open while an AI agent edits files in the same project.

| ID | Feature | Behavior |
| --- | --- | --- |
| VX-01 | Live reload and follow | Every 250 ms poll, check the file's `mtime` and length. If either changed, read the file and compare its bytes with the saved snapshot. In `--view` and in an edit session with no unsaved edits, reload automatically, keep the preview scroll offset (clamped), and show "Reloaded — changed on disk". With unsaved edits, add a `changed on disk` badge to the header and leave the buffer alone. `Ctrl+L` reloads with confirmation, `F2` saves elsewhere, and `Ctrl+S` still reports the conflict. If the file disappears, show `deleted on disk` and keep the buffer. In `--view`, `End` or `G` turns on follow mode, which keeps the view pinned to the bottom across reloads until the user scrolls up. |
| VX-02 | Mac-friendly keys | `Ctrl` aliases and system clipboard. See the [key map](#key-map). |
| VX-03 | Markdown-aware Enter | When the cursor line starts with `- `, `* `, `+ `, `1. `, `- [ ] `, `- [x] ` or `> ` (with any leading indentation), Enter continues the marker on the new line. Numbered items increment, and checked boxes continue unchecked. Enter on an item with nothing after the marker removes the marker instead. Each Enter is a single undo step. |
| VX-04 | Find | Literal and case-insensitive. Escape the input with `regex::escape` and prefix `(?i)`. The footer shows "No match" when nothing is found. |
| VX-05 | Status footer | Edit focus shows `Ln 12, Col 4 · 318 words`. Preview focus and `--view` show the scroll percentage plus `following` when follow mode is on. A save result replaces the stats for 4 seconds. |
| VX-06 | Soft wrap and cursor-follow | The source pane uses `WrapMode::WordOrGlyph`. In Split with Source focus, the preview scrolls in proportion to the cursor row, so the rendered text near the cursor stays visible. Scrolling the preview manually turns this off until focus returns to Source. |
| VX-07 | Code highlighting | Keep `tui-markdown`'s default `highlight-code` feature, which uses syntect, so fenced code blocks in plans and READMEs are syntax-colored. Check the release binary size in Task 5. Accept up to about 15 MB. |

Out of scope for this release (possible follow-ups): reading stdin with `mdedit --view -`, mouse capture (which would disable the terminal's native text selection), crash-recovery swap files, toggling task checkboxes, Mermaid rendering, and themes.

## File map

| Path | Responsibility |
| --- | --- |
| `Cargo.toml`, `Cargo.lock`, `.gitignore` | Binary crate, dependency resolution, and ignored Cargo build output. |
| `src/main.rs`, `src/cli.rs` | Argument parsing, startup diagnostics, and terminal eligibility. |
| `src/document.rs` | Opening files, serializing source, resolving save paths, committing writes, and detecting changes on disk. |
| `src/app.rs` | Editor buffer, modes, key routing, save, find and reload prompts, Markdown-aware Enter, clipboard, and quit decisions. |
| `src/clipboard.rs` | `pbcopy` wrapper behind a trait so tests can substitute a fake. |
| `src/ui.rs` | Terminal lifecycle, panic hook, polling loop, drawing, and rendered preview. |

## Review focus

| Failure mode | Owning check |
| --- | --- |
| Invalid UTF-8, a missing viewer file, or a directory, with redirected I/O | Task 2 verifies the file error takes precedence over the terminal check. |
| A file appears after a named draft opens | Task 2 verifies creation fails and preserves the other file. |
| A confirmed overwrite target changes before the write | Task 2 verifies the commit requires a fresh choice. |
| Save As to the active file under another spelling | Task 2 verifies an in-place ticket with no overwrite prompt (B9). |
| New files are created owner-only, or a save isn't durable | Task 2 verifies umask-based permissions and the sync before persist (B4, B10). |
| Quit → Save → Esc, or a write failure during quit | Task 3 verifies the editor stays open with the draft. |
| A macOS multiline paste collapses into one line | Task 3 verifies `\r` normalization (B2). |
| Keys edit a hidden buffer in Preview, or focus is lost after resize | Task 3 verifies layout-derived focus (B6). |
| An agent rewrites the file while it is open | Task 3 verifies auto-reload when the buffer is clean, and the badge plus conflict when it's dirty (VX-01). |
| Wrapped Markdown scrolls after a resize, and preview keys can't write | Tasks 3 and 4 test key routing and viewport bounds. |
| A panic leaves the shell in raw mode | Task 4 verifies the panic hook restores the terminal (B5). |

## Task 1 — Establish the crate and CLI contract ✅

**Status:** Implemented in `src/main.rs` and `src/cli.rs` before this review. `cargo test` passes 2 tests, and `cargo run -- --help` exits 0. The parser also accepts `-h`, and `--` to open a file whose name starts with `-`. Only B17 remains.

**Files:** `Cargo.toml`, `Cargo.lock`, `.gitignore`, `src/main.rs`, `src/cli.rs`. Unit tests sit beside the parser.

**Interface:** `parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Launch, String>`, with `Launch::Help`, `Launch::Version`, `Launch::Edit(Option<PathBuf>)`, and `Launch::View(PathBuf)`. Derive `Debug`, `PartialEq`, and `Eq` for `Launch`. The iterator starts after the executable name. Expose cross-module interfaces with `pub(crate)` throughout the crate.

- [x] Initialize the binary with `rtk proxy cargo init --bin --name mdedit --vcs none .`. Start with Rust edition 2024. Retain the existing documentation, ignore `/target`, and keep the binary lockfile.
- [x] Add `parse_launch_modes` and `reject_invalid_arguments`, then run `rtk proxy cargo test cli::tests` and see them fail before the parser exists.
- [x] Implement the parser over OS-native arguments and print the supported commands from `--help`. Route argument errors to stderr with a nonzero exit.
- [x] Run `rtk proxy cargo test cli::tests` and `rtk proxy cargo run -- --help`.
- [x] Add `rust-version = "1.88"` to `[package]`, because Ratatui 0.30 and `tui-markdown` 0.3 require it.
- [x] (B17) Add `Launch::Version` for `-V` and `--version`. It prints `mdedit <CARGO_PKG_VERSION>`. Assert `parse_args(["--version".into()]) == Ok(Launch::Version)`. List the flag in `USAGE`, along with a one-line summary of the key map and `Ctrl+G` for help.

## Task 2 — Open and save documents safely ✅

**Files:** Create `src/document.rs`. Update `src/main.rs`. Put temporary-directory tests in `src/document.rs`. `tempfile` is already a runtime dependency.

**Interfaces:**

```rust
impl Document {
    fn open(launch_dir: PathBuf, path: Option<PathBuf>, allow_create: bool) -> io::Result<Self>;
    fn launch_dir(&self) -> &Path;
    fn path(&self) -> Option<&Path>;            // canonical, used for I/O
    fn display_path(&self) -> Option<String>;   // as typed, `~`-abbreviated (B16)
    fn saved_source(&self) -> &str;
    fn prepare_save(&self, target: &Path) -> io::Result<SavePreparation>;
    fn commit_save(&mut self, ticket: SaveTicket, source: &str) -> io::Result<()>;
    fn disk_state(&self) -> DiskState;          // VX-01
    fn reload(&mut self) -> io::Result<()>;     // VX-01
}
fn resolve_prompt_path(base: &Path, input: &str, home: Option<&Path>) -> io::Result<PathBuf>;
enum SavePreparation { Ready(SaveTicket), ConfirmOverwrite(SaveTicket) }
enum DiskState { Unchanged, Changed, Missing }
```

`SaveTicket` carries the resolved destination and its expected state, which is either absent or matching captured bytes. Keep its fields private to the document module. `disk_state` checks a cached `(mtime, len)` first. It reads and compares the bytes only when the metadata differs, so the 250 ms poll stays cheap.

- [x] Write tests with the fixtures and exact assertions below. **Every fixture starts with `let root = tempdir()?.path().canonicalize()?;`** (B3). Run `rtk proxy cargo test document::tests` and see the document API missing, or the cases failing against stubs.

  | Test | Fixture and assertion |
  | --- | --- |
  | `opens_relative_and_named_drafts` | Resolve `notes.md` inside the fixture project. For an absent path with an existing parent, assert an empty source and no file on disk until commit. |
  | `resolves_prompt_paths` | Use a fixture directory as the injected home. Check `other folder/a.md`, an absolute destination, and `~/a.md`. Check that an empty input and a missing parent return errors. Keep a supplied name without an extension as typed. Assert the leaf's spelling, including spaces, is kept while the parent is canonicalized (B15). |
  | `moves_association_after_success` | Save `old.md` to `other folder/new.md`. Assert `doc.path() == Some(new.as_path())`, that a second save updates the new file, and that the old file keeps its original bytes. |
  | `save_as_same_file_is_in_place` | (B9) Open `notes.md`. Call `prepare_save` with `./notes.md` and with a symlink to it. Assert `Ready`, not `ConfirmOverwrite`, and that an external change to the file still produces a conflict on commit. |
  | `rejects_stale_and_new_file_collisions` | Replace or remove the active file after open. Separately, create a file at a named draft's path before its first save. In both cases assert failure, keep the external bytes if present, and keep the document association. |
  | `rechecks_confirmed_overwrite` | Capture a confirmation for a separate file, change its contents, then commit the ticket. Assert an error and that the intervening content survives. Repeat with matching bytes and assert the replacement succeeds. |
  | `retains_text_and_permissions` | Round-trip Unicode with LF and CRLF, with and without a trailing LF. Assert an untouched mixed-ending file keeps its exact bytes. Edit a uniform CRLF file and assert the output stays CRLF. Replace a file with mode `0640` and assert its permission bits. (B4) Create a new file through `commit_save` and assert that its `0o077` bits equal those of a file made with `File::create` in the same directory. |
  | `round_trips_bom` | (B11) Open a file that starts with `EF BB BF`. Assert `saved_source()` doesn't start with `\u{FEFF}`. Edit it, save, and assert the output starts with the BOM. |
  | `writes_symlink_target` | Open a symlink to a regular file. Assert a save updates the target and `symlink_metadata` still reports a link. Assert `display_path` shows the link name. Assert an error for a broken link. |
  | `detects_disk_changes` | (VX-01) Open a file and assert `Unchanged`. Rewrite it with different bytes and assert `Changed`. After `reload()`, assert the new source and `Unchanged`. Delete the file and assert `Missing`. Touch the file without changing its bytes and assert `Unchanged`. |
  | `rejects_invalid_view_targets` | Call `Document::open` with `allow_create = false` for a missing file, a file containing byte `0xff`, and a directory. Assert errors. (B14) Also assert that `allow_create = true` rejects a directory and a path whose parent is missing. |

- [x] Implement opening and path resolution. Canonicalize existing regular files, and the parent of a prospective new file, keeping the leaf as typed (B15). Accept a missing leaf only for editing. Expand a leading `~/` from the supplied home. Store the original bytes and the normalized editor source separately. Strip a leading BOM and remember it (B11). Normalize CRLF to LF for editing and apply the original line-ending policy on serialization. Keep the final empty line if the source ends in a newline. Record the display path as typed, with `$HOME` shortened to `~` (B16).
- [x] Implement prepare and commit. If the canonical target equals the active path, return the in-place ticket (B9). Use the active file's open or save bytes for current-path writes. Use an absent expectation for named drafts, even when a collision has already appeared. For a different existing target, capture its bytes before asking for confirmation. Stage the serialized source in the destination directory with `tempfile::Builder::new().prefix(".mdedit-").permissions(…)`. Copy the existing permission bits for a replacement, or use `0o666` for a new file so the umask applies (B4). Call `sync_all()` on the staged file (B10). Compare the expected state immediately before committing, then call `persist` for a replacement or `persist_noclobber` for a creation. Reuse the original bytes when the source is unchanged. Update the saved snapshot, the cached metadata and the path after success.
- [x] Known limitation, to note in `--help` or a README rather than fix: an atomic replace breaks hard links to the file and drops extended attributes.
- [x] Wire startup so the CLI opens the document before testing stdin and stdout with `IsTerminal`. Report `env::current_dir()` failures (for example, a deleted working directory) as startup errors. Print errors with the relevant path before taking over the terminal. Run `rtk proxy cargo test document::tests`. Run the binary with stdout redirected, once for a missing viewer file and once for a valid file. Expect a path error for the first and a terminal-required error for the second.

## Task 3 — Connect editing, keyboard actions, and prompts ✅

**Files:** Create `src/app.rs` and `src/clipboard.rs`. Update `Cargo.toml` and `Cargo.lock`. Put event-driven tests in `src/app.rs`.

**Interfaces:** `App::new(document: Document, read_only: bool, clipboard: Box<dyn Clipboard>) -> Self`, `App::handle_event(&mut self, event: Event, columns: u16, home: Option<&Path>)`, `App::tick(&mut self, now: Instant)` (disk polling and status expiry), `App::source(&self) -> String`, `App::should_exit(&self) -> bool`, and `App::take_preview_scroll(&mut self) -> Option<PreviewScroll>`. Define `PreviewScroll::{Up, Down, PageUp, PageDown, Top, Bottom}` and queue one intent per preview scroll event. Give `ui.rs` crate-visible access to the editor, document, layout, effective focus, prompt, status and follow state. Use the Crossterm event type re-exported by Ratatui (`ratatui::crossterm`). Consume Task 2's document and save ticket APIs. `trait Clipboard { fn copy(&mut self, text: &str) -> io::Result<()>; }`. The real implementation pipes the text into `pbcopy`. Tests use a `Vec<String>` recorder.

- [x] (B12) Add dependencies with their full feature lists:

  ```toml
  ratatui = { version = "0.30", features = ["unstable-rendered-line-info"] }
  ratatui-textarea = { version = "0.9", features = ["crossterm", "search"] }
  regex = "1"
  ```

  Ratatui's default `crossterm` feature selects Crossterm 0.29 through `ratatui-crossterm`. Bracketed paste is a default Crossterm feature. Confirm that `rtk proxy cargo tree -i crossterm` shows a single Crossterm version shared by Ratatui and the textarea. [Ratatui feature flags](https://docs.rs/crate/ratatui/latest/features), [textarea dependency manifest](https://docs.rs/crate/ratatui-textarea/latest/source/Cargo.toml)
- [x] Test with synthetic Crossterm events and temporary paths. Run `rtk proxy cargo test app::tests` to see the missing app API or failing behavior.

  | Test | Events and assertions |
  | --- | --- |
  | `first_save_uses_project_folder` | Paste `# Draft\n`, press `Ctrl+S`, assert the prompt base and the `untitled.md` suggestion, then press Enter and compare the exact bytes on disk. |
  | `save_as_cancel_retry_and_overwrite` | Press F2. Submit a missing parent and check that the draft and current path are still available. Try an existing destination and press Enter on the default Cancel. Retry, select Overwrite, and assert the destination becomes active after the write succeeds. Repeat the first step with `Ctrl+O`. |
  | `dirty_quit_choices` | Change the buffer, press `Ctrl+Q`, and exercise Save, Discard and Cancel in separate sessions. Cancel the first-save dialog after selecting Save and assert `!app.should_exit()`. Force an in-place conflict during the quit-save and assert the same. |
  | `layouts_focus_and_read_only` | At 100 columns, press F3 to enter Split and F6 to focus the preview. Shrink to 99 columns and assert Edit with Source focus (B6). Press F3 to reach Preview, then type `x` and assert the source is unchanged (B6). Repeat the cycle with `Ctrl+P` and `Ctrl+T`. In read-only mode, send a paste, F2, F3, `Ctrl+S`, `Ctrl+O`, `Ctrl+L` and `x`, and assert the source, layout and file bytes are unchanged. Then send `q` and assert `should_exit()`. |
  | `normalizes_terminal_paste` | (B2) Paste `"a\rb\r\nc\n"` and assert the source is `"a\nb\nc\n"`. |
  | `mac_key_overrides` | (B7) Type text, select a word with `Shift+←`, and press `Ctrl+C`. Assert the fake clipboard received the word and the buffer is unchanged. Press `Ctrl+X` and assert the word is removed and copied. Press `Ctrl+Z` and assert it is restored, then `Ctrl+Y` and assert it is removed again. Press `Ctrl+V` and assert there is no change in the source or cursor. With no selection, press `Ctrl+C` and assert the status hint appears and `!should_exit()`. |
  | `markdown_enter_continues_lists` | (VX-03) For `- a`, `  * a`, `3. a`, `- [x] a` and `> a`, place the cursor at the end of the line, press Enter, and assert the new line starts with `- `, `  * `, `4. `, `- [ ] ` and `> `. On a line containing only `- `, Enter leaves an empty line. One `Ctrl+Z` undoes the whole continuation. |
  | `find_moves_cursor` | (VX-04) In `"foo\nbar (x)\nbar"`, press `Ctrl+F`, type `BAR (`, and press Enter. Assert the cursor is at (1, 0) and that a regex metacharacter doesn't cause an error. Press Enter again and assert (2, 0). Search for `zzz` and assert the "No match" status. Press Esc and assert the prompt is closed and the text unchanged. |
  | `reloads_or_flags_disk_changes` | (VX-01) With a clean buffer, rewrite the file and call `tick`. Assert the source equals the new bytes and the status says "Reloaded". With a dirty buffer, rewrite it again and call `tick`. Assert the buffer is unchanged and the `changed on disk` flag is set. `Ctrl+S` reports a conflict. `Ctrl+L` then Enter on the default Cancel keeps the buffer. `Ctrl+L` then Reload replaces it and clears the dirty marker. |

- [x] Build the source buffer from lines split with `split('\n')`, keeping the last empty line, and serialize with `join("\n")`. Use the widget's selection and undo/redo. Treat bracketed paste as text after normalizing `\r\n` and `\r` to `\n` (B2). Derive the dirty marker by comparing the source with the saved source. Ignore `KeyEventKind::Release`. Route keys to the modal first, then to app shortcuts (the [key map](#key-map)), then to the effective focus (B6). The textarea receives input only when the effective focus is Source and the session isn't read-only. The path and find fields accept text and paste. Confirmations use arrow keys and Enter, with Cancel selected initially. Enable `WrapMode::WordOrGlyph` on the textarea (VX-06).
- [x] Connect first save, in-place save and Save As to the same prepare/commit flow. Use the launch directory for untitled documents and the associated path's parent for named documents. Keep the draft on failure, show the error with the relevant path, and clear the dirty marker after success. For quit-save, exit only after the commit succeeds. Route Esc to the active prompt, and return to editing when a quit-save is cancelled.
- [x] Implement `tick`. Call `document.disk_state()` at most every 250 ms and apply the VX-01 rules. Clear save-result status messages after 4 seconds. Never let a reload create an undo history entry that could restore stale content into a clean buffer. Rebuild the textarea and keep the cursor row clamped.
- [x] Run `rtk proxy cargo test app::tests` and `rtk proxy cargo test`. Expect the modal, file and parser suites to pass.

## Task 4 — Render Markdown and restore the terminal ✅

**Files:** Create `src/ui.rs`. Update `src/main.rs`, `Cargo.toml` and `Cargo.lock`. Put `TestBackend` rendering tests in `src/ui.rs`.

**Interfaces:** `run(app: App, home: Option<PathBuf>) -> io::Result<()>` and `draw(frame: &mut Frame<'_>, app: &mut App, preview: &mut Preview)`. Keep `draw` and `Preview` private to the UI module. Consume Task 3's event and state APIs. Apply a pending scroll intent during draw using the current preview height.

- [x] Add `tui-markdown = "0.3"` with its default features (VX-07). Its renderer depends on `ratatui-core`, not `ratatui`. Use `rtk proxy cargo tree -i ratatui-core` to check that the widget, the renderer and the frame share one resolved `ratatui-core`. Otherwise its `Text` won't type-check as a Ratatui `Text`. [Renderer crate dependencies](https://docs.rs/crate/tui-markdown/latest)
- [x] Add tests that draw with `TestBackend`.
  - `draws_live_preview` (B8): paste `# Unique Title\n\nsome **bold** text\n` into a draft and switch to Split. Assert the source pane shows `**bold**`. Assert the preview shows `bold` without asterisks, with `Modifier::BOLD` on those cells, and shows `Unique Title` with a heading style. Don't assert that the `#` marker is gone, because `tui-markdown` keeps it.
  - `clamps_wrapped_scroll_on_resize`: render a long line in the narrow view and scroll to its final wrapped row. Widen the viewport and assert the preview offset is within the new bounds.
  - `draws_path_prompt`: assert the base path (as a `~` display path), the prefilled filename and the Esc hint are visible.
  - `draws_status_and_badges` (VX-01, VX-05): assert `Ln 1, Col 1` and the word count in the footer. After the `changed on disk` flag is set, assert the header badge. In `--view`, assert the scroll percentage.
  - `split_preview_follows_cursor` (VX-06): in Split with a 200-line document, move the cursor to row 150. Assert the preview offset is greater than 0 and the rendered text for that region is visible.

  Run `rtk proxy cargo test ui::tests` and see the missing rendering API or failing assertions.
- [x] Draw the header (display path or `Untitled`, the dirty marker and disk badges), the source widget, the preview, the footer (shortcut hints or status) and any modal overlay, including Help, within the available terminal area. Refresh the cached styled text from `tui_markdown::from_str_with_options` when the Markdown or the preview width changes. Use the inner width for `Options::table_width`, and convert spans to owned `Cow::Owned` content before caching. Use Ratatui's wrapped `Paragraph`, and use its `line_count`, behind `unstable-rendered-line-info`, to clamp the offset to the rendered rows minus the visible rows. Apply preview scroll intents only when the effective focus is the preview. In follow mode, pin the offset to the maximum. [Paragraph wrapping and line count](https://docs.rs/ratatui/latest/ratatui/widgets/struct.Paragraph.html#method.line_count)
- [x] Wire `main` to `run` after startup validation. Call `ratatui::init()` for raw mode and the alternate screen, then enable bracketed paste. (B5) Before `init`, wrap the current panic hook in one that runs `DisableBracketedPaste` and `ratatui::restore()` first, so a panic message prints to a normal shell. (B13) Run the loop as follows. Draw. Call `event::poll(Duration::from_millis(250))`. If an event is ready, read it and dispatch it, then keep reading while `event::poll(Duration::ZERO)` is true. Call `app.tick(Instant::now())`. Apply resize events at the new width before the next draw. Disable bracketed paste and restore the terminal on clean exit and after draw or input errors. Print runtime errors after restoration.
- [x] Run `rtk proxy cargo test ui::tests` and `rtk proxy cargo test`. Expect all suites to pass.

## Task 5 — Verify the executable against the spec

**Files:** The existing crate, the [acceptance criteria](../specs/2026-11-25-mdedit-design.md#acceptance-criteria), and the extension checks below. Keep manual fixtures in a temporary directory.

- [x] Run `rtk proxy cargo fmt --all -- --check`, `rtk proxy cargo clippy --locked --all-targets -- -D warnings`, `rtk proxy cargo test --locked`, and `rtk proxy cargo build --locked --release`. Expect zero exit codes and a release executable at `target/release/mdedit`. Record `ls -lh target/release/mdedit`, and investigate if it exceeds about 15 MB (VX-07).
- [x] Smoke-test Cargo installation into a temporary prefix with `rtk proxy cargo install --locked --path . --root "$install_root"`, where `install_root` is a fresh `mktemp -d` directory. Run `"$install_root/bin/mdedit" --help` and `--version`, and expect the documented commands and the crate version.
- [ ] In macOS Terminal with the system default "F1, F2… as special keys" setting, set `mdedit_bin="$PWD/target/release/mdedit"` from the project root. Create a temporary fixture with `fixture_dir="$(mktemp -d)"` and `mkdir "$fixture_dir/other folder"`. Enter `"$fixture_dir"` before launching `"$mdedit_bin"`. Use only fixture files for the checks below. Do each check once with the F-keys (holding `Fn`) and once with the `Ctrl` aliases.
- [ ] **MD-01–MD-05** — Save a first draft, edit an existing file, create a named draft, and save into `other folder` with F2 or `Ctrl+O`. Check the bytes after each save from a second shell, and check that a new file's mode matches `touch` output in the same folder (B4). Cancel a save, decline an overwrite, try a missing parent, then repeat the external-edit and named-draft collision cases. Confirm the editor still holds the draft after each rejected write.
- [ ] **MD-06–MD-07** — Paste multiline Markdown with `Cmd+V` and confirm the lines stay separate (B2). Review unsaved text in Split and Preview, scroll with preview focus, and resize from at least 100 columns to fewer than 100. Reopen with `--view` and check scrolling plus read-only behavior. Exercise the dirty quit choices and cancel a first-save prompt reached through Quit. After a successful exit, type and run a normal shell command to check that the terminal is restored.
- [ ] **MD-08–MD-09** — Record the fixture test results for byte round-trips, BOM, permissions, symlinks and invalid viewer paths. In the terminal, confirm that a missing `--view` target and a file containing invalid UTF-8 print errors and return control to the shell with a nonzero status.
- [ ] **VX-01** — Run `"$mdedit_bin" --view plan.md`, press `G`, then append lines from a second shell with `echo '- new step' >> plan.md`. Confirm the view updates within about a second and stays at the bottom. Repeat in an edit session: with no unsaved edits it reloads, and with unsaved edits it shows `changed on disk`, `Ctrl+S` reports the conflict, and `Ctrl+L` offers a reload.
- [ ] **VX-02–VX-06** — Copy a selection with `Ctrl+C` and paste it into another app. Confirm `Ctrl+Z` and `Ctrl+Y`, list continuation on Enter, `Ctrl+F` search, the footer stats, soft wrap of a long paragraph, and that the Split preview follows the cursor through a long document.
- [ ] **B5** — Build a debug binary with a temporary `panic!` behind an environment variable, for example `MDEDIT_TEST_PANIC=1`. Trigger it and confirm the panic message prints in a usable shell without needing `reset`. Remove the hook trigger before release, or keep it `#[cfg(debug_assertions)]` only.
