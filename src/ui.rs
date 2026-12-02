//! Terminal lifecycle, the polling event loop, and drawing.

use std::{
    borrow::Cow,
    io::{self, stdout},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use ratatui::{
    Frame,
    crossterm::{
        event::{self, DisableBracketedPaste, EnableBracketedPaste},
        execute,
    },
    layout::{Constraint, Layout as Split, Position, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};

use crate::{
    app::{App, ConfirmKind, FindField, Focus, Layout, LineField, PreviewScroll, Prompt},
    diff::LineTag,
    document::{DiskState, abbreviate},
    editing,
    navigator::{NavTab, Navigator},
    picker::FilePicker,
};

const HELP: &[(&str, &str)] = &[
    ("Ctrl+S", "Save"),
    ("F2 · Ctrl+O", "Save As"),
    ("F3 · Ctrl+P", "Cycle Edit / Split / Preview"),
    ("F6 · Ctrl+T", "Switch focus in Split"),
    ("Ctrl+Z / Ctrl+Y", "Undo / Redo"),
    ("Ctrl+C / Ctrl+X", "Copy / Cut to the macOS clipboard"),
    ("Cmd+V", "Paste"),
    ("Ctrl+W / Ctrl+Delete", "Delete previous / next word"),
    ("Ctrl+U / Ctrl+K", "Delete to line start / end"),
    ("Ctrl+↑ / Ctrl+↓", "Move the line up / down (also Ctrl+D ↑ / ↓)"),
    ("Tab / Shift+Tab", "Indent / outdent the line or selection"),
    ("Ctrl+A / Ctrl+E · Ctrl+← →", "Line start/end · word jumps"),
    ("Ctrl+F", "Find & Replace (Tab switches field)"),
    ("Ctrl+R / Ctrl+Shift+R", "Replace current / replace all"),
    ("Ctrl+D b i c s l", "Bold · italic · code · strikethrough · link (source focus)"),
    ("Ctrl+D h / Ctrl+D H", "Heading promote / demote"),
    ("Ctrl+D x", "Tick or untick the task on this line"),
    (
        "F5 · Ctrl+N",
        "Navigator, or follow the link under the cursor",
    ),
    ("F4 · Ctrl+B", "File picker (typing filters, Enter opens or creates)"),
    ("] [", "Next / previous change (preview focus, --view)"),
    ("Ctrl+L", "Reload from disk"),
    ("Ctrl+Q", "Quit"),
    ("Esc", "Dismiss prompt"),
    ("↑↓ PgUp PgDn Home End", "Scroll the preview when focused"),
    (
        "Navigator: Tab ↑↓ Enter",
        "Switch tab · select · jump; typing filters",
    ),
    (
        "Navigator: Space/x · d",
        "Tick a task · mark all changes seen",
    ),
    (
        "--view: j k b Space g G",
        "Scroll; G follows the end of the file",
    ),
    (
        "--view: o t c · f",
        "Outline · Tasks · Changes · File picker",
    ),
    ("--view: q · Esc", "Quit the viewer"),
];

/// A renderer-internal code-fence marker reserved for preview rendering.
const CODE_FENCE_MARKER: &str = "\u{E000}";

/// A renderer-internal heading marker, stripped after rendering.
const HEADING_MARKER: char = '\u{E001}';

/// The preview's small visual vocabulary for Markdown source code.
///
/// Fenced code is intentionally rendered as a single consistent terminal block.
/// A basic command preview should not depend on a syntax highlighter recognizing
/// the fence language.
#[derive(Clone, Copy, Debug)]
struct PreviewStyle;

impl tui_markdown::StyleSheet for PreviewStyle {
    fn code(&self) -> Style {
        Style::new().fg(Color::LightGreen).bg(Color::Black)
    }

    fn code_block_fence(&self) -> &str {
        CODE_FENCE_MARKER
    }

    fn heading_marker(&self, level: u8) -> &str {
        match level {
            1 => "\u{E001}#",
            2 => "\u{E001}##",
            3 => "\u{E001}###",
            4 => "\u{E001}####",
            5 => "\u{E001}#####",
            _ => "\u{E001}######",
        }
    }
}

/// Cached rendered Markdown plus the preview viewport.
struct Preview {
    home: Option<PathBuf>,
    source: Option<String>,
    width: u16,
    text: Text<'static>,
    /// Checked and total task items.
    tasks: (usize, usize),
    /// Rendered line index of each heading, in document order.
    headings: Vec<usize>,
    offset: usize,
    max_offset: usize,
    /// The buffer `offset` belongs to, and the saved offsets of the others.
    key: Option<PathBuf>,
    offsets: std::collections::HashMap<Option<PathBuf>, usize>,
}

impl Preview {
    fn new(home: Option<PathBuf>) -> Self {
        Self {
            home,
            source: None,
            width: 0,
            text: Text::default(),
            tasks: (0, 0),
            headings: Vec::new(),
            offset: 0,
            max_offset: 0,
            key: None,
            offsets: std::collections::HashMap::new(),
        }
    }

    fn refresh(&mut self, source: &str, width: u16) {
        if self.width == width && self.source.as_deref() == Some(source) {
            return;
        }
        let options = tui_markdown::Options::new(PreviewStyle).table_width(width);
        let text = decorate_code_blocks(
            owned_text(tui_markdown::from_str_with_options(source, &options)),
            width,
        );
        let (text, headings) = mark_headings(text);
        self.text = text;
        self.headings = headings;
        let tasks = crate::outline::parse(source).tasks;
        self.tasks = (tasks.iter().filter(|t| t.checked).count(), tasks.len());
        self.source = Some(source.to_owned());
        self.width = width;
    }

    fn percent(&self) -> usize {
        if self.max_offset == 0 {
            100
        } else {
            self.offset * 100 / self.max_offset
        }
    }
}

fn owned_text(text: Text<'_>) -> Text<'static> {
    Text {
        alignment: text.alignment,
        style: text.style,
        lines: text
            .lines
            .into_iter()
            .map(|line| Line {
                style: line.style,
                alignment: line.alignment,
                spans: line
                    .spans
                    .into_iter()
                    .map(|span| Span {
                        style: span.style,
                        content: Cow::Owned(span.content.into_owned()),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Strip heading markers and return the rendered line index of each heading, in order.
/// The marker follows any list or quote prefix, so look in every span.
fn mark_headings(mut text: Text<'static>) -> (Text<'static>, Vec<usize>) {
    let mut headings = Vec::new();
    for (i, line) in text.lines.iter_mut().enumerate() {
        if let Some(span) = line
            .spans
            .iter_mut()
            .find(|span| span.content.contains(HEADING_MARKER))
        {
            span.content = Cow::Owned(span.content.replacen(HEADING_MARKER, "", 1));
            headings.push(i);
        }
    }
    (text, headings)
}

/// Rows the first `lines` occupy once wrapped to `width`.
fn wrapped_rows(lines: &[Line<'static>], width: u16) -> usize {
    Paragraph::new(Text::from(lines.to_vec()))
        .wrap(Wrap { trim: false })
        .line_count(width)
}

/// Render fenced code as a padded terminal panel that spans the preview width.
///
/// `tui-markdown` retains fence lines in its output. The private marker lets us
/// distinguish those generated lines from literal text in the source document.
/// The opening fence becomes a label row (the fence language, if any), the
/// closing fence becomes bottom padding, and blank lines just before the closing
/// fence are dropped so the panel hugs its content.
fn decorate_code_blocks(text: Text<'static>, width: u16) -> Text<'static> {
    let width = usize::from(width);
    let mut lines = Vec::with_capacity(text.lines.len());
    let mut code: Option<Vec<Line<'static>>> = None;

    for mut line in text.lines {
        let rendered = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        if let Some(language) = rendered.strip_prefix(CODE_FENCE_MARKER) {
            match code.take() {
                None => {
                    let label = Line::from(Span::styled(
                        format!(" {}", language.trim()),
                        Style::new().fg(Color::DarkGray),
                    ));
                    lines.push(code_panel_line(label, width));
                    code = Some(Vec::new());
                }
                Some(mut body) => {
                    while body.last().is_some_and(|l| l.width() == 0) {
                        body.pop();
                    }
                    lines.extend(body.into_iter().map(|l| code_body_line(l, width)));
                    lines.push(code_panel_line(Line::default(), width));
                }
            }
            continue;
        }

        match &mut code {
            Some(body) => {
                line.style = Style::default();
                body.push(line);
            }
            None => lines.push(line),
        }
    }
    // An unclosed fence still renders as a panel.
    if let Some(body) = code {
        lines.extend(body.into_iter().map(|l| code_body_line(l, width)));
    }

    Text { lines, ..text }
}

/// Indent a line of code by one column inside the panel.
fn code_body_line(mut line: Line<'static>, width: usize) -> Line<'static> {
    line.spans.insert(0, Span::raw(" "));
    code_panel_line(line, width)
}

/// Paint a code line onto the panel and pad it to the full preview width.
fn code_panel_line(mut line: Line<'static>, width: usize) -> Line<'static> {
    for span in &mut line.spans {
        span.style = code_panel_style(span.style.fg.is_none()).patch(span.style);
        span.style.bg = Some(Color::Black);
    }
    let used = line.width();
    if used < width {
        line.spans.push(Span::styled(
            " ".repeat(width - used),
            Style::new().bg(Color::Black),
        ));
    }
    line.style = Style::new().bg(Color::Black);
    line
}

fn code_panel_style(needs_foreground: bool) -> Style {
    let style = Style::new().bg(Color::Black);
    if needs_foreground {
        style.fg(Color::LightGreen)
    } else {
        style
    }
}

// ----- terminal lifecycle -----

fn restore_terminal() {
    let _ = execute!(stdout(), DisableBracketedPaste);
    ratatui::restore();
}

/// (B5) Restore the terminal before the default hook prints the panic message.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        previous(info);
    }));
}

pub(crate) fn run(mut app: App, home: Option<PathBuf>) -> io::Result<()> {
    install_panic_hook();
    let mut terminal = ratatui::try_init()?;
    if let Err(e) = execute!(stdout(), EnableBracketedPaste) {
        restore_terminal();
        return Err(e);
    }
    let size = match terminal.size() {
        Ok(size) => size,
        Err(e) => {
            restore_terminal();
            return Err(e);
        }
    };
    app.handle_event(
        ratatui::crossterm::event::Event::Resize(size.width, size.height),
        size.width,
        home.as_deref(),
    );
    let result = event_loop(&mut terminal, &mut app, home);
    restore_terminal();
    if result.is_ok() && app.should_exit() {
        app.remove_recovery_files();
    }
    result
}

fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    home: Option<PathBuf>,
) -> io::Result<()> {
    #[cfg(debug_assertions)]
    if std::env::var_os("MDEDIT_TEST_PANIC").is_some() {
        panic!("MDEDIT_TEST_PANIC is set; testing terminal restoration");
    }
    let mut preview = Preview::new(home.clone());
    loop {
        terminal.draw(|frame| draw(frame, app, &mut preview))?;
        if app.should_exit() {
            return Ok(());
        }
        // (B13) Poll so the file watcher runs, then drain queued events before redrawing.
        if event::poll(Duration::from_millis(250))? {
            loop {
                let event = event::read()?;
                let columns = terminal.size()?.width;
                app.handle_event(event, columns, home.as_deref());
                if app.should_exit() || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        app.tick(Instant::now());
        if app.should_exit() {
            return Ok(());
        }
    }
}

// ----- drawing -----

fn pane_block(title: &str, focused: bool, highlight: bool) -> Block<'static> {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "));
    if highlight && focused {
        block.border_style(Style::new().fg(Color::Cyan))
    } else {
        block.border_style(Style::new().fg(Color::DarkGray))
    }
}

fn draw(frame: &mut Frame<'_>, app: &mut App, preview: &mut Preview) {
    let [header, body, footer] = Split::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    let source = app.source();
    let focus = app.focus();
    let split = app.layout() == Layout::Split;
    let (source_area, preview_area) = match app.layout() {
        Layout::Edit => (Some(body), None),
        Layout::Preview => (None, Some(body)),
        Layout::Split => {
            let [left, right] = Split::horizontal([Constraint::Percentage(50); 2]).areas(body);
            (Some(left), Some(right))
        }
    };

    draw_header(frame, header, app);
    if let Some(area) = source_area {
        let block = pane_block("Source", focus == Focus::Source, split);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(&app.editor, inner);
    }
    let scrolls: Vec<PreviewScroll> = std::iter::from_fn(|| app.take_preview_scroll()).collect();
    if let Some(area) = preview_area {
        let block = pane_block("Preview", focus == Focus::Preview, split);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        draw_preview(frame, inner, app, preview, &source, &scrolls);
    }
    draw_footer(frame, footer, app, preview, &source);
    match app.prompt() {
        Some(Prompt::Navigator(nav)) => draw_navigator(frame, app, nav),
        Some(Prompt::Files(p)) => draw_files(frame, p),
        Some(prompt) => draw_prompt(frame, prompt, &app.source(), preview.home.as_deref()),
        None => {}
    }
}

fn draw_preview(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    preview: &mut Preview,
    source: &str,
    scrolls: &[PreviewScroll],
) {
    let key = app.document.path().map(Path::to_path_buf);
    if preview.key != key {
        let old = std::mem::replace(&mut preview.key, key.clone());
        preview.offsets.insert(old, preview.offset);
        preview.offset = preview.offsets.get(&key).copied().unwrap_or(0);
    }
    preview.refresh(source, area.width);
    let paragraph = Paragraph::new(preview.text.clone()).wrap(Wrap { trim: false });
    let rows = paragraph.line_count(area.width);
    let height = area.height as usize;
    preview.max_offset = rows.saturating_sub(height);
    let page = height.saturating_sub(1).max(1);

    if app.focus() == Focus::Preview {
        for intent in scrolls {
            preview.offset = match intent {
                PreviewScroll::Up => preview.offset.saturating_sub(1),
                PreviewScroll::Down => preview.offset + 1,
                PreviewScroll::PageUp => preview.offset.saturating_sub(page),
                PreviewScroll::PageDown => preview.offset + page,
                PreviewScroll::Top => 0,
                PreviewScroll::Bottom => preview.max_offset,
                PreviewScroll::ToHeading(k) => {
                    preview.headings.get(*k).map_or(preview.offset, |&i| {
                        wrapped_rows(&preview.text.lines[..i], area.width)
                    })
                }
                PreviewScroll::ToRow(row) => {
                    let lines = app.editor.lines().len().max(1);
                    (row * rows / lines).saturating_sub(height / 2)
                }
            };
        }
        if app.follow() {
            preview.offset = preview.max_offset;
        }
    } else if app.layout() == Layout::Split {
        // (VX-06) Keep the rendered text near the cursor in view.
        let lines = app.editor.lines().len().max(1);
        let row = app.editor.cursor().0;
        let target = row * rows / lines;
        preview.offset = target.saturating_sub(height / 2);
    }
    preview.offset = preview.offset.min(preview.max_offset);
    let offset = u16::try_from(preview.offset).unwrap_or(u16::MAX);
    frame.render_widget(paragraph.scroll((offset, 0)), area);
}

fn draw_header(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let name = app.title();
    let mut spans = vec![
        Span::raw(" mdedit ").reversed(),
        Span::raw(" "),
        Span::raw(name).bold(),
    ];
    if app.is_dirty() {
        spans.push(Span::raw(" ●").fg(Color::Yellow));
    }
    let (open, unsaved) = app.buffer_counts();
    if open > 1 {
        let unsaved = if unsaved > 0 {
            format!(" · {unsaved} unsaved")
        } else {
            String::new()
        };
        spans.push(Span::raw(format!("  [{open} open{unsaved}]")).fg(Color::DarkGray));
    }
    match app.disk_badge() {
        Some(DiskState::Changed) => spans.push(
            Span::raw("  [changed on disk]")
                .fg(Color::Black)
                .bg(Color::Yellow),
        ),
        Some(DiskState::Missing) => spans.push(
            Span::raw("  [deleted on disk]")
                .fg(Color::White)
                .bg(Color::Red),
        ),
        _ => {}
    }
    let hunks = app.changes();
    if !hunks.is_empty() {
        let added: usize = hunks.iter().map(|h| h.added).sum();
        let removed: usize = hunks.iter().map(|h| h.removed).sum();
        spans.push(
            Span::raw(format!("  Δ +{added} −{removed}"))
                .fg(Color::Magenta)
                .bold(),
        );
    }
    if app.read_only() {
        spans.push(Span::raw("  read-only").fg(Color::DarkGray));
    }
    let layout = match app.layout() {
        Layout::Edit => "Edit",
        Layout::Split => "Split",
        Layout::Preview => "Preview",
    };
    frame.render_widget(Line::from(spans), area);
    frame.render_widget(
        Line::from(format!("{layout} "))
            .right_aligned()
            .fg(Color::DarkGray),
        area,
    );
}

fn draw_footer(frame: &mut Frame<'_>, area: Rect, app: &App, preview: &Preview, source: &str) {
    let left = if let Some(status) = app.status() {
        let style = if status.error {
            Style::new().fg(Color::Red).bold()
        } else {
            Style::new().fg(Color::Green)
        };
        Line::from(Span::styled(format!(" {}", status.text), style))
    } else if app.focus() == Focus::Source {
        let cursor = app.editor.cursor();
        let words = source.split_whitespace().count();
        let scratch = if app.autosave() { " · Scratch · autosave" } else { "" };
        Line::from(format!(
            " Ln {}, Col {} · {words} words{scratch}",
            cursor.0 + 1,
            cursor.1 + 1
        ))
    } else {
        let follow = if app.follow() { " · following" } else { "" };
        let (done, total) = preview.tasks;
        let tasks = if total > 0 {
            format!(" · {done}/{total} tasks")
        } else {
            String::new()
        };
        let scratch = if app.autosave() { " · Scratch · autosave" } else { "" };
        Line::from(format!(" {}%{follow}{tasks}{scratch}", preview.percent()))
    };
    let hints = if app.read_only() {
        "q quit · G follow · o outline · f files · ^G help "
    } else {
        "^S save · ^O save as · ^P layout · ^B files · ^N navigate · ^F find · ^G help · ^Q quit "
    };
    frame.render_widget(left, area);
    if area.width as usize > hints.chars().count() + 40 {
        frame.render_widget(Line::from(hints).right_aligned().fg(Color::DarkGray), area);
    }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

fn field_line<'a>(label: &'a str, field: &'a LineField) -> Line<'a> {
    Line::from(vec![
        Span::raw(label).fg(Color::DarkGray),
        Span::raw(field.text.as_str()),
    ])
}

/// A prompt's title, body lines, and the field that owns the cursor (label, field, row).
type PromptView<'a> = (
    &'a str,
    Vec<Line<'a>>,
    Option<(&'a str, &'a LineField, u16)>,
);

fn draw_prompt(
    frame: &mut Frame<'_>,
    prompt: &Prompt,
    source: &str,
    home: Option<&Path>,
) {
    let screen = frame.area();
    let width = screen.width.saturating_sub(4).min(76);
    let (title, lines, cursor): PromptView<'_> = match prompt {
        Prompt::Path { base, field, .. } => {
            let base = abbreviate(base, home);
            (
                "Save As",
                vec![
                    Line::from(vec![
                        Span::raw("Folder ").fg(Color::DarkGray),
                        Span::raw(base),
                    ]),
                    field_line("Name   ", field),
                    Line::default(),
                    Line::from("Enter save · Esc cancel · ~/ and absolute paths work")
                        .fg(Color::DarkGray),
                ],
                Some(("Name   ", field, 1)),
            )
        }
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
        Prompt::Confirm {
            kind,
            selected,
            message,
            ..
        } => {
            let mut options = Vec::new();
            for (i, label) in kind.options().iter().enumerate() {
                let span = Span::raw(format!(" {label} "));
                options.push(if i == *selected {
                    span.reversed().bold()
                } else {
                    span
                });
                options.push(Span::raw("  "));
            }
            let title = match kind {
                ConfirmKind::Quit => "Unsaved changes",
                ConfirmKind::Overwrite => "Overwrite?",
                ConfirmKind::Reload => "Reload?",
                ConfirmKind::Recover => "Recover?",
            };
            (
                title,
                vec![
                    Line::from(message.as_str()),
                    Line::default(),
                    Line::from(options),
                    Line::from("←/→ choose · Enter confirm · Esc cancel").fg(Color::DarkGray),
                ],
                None,
            )
        }
        Prompt::Navigator(_) | Prompt::Files(_) => return,
        Prompt::Help => {
            let lines = HELP
                .iter()
                .map(|(keys, action)| {
                    Line::from(vec![
                        Span::raw(format!("{keys:<24}")).bold(),
                        Span::raw(*action),
                    ])
                })
                .chain([
                    Line::default(),
                    Line::from("Any key closes this help").fg(Color::DarkGray),
                ])
                .collect();
            ("Keys", lines, None)
        }
    };
    let height = lines.len() as u16 + 2;
    let area = centered(screen, width, height);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .border_style(Color::Cyan);
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
    if let Some((label, field, row)) = cursor {
        let before: usize = field.text.chars().take(field.cursor).map(|_| 1).sum();
        let x = inner.x + (label.len() + before) as u16;
        frame.set_cursor_position(Position {
            x: x.min(inner.right().saturating_sub(1)),
            y: inner.y + row,
        });
    }
}

/// A tall overlay: optional tabs, optional filter field, a scrolling list, an optional detail pane.
#[allow(clippy::too_many_arguments)]
fn draw_list(
    frame: &mut Frame<'_>,
    title: &str,
    tabs: Option<Line<'_>>,
    filter: Option<&LineField>,
    items: Vec<Line<'_>>,
    selected: usize,
    detail: Vec<Line<'_>>,
    hint: &str,
) {
    let screen = frame.area();
    let area = centered(
        screen,
        screen.width.saturating_sub(4).min(90),
        screen.height.saturating_sub(2).max(6),
    );
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .border_style(Color::Cyan);
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let row = |y: u16| Rect {
        y,
        height: 1,
        ..inner
    };
    let mut y = inner.y;
    if let Some(tabs) = tabs {
        frame.render_widget(tabs, row(y));
        y += 1;
    }
    if let Some(field) = filter {
        frame.render_widget(field_line("Filter ", field), row(y));
        let before = field.text.chars().take(field.cursor).count() as u16;
        frame.set_cursor_position(Position {
            x: (inner.x + 7 + before).min(inner.right().saturating_sub(1)),
            y,
        });
        y += 1;
    }
    let footer_y = inner.bottom().saturating_sub(1);
    let mut list_bottom = footer_y;
    if !detail.is_empty() {
        let detail_height = (detail.len() as u16).min((footer_y.saturating_sub(y)) / 2);
        let detail_y = footer_y.saturating_sub(detail_height);
        frame.render_widget(
            Paragraph::new(detail),
            Rect {
                y: detail_y,
                height: detail_height,
                ..inner
            },
        );
        list_bottom = detail_y.saturating_sub(1);
    }
    let height = usize::from(list_bottom.saturating_sub(y));
    if items.is_empty() {
        frame.render_widget(Line::from("Nothing here").fg(Color::DarkGray), row(y));
    }
    let start = selected.saturating_sub(height.saturating_sub(1));
    for (i, line) in items.into_iter().enumerate().skip(start).take(height) {
        let line = if i == selected { line.reversed() } else { line };
        frame.render_widget(line, row(y + (i - start) as u16));
    }
    frame.render_widget(Line::from(hint).fg(Color::DarkGray), row(footer_y));
}

fn draw_files(frame: &mut Frame<'_>, picker: &FilePicker) {
    let now = std::time::SystemTime::now();
    let mut items: Vec<Line> = picker
        .visible()
        .iter()
        .map(|&i| {
            let e = &picker.entries[i];
            let mark = match picker.open.iter().find(|(p, _)| *p == e.path) {
                Some((_, true)) => Span::raw("● ").fg(Color::Yellow),
                Some((_, false)) => Span::raw("◦ "),
                None => Span::raw("  "),
            };
            let age = e
                .modified
                .and_then(|m| now.duration_since(m).ok())
                .map(|d| crate::workspace::format_age(d.as_secs()))
                .unwrap_or_default();
            Line::from(vec![
                mark,
                Span::raw(e.rel.clone()),
                Span::raw(format!("  {age}")).fg(Color::DarkGray),
            ])
        })
        .collect();
    if let Some(name) = picker.create_name() {
        items.push(Line::from(vec![
            Span::raw("+ ").fg(Color::Green),
            Span::raw(format!("Create {name}")).fg(Color::Green),
        ]));
    }
    let capped = if picker.entries.len() >= crate::workspace::MAX_FILES {
        "+"
    } else {
        ""
    };
    let title = format!("Files · {}{capped}", picker.entries.len());
    draw_list(
        frame,
        &title,
        None,
        Some(&picker.filter),
        items,
        picker.selected,
        Vec::new(),
        if picker.create_name().is_some() {
            "Enter open or create · Esc close"
        } else {
            "Enter open · Esc close"
        },
    );
}

fn tab_line(active: NavTab) -> Line<'static> {
    let mut spans = Vec::new();
    for tab in NavTab::ALL {
        let span = Span::raw(format!(" {} ", tab.label()));
        spans.push(if *tab == active {
            span.reversed().bold()
        } else {
            span
        });
        spans.push(Span::raw(" "));
    }
    Line::from(spans)
}

fn draw_navigator(frame: &mut Frame<'_>, app: &App, nav: &Navigator) {
    let outline = app.outline();
    let hunks = app.changes();
    let visible = nav.visible(&outline, &hunks);
    let items = match nav.tab {
        NavTab::Outline => visible
            .iter()
            .map(|&i| {
                let h = &outline.headings[i];
                Line::from(format!(
                    "{}{}",
                    "  ".repeat(usize::from(h.level.saturating_sub(1))),
                    h.text
                ))
            })
            .collect(),
        NavTab::Tasks => visible
            .iter()
            .map(|&i| {
                let task = &outline.tasks[i];
                let mark = if task.checked {
                    Span::raw("[x] ").fg(Color::Green)
                } else {
                    Span::raw("[ ] ")
                };
                Line::from(vec![mark, Span::raw(task.text.clone())])
            })
            .collect(),
        NavTab::Changes => visible
            .iter()
            .map(|&i| {
                let h = &hunks[i];
                let first = h.lines.first().map_or("", |(_, l)| l.as_str());
                Line::from(vec![
                    Span::raw(format!("Ln {} · ", h.row + 1)),
                    Span::raw(format!("+{}", h.added)).fg(Color::Green),
                    Span::raw(" "),
                    Span::raw(format!("−{}", h.removed)).fg(Color::Red),
                    Span::raw(format!("  {}", first.chars().take(60).collect::<String>()))
                        .fg(Color::DarkGray),
                ])
            })
            .collect(),
    };
    let detail: Vec<Line<'_>> = match (nav.tab, visible.get(nav.selected)) {
        (NavTab::Changes, Some(&i)) => hunks[i]
            .lines
            .iter()
            .take(12)
            .map(|(tag, line)| match tag {
                LineTag::Added => Line::from(format!("+ {line}")).fg(Color::Green),
                LineTag::Removed => Line::from(format!("− {line}")).fg(Color::Red),
            })
            .collect(),
        _ => Vec::new(),
    };
    let hint = match nav.tab {
        NavTab::Tasks => "Space/x toggle · Enter jump · Tab switch tab · Esc close",
        NavTab::Outline => "Enter jump · Tab switch tab · Esc close",
        NavTab::Changes => "Enter jump · d mark all seen · Tab switch tab · Esc close",
    };
    let filter = (nav.tab == NavTab::Outline).then_some(&nav.filter);
    draw_list(
        frame,
        "Navigate",
        Some(tab_line(nav.tab)),
        filter,
        items,
        nav.selected,
        detail,
        hint,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{clipboard::testing::Recorder, document::Document, document::tests::fixture};
    use ratatui::style::Modifier;
    use ratatui::{
        Terminal,
        backend::TestBackend,
        buffer::Buffer,
        crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers},
    };
    use ratatui_textarea::CursorMove;
    use std::fs;

    type R = Result<(), Box<dyn std::error::Error>>;

    struct T {
        app: App,
        preview: Preview,
        terminal: Terminal<TestBackend>,
    }

    impl T {
        fn new(
            root: &Path,
            path: Option<&str>,
            read_only: bool,
            home: Option<PathBuf>,
            w: u16,
            h: u16,
        ) -> Self {
            let doc =
                Document::open(root.to_path_buf(), path.map(PathBuf::from), !read_only).unwrap();
            let app = App::new(doc, read_only, Box::new(Recorder::default()));
            Self {
                app,
                preview: Preview::new(home),
                terminal: Terminal::new(TestBackend::new(w, h)).unwrap(),
            }
        }
        fn send(&mut self, event: Event) -> &mut Self {
            let w = self.terminal.backend().buffer().area.width;
            self.app.handle_event(event, w, None);
            self
        }
        fn key(&mut self, code: KeyCode) -> &mut Self {
            self.send(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
        }
        fn draw(&mut self) -> &Buffer {
            let (app, preview) = (&mut self.app, &mut self.preview);
            self.terminal.draw(|f| draw(f, app, preview)).unwrap();
            self.terminal.backend().buffer()
        }
        fn resize(&mut self, w: u16, h: u16) {
            self.terminal.backend_mut().resize(w, h);
            self.send(Event::Resize(w, h));
        }
    }

    fn row_text(buf: &Buffer, y: u16, xs: std::ops::Range<u16>) -> String {
        xs.map(|x| buf[(x, y)].symbol().to_string()).collect()
    }

    fn screen(buf: &Buffer) -> String {
        (0..buf.area.height)
            .map(|y| row_text(buf, y, 0..buf.area.width) + "\n")
            .collect()
    }

    /// Find `needle` within columns `xs`; returns (x, y) of its first cell.
    fn find(buf: &Buffer, xs: std::ops::Range<u16>, needle: &str) -> Option<(u16, u16)> {
        for y in 0..buf.area.height {
            let cells: Vec<String> = xs
                .clone()
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            let row: String = cells.concat();
            if let Some(byte) = row.find(needle) {
                // Cells here are single-width ASCII in the asserted regions.
                let col = row[..byte].chars().count() as u16;
                return Some((xs.start + col, y));
            }
        }
        None
    }

    #[test]
    fn draws_live_preview() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false, None, 120, 20);
        t.send(Event::Paste(
            "# Unique Title\n\nsome **bold** text\n".into(),
        ))
        .key(KeyCode::F(3));
        assert_eq!(t.app.layout(), Layout::Split);
        let buf = t.draw().clone();
        assert!(find(&buf, 0..60, "**bold**").is_some(), "{}", screen(&buf));
        let (x, y) = find(&buf, 60..120, "some bold text").expect("rendered preview");
        assert!(buf[(x + 5, y)].modifier.contains(Modifier::BOLD));
        assert!(!buf[(x, y)].modifier.contains(Modifier::BOLD));
        let (hx, hy) = find(&buf, 60..120, "Unique Title").expect("heading");
        let cell = &buf[(hx, hy)];
        assert!(
            cell.modifier != Modifier::empty() || cell.fg != Color::Reset,
            "heading is styled"
        );
        Ok(())
    }

    #[test]
    fn renders_fenced_command_as_terminal_block() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false, None, 120, 20);
        t.send(Event::Paste("```sh\nastro dev --background\n```\n".into()))
            .key(KeyCode::F(3));

        let buf = t.draw().clone();
        let (x, y) =
            find(&buf, 60..120, "astro dev --background").expect("command in the rendered preview");
        assert!(find(&buf, 60..120, " sh").is_some(), "{}", screen(&buf));
        assert!(find(&buf, 60..120, "```").is_none(), "{}", screen(&buf));
        assert_ne!(buf[(x, y)].fg, Color::Reset);
        assert_eq!(buf[(x, y)].bg, Color::Black);
        // The panel spans the whole preview width, not just the text.
        assert_eq!(buf[(118, y)].bg, Color::Black);
        Ok(())
    }

    #[test]
    fn renders_unlabeled_fence_as_padded_panel() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false, None, 120, 20);
        t.send(Event::Paste(
            "Run:\n\n```\nastro dev --background\n\n```\n\nafter\n".into(),
        ))
        .key(KeyCode::F(3));

        let buf = t.draw().clone();
        let (_, y) = find(&buf, 60..120, "astro dev --background").expect("command");
        let (_, after) = find(&buf, 60..120, "after").expect("text after the block");
        // Label row above, one padding row below, then the paragraph gap.
        assert_eq!(buf[(62, y - 1)].bg, Color::Black, "{}", screen(&buf));
        assert_eq!(buf[(62, y + 1)].bg, Color::Black, "{}", screen(&buf));
        assert_eq!(buf[(62, y + 2)].bg, Color::Reset, "{}", screen(&buf));
        assert_eq!(after, y + 3, "{}", screen(&buf));
        assert!(find(&buf, 60..120, "▸").is_none(), "{}", screen(&buf));
        Ok(())
    }

    #[test]
    fn clamps_wrapped_scroll_on_resize() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("long.md"), "word ".repeat(200))?;
        let mut t = T::new(&root, Some("long.md"), true, None, 30, 10);
        t.key(KeyCode::End);
        t.draw();
        assert!(t.preview.offset > 0);
        assert_eq!(t.preview.offset, t.preview.max_offset);
        t.key(KeyCode::Up);
        t.draw();
        let before = t.preview.offset;
        assert!(before > 0 && !t.app.follow());
        t.resize(200, 10);
        t.draw();
        assert!(t.preview.offset <= t.preview.max_offset);
        assert!(t.preview.offset < before);
        Ok(())
    }

    #[test]
    fn draws_path_prompt() -> R {
        let (_g, root) = fixture()?;
        let project = root.join("project");
        fs::create_dir(&project)?;
        let mut t = T::new(&project, None, false, Some(root.clone()), 100, 20);
        t.key(KeyCode::F(2));
        let text = screen(t.draw());
        assert!(text.contains("~/project"), "{text}");
        assert!(text.contains("untitled.md"), "{text}");
        assert!(text.contains("Esc cancel"), "{text}");
        Ok(())
    }

    #[test]
    fn draws_status_and_badges() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "two words\n")?;
        let mut t = T::new(&root, Some("a.md"), false, None, 120, 10);
        let text = screen(t.draw());
        assert!(text.contains("Ln 1, Col 1 · 2 words"), "{text}");

        t.send(Event::Paste("x".into()));
        fs::write(root.join("a.md"), "changed elsewhere\n")?;
        t.app.tick(Instant::now());
        let text = screen(t.draw());
        assert!(text.contains("changed on disk"), "{text}");
        assert!(text.contains("●"), "{text}");

        let mut v = T::new(&root, Some("a.md"), true, None, 80, 10);
        let text = screen(v.draw());
        assert!(text.contains("100%"), "{text}");
        assert!(text.contains("read-only"), "{text}");
        Ok(())
    }

    #[test]
    fn split_preview_follows_cursor() -> R {
        let (_g, root) = fixture()?;
        let doc: String = (0..200).map(|i| format!("line {i}\n\n")).collect();
        fs::write(root.join("long.md"), doc)?;
        let mut t = T::new(&root, Some("long.md"), false, None, 120, 30);
        t.key(KeyCode::F(3));
        t.app.editor.move_cursor(CursorMove::Jump(300, 0)); // source row 300 holds "line 150"
        let buf = t.draw().clone();
        assert!(t.preview.offset > 0);
        assert!(
            find(&buf, 60..120, "line 150").is_some(),
            "{}",
            screen(&buf)
        );
        Ok(())
    }

    #[test]
    fn help_overlay_lists_keys() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false, None, 100, 30);
        t.send(Event::Key(KeyEvent::new(
            KeyCode::Char('g'),
            KeyModifiers::CONTROL,
        )));
        let text = screen(t.draw());
        assert!(
            text.contains("Save As") && text.contains("Ctrl+Q"),
            "{text}"
        );
        t.key(KeyCode::Char('x'));
        assert!(t.app.prompt().is_none());
        assert_eq!(t.app.source(), "");
        Ok(())
    }

    #[test]
    fn jumps_preview_to_rendered_heading() -> R {
        let (_g, root) = fixture()?;
        let doc: String = (0..60).map(|i| format!("para {i}\n\n")).collect::<String>()
            + "## Target heading\n\n"
            + &"tail\n\n".repeat(20);
        fs::write(root.join("h.md"), doc)?;
        let mut t = T::new(&root, Some("h.md"), true, None, 60, 10);
        t.draw();
        t.app.jump_to_heading(0, 120);
        let buf = t.draw().clone();
        // Row 0 is the header, row 1 the pane border, row 2 the first preview row.
        assert!(
            row_text(&buf, 2, 0..60).contains("## Target heading"),
            "{}",
            screen(&buf)
        );
        assert!(
            !screen(&buf).contains('\u{E001}'),
            "marker must be stripped"
        );
        assert!(!t.app.follow());
        Ok(())
    }

    #[test]
    fn draws_navigator_outline() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("n.md"), "# One\n\n## Two\n")?;
        let mut t = T::new(&root, Some("n.md"), false, None, 100, 20);
        t.send(Event::Key(KeyEvent::new(
            KeyCode::Char('n'),
            KeyModifiers::CONTROL,
        )));
        let text = screen(t.draw());
        assert!(
            text.contains("Outline") && text.contains("One") && text.contains("  Two"),
            "{text}"
        );
        Ok(())
    }

    #[test]
    fn footer_shows_task_progress() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("p.md"), "- [x] a\n- [ ] b\n")?;
        let mut v = T::new(&root, Some("p.md"), true, None, 80, 10);
        let text = screen(v.draw());
        assert!(text.contains("1/2 tasks"), "{text}");
        Ok(())
    }

    #[test]
    fn header_shows_unseen_changes() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("d.md"), "one\n")?;
        let mut v = T::new(&root, Some("d.md"), true, None, 80, 10);
        v.app.tick(Instant::now());
        fs::write(root.join("d.md"), "one\ntwo\n")?;
        v.app.tick(Instant::now() + Duration::from_secs(1));
        let text = screen(v.draw());
        assert!(text.contains("Δ +1 −0"), "{text}");
        Ok(())
    }

    #[test]
    fn keeps_scroll_per_buffer() -> R {
        let (_g, root) = fixture()?;
        let long = "word ".repeat(400);
        fs::write(root.join("a.md"), &long)?;
        fs::write(root.join("b.md"), &long)?;
        let mut t = T::new(&root, Some("a.md"), true, None, 40, 10);
        t.app
            .add_buffer(Document::open(root.clone(), Some("b.md".into()), false)?);
        t.key(KeyCode::PageDown);
        t.draw();
        let a_offset = t.preview.offset;
        assert!(a_offset > 0);
        t.app.open_path(&root.join("b.md"))?;
        let text = screen(t.draw());
        assert_eq!(t.preview.offset, 0);
        assert!(text.contains("[2 open]"), "{text}");
        t.app.open_path(&root.join("a.md"))?;
        t.draw();
        assert_eq!(t.preview.offset, a_offset);
        Ok(())
    }

    #[test]
    fn help_lists_v2_keys() -> R {
        let (_g, root) = fixture()?;
        let mut t = T::new(&root, None, false, None, 100, 40);
        t.send(Event::Key(KeyEvent::new(
            KeyCode::Char('g'),
            KeyModifiers::CONTROL,
        )));
        let text = screen(t.draw());
        for needle in ["Ctrl+N", "Ctrl+B", "Space/x", "] ["] {
            assert!(text.contains(needle), "{needle} missing:\n{text}");
        }
        Ok(())
    }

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

    #[test]
    fn footer_shows_scratch_autosave_in_preview() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "two words\n")?;
        let mut t = T::new(&root, Some("a.md"), false, None, 120, 10);
        t.app.enable_autosave();
        t.send(Event::Key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE)));
        t.send(Event::Key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE)));
        let text = screen(t.draw());
        assert!(text.contains("Scratch · autosave"), "{text}");
        assert!(text.contains('%'), "{text}");
        Ok(())
    }

    #[test]
    fn file_picker_hint_mentions_create_only_when_it_can() -> R {
        let (_g, root) = fixture()?;
        fs::write(root.join("a.md"), "x\n")?;
        let mut t = T::new(&root, Some("a.md"), false, None, 120, 20);
        t.send(Event::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)));
        let text = screen(t.draw());
        assert!(!text.contains("Enter open or create"), "{text}");
        for c in "idea".chars() {
            t.send(Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)));
        }
        let text = screen(t.draw());
        assert!(text.contains("Enter open or create · Esc close"), "{text}");
        Ok(())
    }
}
