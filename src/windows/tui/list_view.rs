//! Draws the list of apps or registry entries and what follows from it.

use ratatui::{
    layout::Rect,
    style::{Color, Stylize},
    text::{Line, Span},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::{
    delete::Mode,
    tui::{
        list::{Entry, List, Row},
        list_view::{draw_rows, section_line},
        view::{draw_dialog, pad_end, truncate_middle, ACCENT},
    },
    windows::{
        records::{Record, Root, Section, Tool, SECTIONS},
        remove::Outcome,
        report,
    },
};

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

impl List<Record> {
    /// Selected ones that only an administrator can remove.
    pub fn restricted(&self) -> usize {
        self.selected().filter(|record| record.place.root == Root::Machine).count()
    }
}

pub fn draw_list(frame: &mut Frame, area: Rect, list: &mut List<Record>, elevated: bool) {
    let details = match list.current() {
        Some(Row::Section(section)) => [section.info().hint.to_owned(), String::new()],
        Some(Row::Record(index)) => {
            let record = &list.records[index];
            [record.reason.clone(), record.place.to_string()]
        }
        None => Default::default(),
    };
    let (title, status) = (title(list), status(list, elevated));
    draw_rows(frame, area, list, "Nothing broken here", |list, row, width| match row {
        Row::Section(section) => section_row(list, section),
        Row::Record(record) => record_row(list, record, elevated, width),
    })
    .draw_texts(frame, title, details, status);
}

fn title(list: &List<Record>) -> Line<'static> {
    let broken = (0..list.records.len()).filter(|&index| list.is_removable(index)).count();
    match list.tool {
        Tool::Apps => Line::from(vec![
            " Installed apps  ".bold(),
            format!("{broken} broken").red(),
            format!(" of {}", list.records.len()).into(),
        ]),
        Tool::Registry => Line::from(vec![
            " Registry  ".bold(),
            format!("{broken} entries").yellow(),
            " of programs that no longer exist".into(),
        ]),
    }
}

fn status(list: &List<Record>, elevated: bool) -> Line<'static> {
    if let Some(error) = &list.error {
        return format!(" {error}").red().into();
    }
    let selected = list.selected().count();
    let mut spans = vec![" Selected ".into(), selected.to_string().bold().fg(ACCENT)];
    let restricted = list.restricted();
    if restricted > 0 && !elevated {
        let note = format!("   {restricted} need administrator rights: press r to restart grf");
        spans.push(note.yellow());
    }
    Line::from(spans)
}

fn section_row(list: &List<Record>, section: Section) -> Line<'static> {
    let info = section.info();
    section_line(list, section, info.removable, info.title, color(section))
}

/// `[ ] ✗ name   reason   admin`, filling the width exactly.
fn record_row(list: &List<Record>, index: usize, elevated: bool, width: usize) -> Line<'static> {
    let record = &list.records[index];
    let checkbox = match (list.is_removable(index), list.is_selected(index)) {
        (false, _) => "   ".into(),
        (true, false) => "[ ]".into(),
        (true, true) => "[x]".fg(ACCENT),
    };
    let mark = match record.section {
        Section::AppWorks => "✓",
        Section::AppUnclear => "?",
        _ => "✗",
    };
    let is_restricted = list.is_removable(index) && record.place.root == Root::Machine && !elevated;
    let right = if is_restricted { " admin " } else { "       " };
    let room = width.saturating_sub(12 + right.width());
    let name_width = (room * 2 / 5).min(46);
    let reason_width = room - name_width;
    let name = pad_end(&truncate_middle(&record.name, name_width), name_width);
    let reason = pad_end(&truncate_middle(&record.reason, reason_width), reason_width);
    Line::from(vec![
        "     ".into(),
        checkbox,
        format!(" {mark} ").fg(color(record.section)),
        name.into(),
        " ".into(),
        reason.dark_gray(),
        Span::raw(right).yellow(),
    ])
}

fn color(section: Section) -> Color {
    match section {
        Section::AppGone => Color::Red,
        Section::AppUnclear | Section::History => Color::Gray,
        Section::AppWorks => Color::Green,
        _ => Color::Yellow,
    }
}

/// Returns whether all of the question was visible.
pub fn draw_question(
    frame: &mut Frame,
    area: Rect,
    list: &List<Record>,
    mode: Mode,
    elevated: bool,
) -> bool {
    let mut lines = Vec::new();
    for info in SECTIONS {
        let (selected, _) = list.count(info.section);
        if selected > 0 {
            lines.push(Line::from(vec![
                format!("{selected:>5}  ").bold(),
                info.title.fg(color(info.section)),
            ]));
        }
    }
    lines.push(Line::default());
    lines.push(match mode {
        Mode::Delete => {
            "They are saved to a file first. Opening that file brings them back.".into()
        }
        Mode::DryRun => "Dry run: every entry is checked and logged, none is removed.".into(),
    });
    let restricted = list.restricted();
    if restricted > 0 && !elevated {
        let note = format!(
            "{restricted} of them will be kept: they need administrator rights. \
             To remove those too, press Esc and then r."
        );
        lines.push(Line::default());
        lines.push(note.yellow().into());
    }
    let count = list.selected().count();
    let title = format!(" Remove {count} {}? ", if count == 1 { "entry" } else { "entries" });
    draw_dialog(frame, area, title, ACCENT, lines)
}

pub fn draw_outcome(
    frame: &mut Frame,
    area: Rect,
    outcome: &anyhow::Result<Outcome>,
    elevated: bool,
) {
    let (title, color, lines) = match outcome {
        Ok(outcome) => (" Done ", Color::Green, report::outcome_lines(outcome, elevated)),
        Err(error) => (" Nothing was removed ", Color::Red, vec![format!("{error:#}")]),
    };
    let lines = lines.into_iter().map(Line::from).collect();
    draw_dialog(frame, area, title.to_owned(), color, lines);
}
