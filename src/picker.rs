//! Fuzzy ranking for the Navigator and the file picker.

use std::path::{Component, Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::{
    app::LineField,
    workspace::{self, FileEntry},
};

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

/// Resolve a typed note name under `root`. Only plain, non-hidden path components are allowed.
pub(crate) fn create_target(root: &Path, name: &str) -> Result<PathBuf, String> {
    let rel = Path::new(name);
    let plain = rel.components().all(|c| match c {
        Component::Normal(part) => {
            let part = part.to_string_lossy();
            !part.starts_with('.') && !part.starts_with('~')
        }
        _ => false,
    });
    if name.is_empty() || !plain {
        return Err(format!("Note names must stay inside {}", root.display()));
    }
    Ok(root.join(rel))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileAction {
    Stay,
    Close,
    Open(PathBuf),
    /// Create this new note (an absolute path under the workspace root).
    Create(PathBuf),
    /// The typed name was refused; the message says why.
    Invalid(String),
}

#[derive(Debug)]
pub(crate) struct FilePicker {
    pub(crate) filter: LineField,
    pub(crate) selected: usize,
    pub(crate) entries: Vec<FileEntry>,
    /// Open buffers with their dirty flag, active first, then most recently used.
    pub(crate) open: Vec<(PathBuf, bool)>,
    /// Set when typing an unknown name may create a note under this root.
    pub(crate) create_root: Option<PathBuf>,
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
            create_root: None,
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

    pub(crate) fn allow_create(mut self, root: PathBuf) -> Self {
        self.create_root = Some(root);
        self
    }

    /// The note the create row would make, or `None` when no create row is shown.
    pub(crate) fn create_name(&self) -> Option<String> {
        self.create_root.as_ref()?;
        let name = self.filter.text.trim();
        if name.is_empty() {
            return None;
        }
        let exact = self.entries.iter().any(|e| {
            e.rel == name || Path::new(&e.rel).with_extension("").to_string_lossy() == name
        });
        if exact {
            return None;
        }
        Some(if workspace::is_markdown(Path::new(name)) {
            name.to_owned()
        } else {
            format!("{name}.md")
        })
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
                let rows = visible.len() + usize::from(self.create_name().is_some());
                self.selected = (self.selected + 1).min(rows.saturating_sub(1))
            }
            KeyCode::Enter => {
                if self.selected >= visible.len()
                    && let (Some(name), Some(root)) = (self.create_name(), &self.create_root)
                {
                    return match create_target(root, &name) {
                        Ok(path) => FileAction::Create(path),
                        Err(message) => FileAction::Invalid(message),
                    };
                }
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
    use crate::app::LineField;
    use ratatui::crossterm::event::{KeyCode, KeyEvent};
    use std::path::{Path, PathBuf};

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

    fn press(p: &mut FilePicker, code: KeyCode) -> FileAction {
        p.handle(&KeyEvent::from(code))
    }

    #[test]
    fn offers_to_create_unknown_names() {
        let entries = vec![entry("plan.md"), entry("docs/spec.md")];
        let mut p = FilePicker::new(entries.clone(), vec![], None).allow_create(PathBuf::from("/r"));
        assert_eq!(p.create_name(), None, "empty filter");
        p.filter = LineField::new("plan");
        assert_eq!(p.create_name(), None, "exact match without the extension");
        p.filter = LineField::new("docs/spec.md");
        assert_eq!(p.create_name(), None, "exact match");
        p.filter = LineField::new(" ideas/todo ");
        assert_eq!(p.create_name().as_deref(), Some("ideas/todo.md"));
        p.filter = LineField::new("notes.markdown");
        assert_eq!(p.create_name().as_deref(), Some("notes.markdown"));

        let mut view = FilePicker::new(entries, vec![], None);
        view.filter = LineField::new("zzz");
        assert_eq!(view.create_name(), None, "no create row without allow_create");
    }

    #[test]
    fn create_targets_stay_inside_the_root() {
        let root = Path::new("/r");
        assert_eq!(create_target(root, "ideas/todo.md"), Ok(PathBuf::from("/r/ideas/todo.md")));
        for bad in ["/etc/x.md", "../x.md", "a/../x.md", "./x.md", ".hidden.md", "dir/.md", "~/x.md", "a/~b.md"] {
            assert!(create_target(root, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn enter_on_the_create_row_creates() {
        let mut p = FilePicker::new(vec![entry("plan.md")], vec![], None)
            .allow_create(PathBuf::from("/r"));
        for c in "zzz".chars() {
            press(&mut p, KeyCode::Char(c));
        }
        assert_eq!(press(&mut p, KeyCode::Enter), FileAction::Create("/r/zzz.md".into()));

        p.filter = LineField::new("../x");
        p.selected = 0;
        assert!(matches!(press(&mut p, KeyCode::Enter), FileAction::Invalid(_)));

        p.filter = LineField::new("pl");
        p.selected = 0;
        assert_eq!(press(&mut p, KeyCode::Enter), FileAction::Open("/r/plan.md".into()));
        press(&mut p, KeyCode::Down);
        assert_eq!(p.selected, 1, "the create row follows the matches");
        assert_eq!(press(&mut p, KeyCode::Enter), FileAction::Create("/r/pl.md".into()));
    }
}
