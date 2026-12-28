//! Draws the page with files of apps and what follows from it.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Stylize},
    text::Line,
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::page::{is_restricted, Ask, Page, Row};
use crate::{
    delete::Mode,
    format,
    tui::view::{draw_dialog, pad_end, truncate_middle, ACCENT, CURSOR},
    windows::{
        files::{Item, State, Subject, What},
        report,
        trash::{Outcome, Selection},
    },
};

pub fn draw_page(frame: &mut Frame, area: Rect, page: &mut Page, elevated: bool) {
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
    frame.render_widget(title(page), heading);
    for rule in [top_rule, bottom_rule] {
        frame.render_widget("─".repeat(rule.width.into()).dark_gray(), rule);
    }

    page.fit(body.height.into());
    let width = usize::from(body.width);
    let visible = page.rows.iter().enumerate().skip(page.offset).take(body.height.into());
    let lines: Vec<Line> = visible
        .map(|(index, row)| {
            let line = draw_row(page, *row, elevated, width);
            if index == page.cursor {
                line.style(CURSOR)
            } else {
                line
            }
        })
        .collect();
    if lines.is_empty() {
        frame.render_widget(Line::from("Nothing was left behind".dark_gray()).centered(), body);
    }
    frame.render_widget(Paragraph::new(lines), body);

    let (first, second) = match page.current() {
        Some(Row::State(state)) => (state.hint().to_owned(), String::new()),
        Some(Row::Group(group)) => {
            let group = &page.groups[group];
            let hint = match group.state {
                State::Installed => "Press u to start its uninstaller",
                _ if group.items.is_empty() => "No files were found",
                _ => "",
            };
            (group.reason.clone(), hint.to_owned())
        }
        Some(Row::Record(group)) => {
            let place = page.groups[group].record.as_ref().map(|record| record.place.to_string());
            ("Its entry in the list of installed apps".to_owned(), place.unwrap_or_default())
        }
        Some(Row::Item(group, item)) => {
            let item = &page.groups[group].items[item];
            let text = match &item.keep {
                Some(why) => format!("Stays: {why}"),
                None if item.what == What::Work => {
                    "Made by you, such as saved games. Only selected on its own".to_owned()
                }
                None => {
                    format!(
                        "{}, last changed: {}",
                        format::files(item.size.files),
                        item.size.date()
                    )
                }
            };
            (text, format::path(&item.path).into_owned())
        }
        None => Default::default(),
    };
    let room = width.saturating_sub(2);
    frame.render_widget(format!(" {}", truncate_middle(&first, room)), detail);
    frame.render_widget(format!(" {}", truncate_middle(&second, room)).dark_gray(), place);
    frame.render_widget(status(page, elevated), total);
}

fn title(page: &Page) -> Line<'static> {
    let sizes = page.groups.iter().flat_map(|group| &group.items).map(|item| item.size.bytes);
    let total = format::bytes(sizes.sum());
    match (&page.subject, page.groups.as_slice()) {
        (Subject::Leftovers, groups) => {
            let gone = groups.iter().filter(|group| group.state == State::Gone).count();
            Line::from(vec![
                " File leftovers  ".bold(),
                match gone {
                    1 => "1 app is gone".yellow(),
                    _ => format!("{gone} apps are gone").yellow(),
                },
                format!("  {total} in all").into(),
            ])
        }
        (_, [group]) => {
            Line::from(vec![format!(" {}  ", group.name).bold(), format!("{total} on disk").into()])
        }
        (_, groups) => {
            let title = format!(" {} apps  ", groups.len());
            Line::from(vec![title.bold(), format!("{total} on disk").into()])
        }
    }
}

fn status(page: &Page, elevated: bool) -> Line<'static> {
    if let Some(error) = &page.error {
        return format!(" {error}").red().into();
    }
    let selection = page.selection();
    let bytes = selection.items.iter().map(|item| item.size.bytes).sum();
    let count = selection.items.len() + selection.records.len();
    let mut spans = vec![
        " Selected ".into(),
        count.to_string().bold().fg(ACCENT),
        format!("  {}", format::bytes(bytes)).into(),
    ];
    let restricted = restricted(&selection);
    if restricted > 0 && !elevated {
        let note = format!("   {restricted} need administrator rights: press r to restart grf");
        spans.push(note.yellow());
    }
    Line::from(spans)
}

fn restricted(selection: &Selection) -> usize {
    selection.items.iter().filter(|item| item.restricted).count()
        + selection.records.iter().filter(|record| is_restricted(record)).count()
}

fn draw_row(page: &Page, row: Row, elevated: bool, width: usize) -> Line<'static> {
    let below = page.selectable_in(row);
    let selected = below.iter().filter(|row| page.is_selected(**row)).count();
    let checkbox = match selected {
        _ if below.is_empty() => "   ".into(),
        0 => "[ ]".into(),
        _ if selected == below.len() => "[x]".fg(ACCENT),
        _ => "[-]".fg(ACCENT),
    };
    let arrow = if page.is_folded(row) { "▸" } else { "▾" };
    match row {
        Row::State(state) => {
            let count = page.groups.iter().filter(|group| group.state == state).count();
            Line::from(vec![
                format!(" {arrow} ").into(),
                checkbox,
                format!(" {} ", state.title()).bold().fg(color(state)),
                format!("({count})").dark_gray(),
            ])
        }
        Row::Group(group) => {
            let group = &page.groups[group];
            let bytes = group.items.iter().map(|item| item.size.bytes).sum();
            let size = format!("{:>10} ", format::bytes(bytes));
            let mark = match group.state {
                State::Installed => "✓",
                State::Unknown => "?",
                State::Gone => "✗",
            };
            let room = width.saturating_sub(12 + size.width());
            let name = pad_end(&truncate_middle(&group.name, room), room);
            Line::from(vec![
                format!("  {arrow} ").into(),
                checkbox,
                format!(" {mark} ").fg(color(group.state)),
                name.bold(),
                "  ".into(),
                size.into(),
            ])
        }
        Row::Record(group) => {
            let needs = page.groups[group].record.as_ref().is_some_and(is_restricted);
            let is_marked = needs && !elevated && !below.is_empty();
            let right = if is_marked { " admin " } else { "       " };
            let room = width.saturating_sub(12 + right.width());
            let text = truncate_middle("Entry in the list of installed apps", room);
            Line::from(vec![
                "       ".into(),
                checkbox,
                "  ".into(),
                pad_end(&text, room).into(),
                right.yellow(),
            ])
        }
        Row::Item(group, item) => {
            let item = &page.groups[group].items[item];
            item_row(item, checkbox, elevated, width)
        }
    }
}

