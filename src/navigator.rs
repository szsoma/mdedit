//! The Navigator overlay: tabs over the current document, filtered and selected by key.

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::{app::LineField, outline::Outline, picker};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavTab {
    Outline,
}

impl NavTab {
    pub(crate) const ALL: &'static [NavTab] = &[NavTab::Outline];

    pub(crate) fn label(self) -> &'static str {
        match self {
            NavTab::Outline => "Outline",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavAction {
    Stay,
    Close,
    /// Index into `Outline.headings`.
    JumpHeading(usize),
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
    pub(crate) fn visible(&self, outline: &Outline) -> Vec<usize> {
        match self.tab {
            NavTab::Outline => picker::rank(
                &self.filter.text,
                outline.headings.iter().map(|h| h.text.as_str()),
            ),
        }
    }

    pub(crate) fn handle(&mut self, key: &KeyEvent, outline: &Outline) -> NavAction {
        let visible = self.visible(outline);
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
                    _ => NavAction::Stay,
                };
            }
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
