//! Headings, task items and links, parsed with the options `tui-markdown` uses so they
//! line up one-to-one with the rendered preview.

use std::collections::HashMap;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Heading {
    pub(crate) level: u8,
    pub(crate) text: String,
    pub(crate) row: usize,
    pub(crate) anchor: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TaskItem {
    pub(crate) row: usize,
    /// Char column of the character between the brackets.
    pub(crate) col: usize,
    pub(crate) checked: bool,
    pub(crate) text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) row: usize,
    /// Char range of the whole `[label](dest)` on `row`.
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) dest: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Outline {
    pub(crate) headings: Vec<Heading>,
    pub(crate) tasks: Vec<TaskItem>,
    pub(crate) links: Vec<Link>,
}

/// Keep in sync with `tui_markdown::from_str_with_options` (tui-markdown 0.3.13, renderer/mod.rs).
fn options() -> Options {
    Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_SUPERSCRIPT
        | Options::ENABLE_SUBSCRIPT
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_GFM
        | Options::ENABLE_TABLES
}

/// GitHub-style anchor: lowercase, keep letters, digits, `-` and `_`, spaces become `-`.
pub(crate) fn slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

pub(crate) fn parse(source: &str) -> Outline {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let row_col = |byte: usize| {
        let row = starts.partition_point(|&s| s <= byte) - 1;
        (row, source[starts[row]..byte].chars().count())
    };
    let mut out = Outline::default();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut heading: Option<(u8, usize, String)> = None;

    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                heading = Some((level as u8, row_col(range.start).0, String::new()));
            }
            Event::Text(t) | Event::Code(t) => {
                if let Some((_, _, text)) = &mut heading {
                    text.push_str(&t);
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, row, text)) = heading.take() {
                    let base = slug(&text);
                    let n = seen.entry(base.clone()).or_insert(0);
                    let anchor = if *n == 0 { base } else { format!("{base}-{n}") };
                    *n += 1;
                    out.headings.push(Heading {
                        level,
                        text,
                        row,
                        anchor,
                    });
                }
            }
            Event::TaskListMarker(checked) => {
                let bracket = source[range.start..]
                    .find('[')
                    .map_or(range.start, |i| range.start + i);
                let (row, col) = row_col(bracket);
                let line_end = source[bracket..]
                    .find('\n')
                    .map_or(source.len(), |i| bracket + i);
                let text = source[bracket..line_end]
                    .split_once(']')
                    .map_or("", |(_, rest)| rest)
                    .trim()
                    .to_owned();
                out.tasks.push(TaskItem {
                    row,
                    col: col + 1,
                    checked,
                    text,
                });
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                let (row, start) = row_col(range.start);
                let (end_row, end) = row_col(range.end);
                if row == end_row {
                    out.links.push(Link {
                        row,
                        start,
                        end,
                        dest: dest_url.into_string(),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// The box of a `- [ ]` / `* [x]` / `+ [X]` task item on one source line, at any indent:
/// (char column of the character between the brackets, checked).
pub(crate) fn task_on_line(line: &str) -> Option<(usize, bool)> {
    let indent = line.chars().take_while(|&c| c == ' ' || c == '\t').count();
    let mut c = line.chars().skip(indent);
    let (bullet, space, open, mark, close) = (c.next()?, c.next()?, c.next()?, c.next()?, c.next()?);
    if !matches!(bullet, '-' | '*' | '+') || space != ' ' || open != '[' || close != ']' {
        return None;
    }
    let checked = match mark {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    if c.next().is_some_and(|after| after != ' ') {
        return None;
    }
    Some((indent + 3, checked))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "---\ntitle: x\n---\n# Plan\n\nSee [goals](#goals) and [spec](../spec.md#api).\n\n## Goals\n- [ ] write tests\n- [x] ship `v1`\n\n```sh\n# not a heading\n```\n\nSetext\n------\n## Goals\n";

    #[test]
    fn finds_headings_with_unique_anchors() {
        let o = parse(SRC);
        let got: Vec<_> = o
            .headings
            .iter()
            .map(|h| (h.level, h.text.as_str(), h.row, h.anchor.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (1, "Plan", 3, "plan"),
                (2, "Goals", 7, "goals"),
                (2, "Setext", 15, "setext"),
                (2, "Goals", 17, "goals-1")
            ]
        );
    }

    #[test]
    fn finds_tasks_and_links() {
        let o = parse(SRC);
        let tasks: Vec<_> = o
            .tasks
            .iter()
            .map(|t| (t.row, t.col, t.checked, t.text.as_str()))
            .collect();
        assert_eq!(
            tasks,
            [(8, 3, false, "write tests"), (9, 3, true, "ship `v1`")]
        );
        let links: Vec<_> = o
            .links
            .iter()
            .map(|l| (l.row, l.start, l.end, l.dest.as_str()))
            .collect();
        assert_eq!(links, [(5, 4, 19, "#goals"), (5, 24, 46, "../spec.md#api")]);
    }

    #[test]
    fn finds_the_task_on_a_line() {
        assert_eq!(task_on_line("- [ ] one"), Some((3, false)));
        assert_eq!(task_on_line("* [x] done"), Some((3, true)));
        assert_eq!(task_on_line("+ [X] done"), Some((3, true)));
        assert_eq!(task_on_line("    - [ ] nested"), Some((7, false)));
        assert_eq!(task_on_line("\t- [ ]"), Some((4, false)));
        assert_eq!(task_on_line("- plain item"), None);
        assert_eq!(task_on_line("text with - [ ] inside"), None);
        assert_eq!(task_on_line("- [y] no"), None);
        assert_eq!(task_on_line("- [ ]x"), None);
        assert_eq!(task_on_line(""), None);
    }

    #[test]
    fn slugs_like_github() {
        assert_eq!(slug("API & Keys: v2.0!"), "api--keys-v20");
        assert_eq!(slug("  Ünïcode_ok "), "ünïcode_ok");
    }
}
