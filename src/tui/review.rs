//! The tree screen: folding, selecting and filtering what the scan found.

use ratatui::crossterm::event::KeyCode;

use crate::{
    rules::{Category, RiskLevel, CATEGORIES, DAY},
    tree::{NodeId, Row, Tree},
};

pub struct Review {
    pub tree: Tree,
    /// Set after a search for old files.
    pub ages: Option<Ages>,
    /// `None` shows all levels.
    pub tab: Option<RiskLevel>,
    pub rows: Vec<Row>,
    pub cursor: usize,
    /// First visible row.
    pub offset: usize,
    /// Rows that fit on screen, as of the last drawing.
    pub height: usize,
}

/// The time span that old files are colored by.
pub struct Ages {
    /// Files touched from here on are fine.
    pub since: u64,
    /// Files touched here or before are the oldest.
    oldest: u64,
}

impl Ages {
    /// Beyond this many days before the date, files are just very old. Otherwise a
    /// single file with an odd date would make all others look new.
    const LONGEST: u64 = 10 * 365 * DAY;

    fn new(tree: &Tree, since: u64) -> Ages {
        let first = tree.first_child(Category::OldFiles as NodeId);
        let oldest = first.map_or(since, |id| tree.touched(id));
        Ages { since, oldest: Ages::red_end(since, oldest) }
    }

    fn red_end(since: u64, oldest: u64) -> u64 {
        oldest.max(since.saturating_sub(Ages::LONGEST))
    }

    /// From 0 at the date to 1 for the oldest files.
    pub fn of(&self, touched: u64) -> f64 {
        let span = self.since.saturating_sub(self.oldest).max(1);
        (self.since.saturating_sub(touched) as f64 / span as f64).min(1.0)
    }
}

impl Review {
    /// `since` is the date of a search for old files.
    pub fn new(mut tree: Tree, since: Option<u64>) -> Review {
        let ages = since.map(|since| Ages::new(&tree, since));
        if ages.is_some() {
            tree.set_expanded(Category::OldFiles as NodeId, true);
        }
        let mut review =
            Review { tree, ages, tab: None, rows: Vec::new(), cursor: 0, offset: 0, height: 1 };
        review.rebuild();
        review
    }

    pub fn key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.move_to(self.cursor.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.move_to(self.cursor + 1),
            KeyCode::PageUp => self.move_to(self.cursor.saturating_sub(self.height)),
            KeyCode::PageDown => self.move_to(self.cursor + self.height),
            KeyCode::Home => self.move_to(0),
            KeyCode::End => self.move_to(self.rows.len()),
            KeyCode::Right | KeyCode::Char('l') => self.unfold(),
            KeyCode::Left | KeyCode::Char('h') => self.fold(),
            KeyCode::Enter => self.toggle_fold(),
            KeyCode::Char(' ') => self.toggle_selection(),
            KeyCode::Char('a') => self.toggle_tab_selection(),
            // Old files all have the same level.
            KeyCode::Tab | KeyCode::BackTab if self.ages.is_some() => {}
            KeyCode::Tab => self.switch_tab(1),
            KeyCode::BackTab => self.switch_tab(3),
            _ => {}
        }
    }

    pub fn current(&self) -> Option<&Row> {
        self.rows.get(self.cursor)
    }

    /// Scrolls so that the cursor is visible in `height` rows.
    pub fn fit(&mut self, height: usize) {
        self.height = height.max(1);
        self.offset = scrolled(self.offset, self.cursor, self.height, self.rows.len());
    }

    fn move_to(&mut self, row: usize) {
        self.cursor = row.min(self.rows.len().saturating_sub(1));
    }

    fn unfold(&mut self) {
        let Some(row) = self.current() else { return };
        if row.is_expanded {
            self.move_to(self.cursor + 1);
        } else if row.is_folder {
            self.set_expanded(row.id, true);
        }
    }

    /// Folds an open folder, otherwise goes to the enclosing one.
    fn fold(&mut self) {
        let Some(row) = self.current() else { return };
        if row.is_expanded {
            self.set_expanded(row.id, false);
        } else {
            let depth = row.depth;
            let parent = self.rows[..self.cursor].iter().rposition(|row| row.depth < depth);
            self.move_to(parent.unwrap_or(self.cursor));
        }
    }

    fn toggle_fold(&mut self) {
        let Some(row) = self.current() else { return };
        if row.is_folder {
            self.set_expanded(row.id, !row.is_expanded);
        }
    }

    fn set_expanded(&mut self, id: NodeId, expanded: bool) {
        self.tree.set_expanded(id, expanded);
        // Rows above the cursor do not change, so it stays on the same item.
        self.rebuild();
    }

    /// A partly selected folder becomes fully selected first.
    fn toggle_selection(&mut self) {
        let Some(row) = self.current() else { return };
        let id = row.id;
        let all = self.tree.selected_in(id) == self.tree.total_in(id);
        self.tree.select(id, !all);
    }

    fn toggle_tab_selection(&mut self) {
        let tab = self.tab;
        let shown = |category: Category| tab.is_none_or(|level| category.level() == level);
        let all = CATEGORIES.iter().filter(|info| shown(info.category)).all(|info| {
            self.tree.category_selected(info.category) == self.tree.category_total(info.category)
        });
        for info in CATEGORIES.iter().filter(|info| shown(info.category)) {
            self.tree.select(info.category as NodeId, !all);
        }
    }

    fn switch_tab(&mut self, step: usize) {
        let position = self.tab.map_or(0, RiskLevel::number);
        self.tab = match (position + step) % 4 {
            0 => None,
            number => Some(RiskLevel::ALL[number - 1]),
        };
        self.cursor = 0;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.rows = self.tree.rows(self.tab);
        self.move_to(self.cursor);
    }
}

/// The first visible row, changed only as far as needed to see the cursor.
pub fn scrolled(offset: usize, cursor: usize, height: usize, rows: usize) -> usize {
    let lowest = (cursor + 1).saturating_sub(height);
    let highest = rows.saturating_sub(height);
    offset.clamp(lowest, cursor.max(lowest)).min(highest.max(lowest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_odd_date_does_not_make_the_rest_look_new() {
        let since = 100 * Ages::LONGEST;
        let ages = Ages { since, oldest: Ages::red_end(since, 1) };
        assert_eq!(ages.of(1), 1.0);
        assert_eq!(ages.of(since - Ages::LONGEST / 2), 0.5);
        assert_eq!(Ages::red_end(since, since - DAY), since - DAY);
    }
}