/// `[ ]  Settings and data   C:\...   12 MB  2024-05-01  admin`
fn item_row(
    item: &Item,
    checkbox: ratatui::text::Span<'static>,
    elevated: bool,
    width: usize,
) -> Line<'static> {
    let is_marked = item.restricted && !elevated && item.keep.is_none();
    let right = if is_marked { " admin " } else { "       " };
    let numbers = format!("  {:>10}  {:<10}", format::bytes(item.size.bytes), item.size.date());
    let room = width.saturating_sub(13 + right.width() + numbers.width());
    let content_width = (room * 2 / 5).min(48);
    let path_width = room - content_width;
    let content = pad_end(&truncate_middle(&item.content(), content_width), content_width);
    let path = pad_end(&truncate_middle(&format::path(&item.path), path_width), path_width);
    Line::from(vec![
        "       ".into(),
        checkbox,
        "  ".into(),
        content.into(),
        " ".into(),
        path.dark_gray(),
        numbers.into(),
        right.yellow(),
    ])
}

fn color(state: State) -> Color {
    match state {
        State::Gone => Color::Yellow,
        State::Unknown => Color::Gray,
        State::Installed => Color::Green,
    }
}

/// Returns whether all of the question was visible.
pub fn draw_ask(
    frame: &mut Frame,
    area: Rect,
    page: &Page,
    ask: &Ask,
    mode: Mode,
    elevated: bool,
) -> bool {
    let (title, lines) = match ask {
        Ask::Remove => (" Remove these? ".to_owned(), removal(page, mode, elevated)),
        Ask::Uninstall { name, program, arguments, .. } => {
            let mut lines = vec![
                "This starts the app's own uninstaller:".into(),
                Line::from(format!("{} {arguments}", format::path(program)).dark_gray()),
                Line::default(),
                "When it is done, grf looks for what it left behind.".into(),
            ];
            if mode == Mode::DryRun {
                lines.push("Dry run: the uninstaller will not be started.".yellow().into());
            }
            (format!(" Uninstall {name}? "), lines)
        }
        Ask::Uninstalling { name } => (
            format!(" Uninstalling {name} "),
            vec![
                "Its uninstaller has a window of its own. It may be behind this one.".into(),
                Line::default(),
                "Press Enter when it is done.".bold().into(),
            ],
        ),
    };
    draw_dialog(frame, area, title, ACCENT, lines)
}

fn removal(page: &Page, mode: Mode, elevated: bool) -> Vec<Line<'static>> {
    let selection = page.selection();
    let mut lines = Vec::new();
    let mut count = |what: &str, items: Vec<&Item>| {
        if !items.is_empty() {
            let bytes = items.iter().map(|item| item.size.bytes).sum();
            let number = format!("{:>5}  ", items.len()).bold();
            lines.push(Line::from(vec![number, format!("{what:<16}").into(), {
                format!("{:>10}", format::bytes(bytes)).into()
            }]));
        }
    };
    let names = [
        (What::Program, "app folders"),
        (What::Data, "data folders"),
        (What::Shortcut, "shortcuts"),
        (What::CrashReport, "crash reports"),
        (What::Work, "of your files"),
    ];
    for (what, name) in names {
        count(name, selection.items.iter().filter(|item| item.what == what).collect());
    }
    if !selection.records.is_empty() {
        let number = format!("{:>5}  ", selection.records.len()).bold();
        lines.push(Line::from(vec![number, "entries in the list of installed apps".into()]));
    }
    lines.push(Line::default());
    if mode == Mode::DryRun {
        lines.push("Dry run: everything is checked and logged, nothing is removed.".into());
    } else {
        if !selection.items.is_empty() {
            lines.push("Files go to the Recycle Bin. You can restore them from there.".into());
        }
        if !selection.records.is_empty() {
            lines.push("Entries are saved to a file first. Opening it brings them back.".into());
        }
    }
    let restricted = restricted(&selection);
    if restricted > 0 && !elevated {
        let note = format!(
            "{restricted} of them will be kept: they need administrator rights. \
             To remove those too, press Esc and then r."
        );
        lines.push(Line::default());
        lines.push(note.yellow().into());
    }
    lines
}

pub fn draw_trashed(
    frame: &mut Frame,
    area: Rect,
    outcome: &anyhow::Result<Outcome>,
    elevated: bool,
) {
    let (title, color, lines) = match outcome {
        Ok(outcome) => (" Done ", Color::Green, report::trash_lines(outcome, elevated)),
        Err(error) => (" Nothing was removed ", Color::Red, vec![format!("{error:#}")]),
    };
    let lines = lines.into_iter().map(Line::from).collect();
    draw_dialog(frame, area, title.to_owned(), color, lines);
}
