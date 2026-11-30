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
