# mdedit design specification

Draft for review · 2026-11-25

## Goal

Open a Markdown editor from a Mac terminal while working in a project folder. Save drafts there by default, choose a different location with Save As, and read rendered Markdown in the same terminal. The first release is a single Rust executable that handles one local UTF-8 document per invocation.

## Approaches considered

- **Integrated Rust TUI.** An editor widget, a Markdown renderer, and a shared document buffer give Save As and live preview consistent behavior. The app owns terminal input, document state, and disk writes. This is the proposed approach.
- **Launcher for an existing editor and Markdown pager.** A launcher can reuse a preferred editor and get file editing working quickly. Each program owns its shortcuts and file lifecycle, and the pager would normally see the saved file on disk.

## CLI

| Command | Behavior |
| --- | --- |
| `mdedit` | Open a blank draft. The first save defaults to the shell's current directory. |
| `mdedit notes.md` | Open `notes.md` for editing. If the file is absent and its parent exists, open a named draft and create the file on the first save. |
| `mdedit --view README.md` | Open an existing file in read-only rendered view. |
| `mdedit --help` | Print usage and exit. |

The app captures the launch directory once. CLI file paths may be absolute or relative to that directory. Invalid arguments, missing input for `--view`, unreadable paths, directories passed as files, and invalid UTF-8 produce an error on stderr and a nonzero exit before entering the TUI. Interactive sessions require a terminal for input and output.

## Editor and viewer

The editable session starts with the source pane filling the terminal. The header shows the active path or `Untitled` and a marker for unsaved edits. The footer shows the active shortcuts or the latest save result. Arrow keys move the cursor, and the editor supports selection, undo, redo, and multiline terminal paste.

| Shortcut | Action |
| --- | --- |
| `Ctrl+S` | Save the active document. |
| `F2` | Open Save As. |
| `F3` | Cycle through Edit, Split, and Preview. |
| `F6` | Move focus between the source and preview panes in Split. |
| `Ctrl+Q` | Quit. If there are unsaved edits, offer Save, Discard, and Cancel. |
| `Esc` | Dismiss the active prompt. |

Split places the editable source and scrollable preview side by side, with focus initially on the source. Below 100 terminal columns, `F3` toggles Edit and Preview. A resize that makes an active Split too narrow switches to Edit. Preview uses the current buffer, so edits appear before saving. Up, Down, Page Up, and Page Down scroll when the preview has focus. `--view` starts in full-width Preview and offers scrolling and quitting.

The renderer displays headings, emphasis, lists, links, tables, and code blocks as styled terminal text. Image syntax displays a text description. [tui-markdown documentation](https://docs.rs/tui-markdown/latest/tui_markdown/)

## Save behavior

| Situation | Result |
| --- | --- |
| Save an existing document | Write to the active file. |
| Save a named draft | Create its designated file. |
| Save an untitled draft | Prompt for a path, prefilled with `untitled.md` in the launch directory. |
| Save As | Prompt for a path, prefilled with the current filename and based in its parent directory. For an untitled draft, use `untitled.md` and the launch directory. A successful save makes the destination the active file for subsequent saves. |

The prompt shows the base directory. It accepts a filename, a path relative to that base, an absolute path, or a path beginning with `~/`. The destination's parent must already exist. The entered filename is used as supplied, including its extension if present. `Enter` submits and `Esc` cancels. Choosing the current file uses the ordinary Save checks. Choosing another existing file opens an overwrite confirmation with Cancel selected by default.

Associate existing files with their resolved paths. If the user selects a symlink, use its regular-file target and preserve the link. A broken symlink produces a path error.

Immediately before replacing an active file, compare its current bytes with the last successful open or save. If the file has changed or disappeared, report the conflict and keep the draft available for Save As. For a confirmed overwrite of a separate file, check the bytes observed when asking for confirmation. A changed destination requires a fresh choice. Use a temporary file in the destination directory and atomically replace the file after validation, preserving its permission bits. Use a no-clobber commit for a new file so an intervening file creation produces a conflict. [Temporary file persistence](https://docs.rs/tempfile/latest/tempfile/struct.NamedTempFile.html)

Commit the new path and clear the unsaved marker only after the write succeeds. Cancellation, invalid paths, and disk errors keep edits in memory and report an actionable message where applicable. Quit with Save follows the same save flow and exits after success. Quit with Discard exits immediately after that choice, and Cancel returns to the session.

Keep Markdown source as UTF-8. Saving an unedited existing document preserves its bytes. After editing, preserve CRLF when the source consistently used CRLF and use LF otherwise. Preserve the final newline as part of the editable text.

## Implementation boundaries

- **Terminal and commands.** Use Ratatui and Crossterm for layout, raw keyboard input, bracketed paste, and terminal restoration. Use one synchronous event loop. While a prompt is open, route input to it. Otherwise handle app shortcuts before handing input to the focused pane. Restore the terminal on normal exit and application errors. [Ratatui documentation](https://docs.rs/ratatui/latest/ratatui/), [Crossterm events](https://docs.rs/crossterm/latest/crossterm/event/)
- **Editing and rendering.** Use `ratatui-textarea` for the source buffer and `tui-markdown` for both preview layouts and `--view`. Generate the preview from the in-memory Markdown and refresh it when the source or preview width changes. [Editor widget](https://github.com/ratatui/ratatui-textarea), [terminal renderer](https://docs.rs/tui-markdown/latest/tui_markdown/)
- **Document and file I/O.** Track the launch directory, associated path, and last saved content. Use Rust paths and filesystem APIs with same-directory temporary file persistence. Keep path resolution and save operations callable independently of the terminal so temporary-directory fixtures can exercise them. Cargo builds and installs the executable.

## Acceptance criteria

| ID | Check |
| --- | --- |
| MD-01 | From a temporary project directory, run `mdedit`, type Markdown, press `Ctrl+S`, and accept the suggested path. The content is saved as `untitled.md` in that directory. |
| MD-02 | Open an existing file by relative path and save an edit in place. Repeat with an absent filename and verify that the file appears on the first save. |
| MD-03 | Use `F2` to save into another existing directory whose path contains spaces. The destination becomes active, and the next `Ctrl+S` updates it. Verify the previous file still contains its previous saved bytes. |
| MD-04 | Cancel a save prompt, decline an overwrite, and attempt a save to a missing parent. Verify that the buffer stays editable, the active path still identifies the prior document, and the original disk contents are intact. |
| MD-05 | Change an open file from another shell and attempt an in-place save. Verify the conflict and save the draft to a separate path with `F2`. Repeat with a file that appears at a named draft's destination before its first save. |
| MD-06 | Preview unsaved edits, move focus to scroll the Split preview, and resize below 100 columns. Open the saved document with `--view` and verify rendering, scrolling, and read-only behavior. |
| MD-07 | Exercise Save, Discard, and Cancel on quit with unsaved changes, including cancellation of the first-save prompt. Verify that successful exit restores normal terminal input. |
| MD-08 | Round-trip Markdown with Unicode, LF and CRLF, and files with and without a final newline. Verify that overwriting keeps file permission bits and that saving through a symlink keeps the link. |
| MD-09 | Launch the viewer with a missing or invalid UTF-8 file. Verify the path error, nonzero exit status, and normal terminal input. |

Automate filesystem cases with temporary-directory fixtures. Check shortcut delivery, paste, resize, and terminal restoration in macOS Terminal.
