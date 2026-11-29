//! The Navigator overlay: tabs over the current document, filtered and selected by key.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::{app::LineField, diff::Hunk, outline::Outline, picker};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavTab {
    Outline,
    Tasks,
    Changes,
}

impl NavTab {
    pub(crate) const ALL: &'static [NavTab] = &[NavTab::Outline, NavTab::Tasks, NavTab::Changes];

    pub(crate) fn label(self) -> &'static str {
        match self {
            NavTab::Outline => "Outline",
            NavTab::Tasks => "Tasks",
            NavTab::Changes => "Changes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavAction {
    Stay,
    Close,
    /// Index into `Outline.headings`.
    JumpHeading(usize),
    /// Index into `Outline.tasks`.
    Toggle(usize),
    /// Editor row to jump to.
    JumpRow(usize),
    DismissChanges,
}

#[derive(Debug)]
pub(crate) struct Navigator {
    pub(crate) tab: NavTab,
    pub(crate) filter: LineField,
    pub(crate) selected: usize,
}

impl Navigator {
    pub(crate) fn new(tab: NavTab) -> Self {
        Self {
            tab,
            filter: LineField::default(),
            selected: 0,
        }
    }

    /// Indices into the active tab's list, in display order.
    pub(crate) fn visible(&self, outline: &Outline, hunks: &[Hunk]) -> Vec<usize> {
        match self.tab {
            NavTab::Outline => picker::rank(
                &self.filter.text,
                outline.headings.iter().map(|h| h.text.as_str()),
            ),
            NavTab::Tasks => (0..outline.tasks.len()).collect(),
            NavTab::Changes => (0..hunks.len()).collect(),
        }
    }

    pub(crate) fn handle(
        &mut self,
        key: &KeyEvent,
        outline: &Outline,
        hunks: &[Hunk],
    ) -> NavAction {
        let visible = self.visible(outline, hunks);
        match key.code {
            KeyCode::Esc => return NavAction::Close,
            KeyCode::Tab | KeyCode::BackTab => {
                let all = NavTab::ALL;
                let i = all.iter().position(|t| *t == self.tab).unwrap_or(0);
                let n = all.len();
                self.tab = all[if key.code == KeyCode::Tab {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                }];
                self.selected = 0;
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                self.selected = (self.selected + 1).min(visible.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                return match (self.tab, visible.get(self.selected)) {
                    (NavTab::Outline, Some(&i)) => NavAction::JumpHeading(i),
                    (NavTab::Tasks, Some(&i)) => NavAction::JumpRow(outline.tasks[i].row),
                    (NavTab::Changes, Some(&i)) => NavAction::JumpRow(hunks[i].row),
                    _ => NavAction::Stay,
                };
            }
            KeyCode::Char(' ' | 'x') if self.tab == NavTab::Tasks => {
                if let Some(&i) = visible.get(self.selected) {
                    return NavAction::Toggle(i);
                }
            }
            KeyCode::Char('d') if self.tab == NavTab::Changes => return NavAction::DismissChanges,
            _ if self.tab == NavTab::Outline => {
                if self.filter.handle(key) {
                    self.selected = 0;
                }
            }
            _ => {}
        }
        NavAction::Stay
    }
}
