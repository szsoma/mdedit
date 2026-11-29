//! Fuzzy ranking for the Navigator and the file picker.

use std::path::PathBuf;

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::{app::LineField, workspace::FileEntry};

/// Greedy case-insensitive subsequence match. Higher is better; `None` means no match.
pub(crate) fn fuzzy_score(query: &str, candidate: &str) -> Option<i64> {
    let cand: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0i64;
    let mut pos = 0usize;
    let mut prev: Option<usize> = None;
    for q in query
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace())
    {
        let found = pos + cand[pos..].iter().position(|&c| c == q)?;
        score += 10;
        if prev.is_some_and(|p| p + 1 == found) {
            score += 15;
        }
        if found == 0 || matches!(cand[found - 1], '/' | ' ' | '-' | '_' | '.') {
            score += 10;
        }
        prev = Some(found);
        pos = found + 1;
    }
    Some(score - (cand.len() / 4) as i64)
}

/// Indices of matching items, best first. An empty query keeps the input order.
pub(crate) fn rank<'a>(query: &str, items: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let mut scored: Vec<(i64, usize)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(i, s)| fuzzy_score(query, s).map(|score| (score, i)))
        .collect();
    if !query.trim().is_empty() {
        scored.sort_by(|a, b| b.0.cmp(&a.0));
    }
    scored.into_iter().map(|(_, i)| i).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileAction {
    Stay,
    Close,
    Open(PathBuf),
}

#[derive(Debug)]
pub(crate) struct FilePicker {
    pub(crate) filter: LineField,
    pub(crate) selected: usize,
    pub(crate) entries: Vec<FileEntry>,
    /// Open buffers with their dirty flag, active first, then most recently used.
    pub(crate) open: Vec<(PathBuf, bool)>,
}

impl FilePicker {
    pub(crate) fn new(
        entries: Vec<FileEntry>,
        open: Vec<(PathBuf, bool)>,
        previous: Option<PathBuf>,
    ) -> Self {
        let mut picker = Self {
            filter: LineField::default(),
            selected: 0,
            entries,
            open,
        };
        if let Some(previous) = previous {
            picker.selected = picker
                .visible()
                .iter()
                .position(|&i| picker.entries[i].path == previous)
                .unwrap_or(0);
        }
        picker
    }

    /// Indices into `entries`: open buffers first when the filter is empty, else best match first.
    pub(crate) fn visible(&self) -> Vec<usize> {
        if !self.filter.text.trim().is_empty() {
            return rank(
                &self.filter.text,
                self.entries.iter().map(|e| e.rel.as_str()),
            );
        }
        let mut order: Vec<usize> = self
            .open
            .iter()
            .filter_map(|(p, _)| self.entries.iter().position(|e| &e.path == p))
            .collect();
        let rest: Vec<usize> = (0..self.entries.len())
            .filter(|i| !order.contains(i))
            .collect();
        order.extend(rest);
        order
    }

    pub(crate) fn handle(&mut self, key: &KeyEvent) -> FileAction {
        let visible = self.visible();
        match key.code {
            KeyCode::Esc => return FileAction::Close,
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(visible.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                return visible.get(self.selected).map_or(FileAction::Stay, |&i| {
                    FileAction::Open(self.entries[i].path.clone())
                });
            }
            _ => {
                if self.filter.handle(key) {
                    self.selected = 0;
                }
            }
        }
        FileAction::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::FileEntry;
    use std::path::PathBuf;

    fn entry(rel: &str) -> FileEntry {
        FileEntry {
            path: PathBuf::from("/r").join(rel),
            rel: rel.into(),
            modified: None,
        }
    }

    #[test]
    fn file_picker_lists_open_buffers_first() {
        let entries = vec![entry("new.md"), entry("a.md"), entry("b.md")];
        let open = vec![
            (PathBuf::from("/r/b.md"), true),
            (PathBuf::from("/r/a.md"), false),
        ];
        let p = FilePicker::new(entries, open, Some(PathBuf::from("/r/a.md")));
        assert_eq!(p.visible(), [2, 1, 0]);
        assert_eq!(p.selected, 1, "the previous buffer is preselected");
    }

    #[test]
    fn scores_subsequences() {
        assert!(fuzzy_score("pln", "docs/plan.md").is_some());
        assert!(
            fuzzy_score("PLN", "docs/plan.md").is_some(),
            "case-insensitive"
        );
        assert!(fuzzy_score("xyz", "docs/plan.md").is_none());
        assert!(fuzzy_score("plan", "plan.md") > fuzzy_score("plan", "p-l-a-n.md"));
        assert!(
            fuzzy_score("spec", "docs/specs/design.md")
                > fuzzy_score("spec", "docs/inspector-capabilities.md")
        );
    }

    #[test]
    fn ranks_best_first_and_keeps_order_when_empty() {
        assert_eq!(rank("", ["b", "a"]), [0, 1]);
        assert_eq!(rank("a", ["b", "xa", "a"]), [2, 1]);
    }
}
