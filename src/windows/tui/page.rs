//! The page with files of apps: folding, selecting and what is being asked.

use std::path::PathBuf;

use ratatui::crossterm::event::KeyCode;

use crate::{
    tui::review::scrolled,
    windows::{
        apps,
        files::{Group, Item, State, Subject, What},
        records::{Record, Root},
        trash::Selection,
    },
};

pub struct Page {
    pub subject: Subject,
    pub groups: Vec<Group>,
    /// For each group its record, then its items.
    selected: Vec<(bool, Vec<bool>)>,
    folded: Vec<Row>,
    pub rows: Vec<Row>,
    pub cursor: usize,
    /// First visible row.
    pub offset: usize,
    /// Rows that fit on screen, as of the last drawing.
    height: usize,
    /// Why the last key did not work.
    pub error: Option<String>,
    pub ask: Option<Ask>,
    /// Whether all of the question was on screen. It takes no answer before that.
    pub shown: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    State(State),
    Group(usize),
    /// The entry of this group in the list of installed apps.
    Record(usize),
    Item(usize, usize),
}

/// A question on top of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Remove,
    Uninstall {
        name: String,
        program: PathBuf,
        arguments: String,
        /// The entry can be changed without administrator rights.
        by_user: bool,
    },
    /// The uninstaller has its own window; only the user knows when it is done.
    Uninstalling {
        name: String,
    },
}

