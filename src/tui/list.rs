//! A list of things to remove, such as registry entries: folding and selecting.

use ratatui::crossterm::event::KeyCode;

use super::review::scrolled;
use crate::records::{Record, Root, Section, Tool};

/// Something in a list.
pub trait Entry {
    type Section: Copy + PartialEq;
    /// What found the entries, and can remove them.
    type Tool;
    fn section(&self) -> Self::Section;
    fn is_removable(&self) -> bool;
    fn starts_selected(&self) -> bool {
        false
    }
    fn starts_folded(_: Self::Section) -> bool {
        false
    }
}

impl Entry for Record {
    type Section = Section;
    type Tool = Tool;

    fn section(&self) -> Section {
        self.section
    }

    fn is_removable(&self) -> bool {
        self.section.info().removable
    }

    fn starts_folded(section: Section) -> bool {
        // Hundreds of harmless names would bury everything else.
        section == Section::History
    }
}

pub struct List<T: Entry> {
    pub tool: T::Tool,
    pub records: Vec<T>,
    selected: Vec<bool>,
    folded: Vec<T::Section>,
    pub rows: Vec<Row<T::Section>>,
    pub cursor: usize,
    /// First visible row.
    pub offset: usize,
    /// Rows that fit on screen, as of the last drawing.
    height: usize,
    /// Why the last key did not work.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row<S> {
    Section(S),
    /// Index into the records.
    Record(usize),
}

impl<T: Entry> List<T> {
    /// `records` are in display order.
    pub fn new(tool: T::Tool, records: Vec<T>) -> List<T> {
        let mut folded = Vec::new();
        for section in records.iter().map(Entry::section) {
            if T::starts_folded(section) && !folded.contains(&section) {
                folded.push(section);
            }
        }
        let mut list = List {
            tool,
            selected: records.iter().map(Entry::starts_selected).collect(),
            folded,
            records,
            rows: Vec::new(),
            cursor: 0,
            offset: 0,
            height: 1,
            error: None,
        };
        list.rebuild();
        list
    }

    pub fn key(&mut self, code: KeyCode) {
        self.error = None;
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.move_to(self.cursor.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.move_to(self.cursor + 1),
            KeyCode::PageUp => self.move_to(self.cursor.saturating_sub(self.height)),
            KeyCode::PageDown => self.move_to(self.cursor + self.height),
            KeyCode::Home => self.move_to(0),
            KeyCode::End => self.move_to(self.rows.len()),
            KeyCode::Right | KeyCode::Char('l') => self.set_folded(false),
            KeyCode::Left | KeyCode::Char('h') => self.set_folded(true),
            KeyCode::Enter => {
                if let Some(Row::Section(section)) = self.current() {
                    self.set_folded(!self.is_folded(section));
                }
            }
            KeyCode::Char(' ') => match self.current() {
                Some(Row::Section(section)) => self.toggle(|record| record.section() == section),
                Some(Row::Record(index)) if self.is_removable(index) => {
                    self.selected[index] = !self.selected[index];
                }
                _ => {}
            },
            KeyCode::Char('a') => {
                // Not what is folded away: nobody should select that without seeing it.
                let folded = self.folded.clone();
                self.toggle(|record| !folded.contains(&record.section()));
            }
            _ => {}
        }
    }

    pub fn current(&self) -> Option<Row<T::Section>> {
        self.rows.get(self.cursor).copied()
    }

    pub fn is_folded(&self, section: T::Section) -> bool {
        self.folded.contains(&section)
    }

    pub fn is_removable(&self, index: usize) -> bool {
        self.records[index].is_removable()
    }

    pub fn is_selected(&self, index: usize) -> bool {
        self.selected[index]
    }

    pub fn selected(&self) -> impl Iterator<Item = &T> {
        self.records.iter().zip(&self.selected).filter(|(_, selected)| **selected).map(|(r, _)| r)
    }

    /// How many of a section are selected, and how many there are.
    pub fn count(&self, section: T::Section) -> (usize, usize) {
        let all = self.records.iter().filter(|record| record.section() == section).count();
        (self.selected().filter(|record| record.section() == section).count(), all)
    }

    /// Scrolls so that the cursor is visible in `height` rows.
    pub fn fit(&mut self, height: usize) {
        self.height = height.max(1);
        self.offset = scrolled(self.offset, self.cursor, self.height, self.rows.len());
    }

    fn move_to(&mut self, row: usize) {
        self.cursor = row.min(self.rows.len().saturating_sub(1));
    }

    fn set_folded(&mut self, folded: bool) {
        let section = match self.current() {
            Some(Row::Section(section)) => section,
            // From inside a section, left goes to its title first.
            Some(Row::Record(index)) if folded => {
                let title = Row::Section(self.records[index].section());
                self.move_to(self.rows.iter().position(|row| *row == title).unwrap_or(0));
                return;
            }
            _ => return,
        };
        self.folded.retain(|other| *other != section);
        if folded {
            self.folded.push(section);
        }
        // Rows above the cursor do not change, so it stays on the same item.
        self.rebuild();
    }

    /// Selects everything that may be removed, or clears it if all of it is selected.
    fn toggle(&mut self, shown: impl Fn(&T) -> bool) {
        let which: Vec<usize> = (0..self.records.len())
            .filter(|&index| self.is_removable(index) && shown(&self.records[index]))
            .collect();
        let all = which.iter().all(|&index| self.selected[index]);
        for index in which {
            self.selected[index] = !all;
        }
    }

    fn rebuild(&mut self) {
        self.rows.clear();
        for (index, record) in self.records.iter().enumerate() {
            let section = record.section();
            if index == 0 || self.records[index - 1].section() != section {
                self.rows.push(Row::Section(section));
            }
            if !self.folded.contains(&section) {
                self.rows.push(Row::Record(index));
            }
        }
        self.move_to(self.cursor);
    }
}

impl List<Record> {
    /// Selected ones that only an administrator can remove.
    pub fn restricted(&self) -> usize {
        self.selected().filter(|record| record.place.root == Root::Machine).count()
    }
}
