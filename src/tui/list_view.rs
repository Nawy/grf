//! Draws the list of apps or registry entries and what follows from it.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Stylize},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::{
    list::{List, Row},
    view::{draw_dialog, pad_end, truncate_middle, ACCENT, CURSOR},
};
use crate::{
    delete::Mode,
    records::{Root, Section, Tool, SECTIONS},
    remove::Outcome,
    report,
};

pub fn draw_list(frame: &mut Frame, area: Rect, list: &mut List, elevated: bool) {
    let [heading, top_rule, body, bottom_rule, detail, place, total] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    frame.render_widget(title(list), heading);
    for rule in [top_rule, bottom_rule] {
        frame.render_widget("─".repeat(rule.width.into()).dark_gray(), rule);
    }

    list.fit(body.height.into());
    let width = usize::from(body.width);
    let visible = list.rows.iter().enumerate().skip(list.offset).take(body.height.into());
    let lines: Vec<Line> = visible
        .map(|(index, row)| {
            let line = match *row {
                Row::Section(section) => section_row(list, section),
                Row::Record(record) => record_row(list, record, elevated, width),
            };
            if index == list.cursor {
                line.style(CURSOR)
            } else {
                line
            }
        })
        .collect();
    if lines.is_empty() {
        frame.render_widget(Line::from("Nothing broken here".dark_gray()).centered(), body);
    }
    frame.render_widget(Paragraph::new(lines), body);

    let (first, second) = match list.current() {
        Some(Row::Section(section)) => (section.info().hint.to_owned(), String::new()),
        Some(Row::Record(index)) => {
            let record = &list.records[index];
            (record.reason.clone(), record.place.to_string())
        }
        None => Default::default(),
    };
    let room = width.saturating_sub(2);
    frame.render_widget(format!(" {}", truncate_middle(&first, room)), detail);
    frame.render_widget(format!(" {}", truncate_middle(&second, room)).dark_gray(), place);
    frame.render_widget(status(list, elevated), total);
}

fn title(list: &List) -> Line<'static> {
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

fn status(list: &List, elevated: bool) -> Line<'static> {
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

fn section_row(list: &List, section: Section) -> Line<'static> {
    let arrow = if list.is_folded(section) { "▸" } else { "▾" };
    let (selected, all) = list.count(section);
    let checkbox = match selected {
        _ if !section.info().removable => "   ".into(),
        0 => "[ ]".into(),
        _ if selected == all => "[x]".fg(ACCENT),
        _ => "[-]".fg(ACCENT),
    };
    Line::from(vec![
        format!(" {arrow} ").into(),
        checkbox,
        format!(" {} ", section.info().title).bold().fg(color(section)),
        format!("({all})").dark_gray(),
    ])
}

/// `[ ] ✗ name   reason   admin`, filling the width exactly.
fn record_row(list: &List, index: usize, elevated: bool, width: usize) -> Line<'static> {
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
    list: &List,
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
