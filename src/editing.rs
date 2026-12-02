//! Pure text rules for v3 editing commands. No terminal or widget types here.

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
    let off = off.min(source.len());
    let off = (0..=off).rev().find(|&i| source.is_char_boundary(i)).unwrap_or(0);
    let prefix = &source[..off];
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

/// Byte offsets (open `[`, closing `]`, end) of the `[label](dest)` spanning `off`, on `off`'s line.
fn link_span(source: &str, off: usize) -> Option<(usize, usize, usize)> {
    let line_start = source[..off].rfind('\n').map_or(0, |i| i + 1);
    let line_end = source[off..].find('\n').map_or(source.len(), |i| off + i);
    let line = &source[line_start..line_end];
    let rel = off.saturating_sub(line_start).min(line.len());
    let open = line[..rel].rfind('[')?;
    let close = open + line[open..].find(']')?;
    if !line[close..].starts_with("](") {
        return None;
    }
    let paren = close + 2;
    let end = line[paren..].find(')').map(|i| paren + i + 1)?;
    if rel > end {
        return None;
    }
    Some((line_start + open, line_start + close, line_start + end))
}

fn unwrap_link(source: &str, off: usize) -> Option<Edit> {
    let (a, close, b) = link_span(source, off)?;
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
    if format == Format::Link
        && selection.is_none()
        && let Some(edit) = unwrap_link(&source, to_offset(lines, cursor))
    {
        return Some(edit);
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
    let mut can_unwrap = format != Format::Link
        && a >= open.len()
        && source.get(a - open.len()..a) == Some(open)
        && source.get(b..b + close.len()) == Some(close);
    if can_unwrap && matches!(format, Format::Italic | Format::Bold) {
        // A run of 1 `*` is italic, 2 bold, 3 both: only the matching command unwraps.
        let before = source[..a].chars().rev().take_while(|&c| c == '*').count();
        let after = source[b..].chars().take_while(|&c| c == '*').count();
        let run = before.min(after);
        can_unwrap = match format {
            Format::Italic => run == 1 || run == 3,
            _ => run == 2 || run == 3,
        };
    }

    let mut keep_selection = false;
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
        keep_selection = !inner.is_empty();
        let cursor_off = if inner.is_empty() {
            a + open.len()
        } else {
            a + open.len() + inner.len()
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
        selection: keep_selection.then(|| Selection {
            start: from_offset(&new_source, a + open.len()),
            end: from_offset(&new_source, a + open.len() + inner.len()),
        }),
    })
}

/// Promote (plain → H1 … → H6 → plain) or demote (H1 → plain; plain is a no-op).
pub(crate) fn heading_edit(lines: &[String], row: usize, promote: bool) -> Option<Edit> {
    let line = lines.get(row)?;
    let indent_len = line.chars().take(3).take_while(|&c| c == ' ').count();
    let (indent, rest) = line.split_at(indent_len);
    let trimmed = rest.trim_start_matches('#');
    let level = (rest.len() - trimmed.len()).min(6);
    let next = if promote {
        if level >= 6 { 0 } else { level + 1 }
    } else if level == 0 {
        return None;
    } else {
        level - 1
    };
    let body = trimmed.trim_start_matches(' ');
    let text = if next == 0 {
        format!("{indent}{body}")
    } else {
        format!("{indent}{} {}", "#".repeat(next), body)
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
        assert_eq!((e.cursor.row, e.cursor.col), (0, 11), "inside the parentheses");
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

    #[test]
    fn emphasis_runs_are_distinguished() {
        let apply = |src: &str, col: usize, f: Format| {
            let l = lines(src);
            let e = format_edit(&l, None, Position::new(0, col), f).unwrap();
            let o = to_offset(&l, e.start);
            let q = to_offset(&l, e.end);
            format!("{}{}{}", &src[..o], e.text, &src[q..])
        };
        assert_eq!(apply("**hello**", 4, Format::Italic), "***hello***");
        assert_eq!(apply("*hello*", 3, Format::Bold), "***hello***");
        assert_eq!(apply("***hello***", 5, Format::Italic), "**hello**");
        assert_eq!(apply("***hello***", 5, Format::Bold), "*hello*");
    }

    fn applied(src: &str, col: usize, f: Format) -> String {
        let l = lines(src);
        let e = format_edit(&l, None, Position::new(0, col), f).unwrap();
        let o = to_offset(&l, e.start);
        let q = to_offset(&l, e.end);
        format!("{}{}{}", &src[..o], e.text, &src[q..])
    }

    #[test]
    fn link_ignores_unrelated_brackets() {
        assert_eq!(
            applied("see [note] and [docs](u)", 12, Format::Link),
            "see [note] [and]() [docs](u)"
        );
        assert_eq!(
            applied("- [ ] buy milk, see [docs](u)", 8, Format::Link),
            "- [ ] [buy]() milk, see [docs](u)"
        );
    }

    #[test]
    fn wrap_leaves_the_inner_text_selected() {
        let l = lines("hello world");
        let e = format_edit(&l, None, Position::new(0, 7), Format::Bold).unwrap();
        assert_eq!(e.selection, sel((0, 8), (0, 13)));
        assert_eq!(e.cursor, Position::new(0, 13));
        let e = format_edit(&lines(""), None, Position::new(0, 0), Format::Bold).unwrap();
        assert_eq!(e.selection, None, "empty markers keep a plain cursor");
    }

    #[test]
    fn heading_allows_up_to_three_spaces_of_indent() {
        assert_eq!(heading_edit(&lines("  # x"), 0, true).unwrap().text, "  ## x");
    }
}
