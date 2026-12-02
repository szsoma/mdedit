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
/// Task 3 (inline formatting) will use this; exercised only by tests until then.
#[allow(dead_code)]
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
}