impl Page {
    /// With `preselect`, records and app folders are selected from the start.
    pub fn new(subject: Subject, groups: Vec<Group>, preselect: bool) -> Page {
        let selected = groups.iter().map(|group| {
            let items = group.items.iter();
            let is_app_folder =
                |item: &Item| preselect && item.what == What::Program && item.keep.is_none();
            (preselect && is_removable(group), items.map(is_app_folder).collect())
        });
        let mut page = Page {
            selected: selected.collect(),
            subject,
            groups,
            folded: vec![Row::State(State::Unknown)],
            rows: Vec::new(),
            cursor: 0,
            offset: 0,
            height: 1,
            error: None,
            ask: None,
            shown: false,
        };
        page.rebuild();
        page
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
                if let Some(row @ (Row::State(_) | Row::Group(_))) = self.current() {
                    self.set_folded(!self.is_folded(row));
                }
            }
            KeyCode::Char(' ') => {
                if let Some(row) = self.current() {
                    // Nobody should select what they have not seen.
                    if self.is_folded(row) {
                        self.set_folded(false);
                        return;
                    }
                    let rows = self.selectable_in(row);
                    self.toggle(&rows);
                }
            }
            KeyCode::Char('a') => {
                // Not what is folded away: nobody should select that without seeing it.
                let shown: Vec<Row> = self
                    .rows
                    .iter()
                    .copied()
                    .filter(|row| self.can_select_with_others(*row))
                    .collect();
                self.toggle(&shown);
            }
            KeyCode::Char('d') if self.selected_count() > 0 => self.ask(Ask::Remove),
            KeyCode::Char('u') => self.ask_to_uninstall(),
            _ => {}
        }
    }

    pub fn ask(&mut self, ask: Ask) {
        self.shown = false;
        self.ask = Some(ask);
    }

    fn ask_to_uninstall(&mut self) {
        let Some(group) = self.current_group() else { return };
        let group = &self.groups[group];
        let Some(record) = &group.record else {
            self.error = Some(format!("{} is not installed", group.name));
            return;
        };
        match apps::uninstall_command(record) {
            Some((program, arguments)) => {
                let by_user = record.place.root == Root::User;
                self.ask(Ask::Uninstall { name: group.name.clone(), program, arguments, by_user });
            }
            None => {
                self.error = Some(format!(
                    "{} has no uninstaller that grf can start; try Windows",
                    group.name
                ))
            }
        }
    }

    pub fn current(&self) -> Option<Row> {
        self.rows.get(self.cursor).copied()
    }

    pub fn current_group(&self) -> Option<usize> {
        match self.current()? {
            Row::State(_) => None,
            Row::Group(group) | Row::Record(group) | Row::Item(group, _) => Some(group),
        }
    }

    pub fn is_folded(&self, row: Row) -> bool {
        self.folded.contains(&row)
    }

    /// Whether this single row can be selected.
    pub fn is_selectable(&self, row: Row) -> bool {
        match row {
            Row::Record(group) => is_removable(&self.groups[group]),
            Row::Item(group, item) => self.groups[group].items[item].keep.is_none(),
            _ => false,
        }
    }

    /// Work of the user has to be selected on its own.
    fn can_select_with_others(&self, row: Row) -> bool {
        let is_work = matches!(row, Row::Item(group, item)
            if self.groups[group].items[item].what == What::Work);
        self.is_selectable(row) && !is_work
    }

    pub fn is_selected(&self, row: Row) -> bool {
        match row {
            Row::Record(group) => self.selected[group].0,
            Row::Item(group, item) => self.selected[group].1[item],
            _ => false,
        }
    }

    /// Everything that is selected together with this row.
    pub fn selectable_in(&self, row: Row) -> Vec<Row> {
        match row {
            Row::State(state) => (0..self.groups.len())
                .filter(|&group| self.groups[group].state == state)
                .flat_map(|group| self.selectable_in(Row::Group(group)))
                .collect(),
            Row::Group(group) => {
                let mut rows = self.parts(group);
                rows.retain(|row| self.can_select_with_others(*row));
                rows
            }
            row if self.is_selectable(row) => vec![row],
            _ => Vec::new(),
        }
    }

    fn parts(&self, group: usize) -> Vec<Row> {
        let record = self.groups[group].record.is_some().then_some(Row::Record(group));
        let items = (0..self.groups[group].items.len()).map(|item| Row::Item(group, item));
        record.into_iter().chain(items).collect()
    }

    pub fn selection(&self) -> Selection {
        let mut selection = Selection::default();
        for (group, (record, items)) in self.groups.iter().zip(&self.selected) {
            selection.records.extend(group.record.iter().filter(|_| *record).cloned());
            let items = group.items.iter().zip(items).filter(|(_, selected)| **selected);
            selection.items.extend(items.map(|(item, _)| item.clone()));
        }
        selection
    }

    fn selected_count(&self) -> usize {
        let count = |items: &[bool]| items.iter().filter(|selected| **selected).count();
        self.selected.iter().map(|(record, items)| usize::from(*record) + count(items)).sum()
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
        let row = match self.current() {
            Some(row @ Row::State(_)) => row,
            Some(row @ Row::Group(group)) => {
                // From a folded app, left goes to the title of its part.
                if folded && self.is_folded(row) {
                    self.go_to(Row::State(self.groups[group].state));
                    return;
                }
                row
            }
            Some(Row::Record(group) | Row::Item(group, _)) => {
                if folded {
                    self.go_to(Row::Group(group));
                }
                return;
            }
            None => return,
        };
        self.folded.retain(|other| *other != row);
        if folded {
            self.folded.push(row);
        }
        // Rows above the cursor do not change, so it stays on the same row.
        self.rebuild();
    }

    fn go_to(&mut self, row: Row) {
        if let Some(position) = self.rows.iter().position(|other| *other == row) {
            self.move_to(position);
        }
    }

    /// Selects all of these, or clears them if they all are selected.
    fn toggle(&mut self, rows: &[Row]) {
        let all = rows.iter().all(|row| self.is_selected(*row));
        for row in rows {
            match *row {
                Row::Record(group) => self.selected[group].0 = !all,
                Row::Item(group, item) => self.selected[group].1[item] = !all,
                _ => {}
            }
        }
    }

    fn rebuild(&mut self) {
        self.rows.clear();
        for index in 0..self.groups.len() {
            let state = self.groups[index].state;
            // On the page of chosen apps every app says for itself how it is.
            if matches!(self.subject, Subject::Leftovers) {
                if index == 0 || self.groups[index - 1].state != state {
                    self.rows.push(Row::State(state));
                }
                if self.is_folded(Row::State(state)) {
                    continue;
                }
            }
            self.rows.push(Row::Group(index));
            if !self.is_folded(Row::Group(index)) {
                let parts = self.parts(index);
                self.rows.extend(parts);
            }
        }
        self.move_to(self.cursor);
    }
}

fn is_removable(group: &Group) -> bool {
    group.record.as_ref().is_some_and(|record| record.section.info().removable)
}

/// Whether only an administrator can remove this.
pub fn is_restricted(record: &Record) -> bool {
    record.place.root == Root::Machine
}
