//! Draws the screens for Docker.

use std::sync::atomic::Ordering::Relaxed;

use ratatui::{
    layout::Rect,
    style::{Color, Stylize},
    text::Line,
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::{
    app::CONFIRM_WORD,
    docker::{DockerScreen, Question, Removing},
    list::{List, Row},
    list_view::{draw_rows, section_line},
    view::{centered, draw_dialog, level_color, list_keys, pad_end, truncate_middle, Keys, ACCENT},
};
use crate::{
    delete::Mode,
    docker::{self, Item, Kind},
    format, report,
};

/// Returns the keys that work here.
pub fn draw_docker(frame: &mut Frame, area: Rect, screen: &mut DockerScreen, mode: Mode) -> Keys {
    match screen {
        DockerScreen::Finding(_) => {
            let lines = vec![
                Line::from("Asking Docker…".bold()).centered(),
                Line::from("Measuring large volumes can take a while".dark_gray()).centered(),
            ];
            frame.render_widget(Paragraph::new(lines), centered(area, area.width, 2));
            vec![("Esc", "back"), ("q", "quit")]
        }
        DockerScreen::List(list) => {
            draw_items(frame, area, list);
            // Docker does not care about administrator rights, so no offer to get them.
            list_keys(&[], true)
        }
        DockerScreen::Question(question) => {
            draw_items(frame, area, &mut question.list);
            question.shown = draw_question(frame, area, question, mode);
            match (question.shown, question.needs_word) {
                (false, _) => vec![("Enlarge the window", "to continue"), ("Esc", "back")],
                (true, true) => vec![("Enter", "remove"), ("Esc", "back")],
                (true, false) => vec![("y", "remove"), ("Esc", "back")],
            }
        }
        DockerScreen::Removing(removing) => {
            draw_removing(frame, area, removing, mode);
            match removing.stopping {
                true => vec![("Ctrl+C", "do not wait")],
                false => vec![("Esc", "stop")],
            }
        }
        DockerScreen::Removed(outcome) => {
            let (title, color, lines) = match outcome {
                Ok(outcome) => (" Done ", Color::Green, report::docker_lines(outcome)),
                Err(error) => (" Nothing was removed ", Color::Red, vec![format!("{error:#}")]),
            };
            let lines = lines.into_iter().map(Line::from).collect();
            draw_dialog(frame, area, title.to_owned(), color, lines);
            vec![("Enter", "back to the list"), ("Esc", "start"), ("q", "quit")]
        }
    }
}

fn total<'a>(items: impl Iterator<Item = &'a Item>) -> String {
    format::bytes(items.filter_map(|item| item.size).sum())
}

fn draw_items(frame: &mut Frame, area: Rect, list: &mut List<Item>) {
    let heading = Line::from(vec![
        format!(" Docker {}  ", list.tool.version()).bold(),
        total(list.records.iter()).yellow(),
        " that nothing uses".into(),
    ]);
    let details = match list.current() {
        Some(Row::Section(kind)) => [docker::info(kind).hint.to_owned(), String::new()],
        Some(Row::Record(index)) => {
            let item = &list.records[index];
            [format!("{}  {}", item.name, item.detail), item.id.clone()]
        }
        None => Default::default(),
    };
    let status = Line::from(vec![
        " Selected ".into(),
        total(list.selected()).bold().fg(ACCENT),
        format!(" in {}", report::items(list.selected().count())).into(),
    ]);
    draw_rows(
        frame,
        area,
        list,
        "Docker keeps nothing without need",
        |list, row, width| match row {
            Row::Section(kind) => kind_row(list, kind, width),
            Row::Record(index) => item_row(list, index, width),
        },
    )
    .draw_texts(frame, heading, details, status);
}

fn kind_row(list: &List<Item>, kind: Kind, width: usize) -> Line<'static> {
    let info = docker::info(kind);
    let mut line = section_line(list, kind, true, info.title, level_color(info.level));
    let size = total(list.records.iter().filter(|item| item.kind == kind));
    let room = width.saturating_sub(line.width() + 1);
    line.push_span(format!("{size:>room$} ").bold());
    line
}

/// `[ ] name  detail   size`, filling the width exactly.
fn item_row(list: &List<Item>, index: usize, width: usize) -> Line<'static> {
    let item = &list.records[index];
    let checkbox = if list.is_selected(index) { "[x]".fg(ACCENT) } else { "[ ]".into() };
    let size = format!("{:>12} ", report::docker_size(item));
    let room = width.saturating_sub(10 + size.width());
    let name_width = room / 2;
    let detail_width = room - name_width;
    Line::from(vec![
        "     ".into(),
        checkbox,
        " ".into(),
        pad_end(&truncate_middle(&item.name, name_width), name_width).into(),
        " ".into(),
        pad_end(&truncate_middle(&item.detail, detail_width), detail_width).dark_gray(),
        size.into(),
    ])
}

/// Returns whether all of the question was visible.
fn draw_question(frame: &mut Frame, area: Rect, question: &Question, mode: Mode) -> bool {
    let list = &question.list;
    let mut lines = Vec::new();
    for kind in Kind::ALL {
        let (selected, _) = list.count(kind);
        if selected > 0 {
            let info = docker::info(kind);
            let size = total(list.selected().filter(|item| item.kind == kind));
            lines.push(Line::from(vec![
                format!("{selected:>5}  ").bold(),
                format!("{:<20}", info.title).fg(level_color(info.level)),
                format!("{size:>12}").into(),
            ]));
        }
    }
    lines.push(Line::default());
    lines.push(match mode {
        Mode::Delete => "Docker removes them for good. What is in use by then stays.".into(),
        Mode::DryRun => "Dry run: every item is checked and logged, none is removed.".into(),
    });
    if question.needs_word {
        lines.push(Line::default());
        lines.push("Containers and volumes may hold the only copy of data.".red().into());
        lines.push(Line::from(vec![
            format!("Type {CONFIRM_WORD} to continue: ").into(),
            question.typed.clone().bold(),
            "▏".fg(ACCENT),
        ]));
    }
    let title = format!(" Remove {} from Docker? ", total(list.selected()));
    let border = if question.needs_word { Color::Red } else { ACCENT };
    draw_dialog(frame, area, title, border, lines)
}

fn draw_removing(frame: &mut Frame, area: Rect, removing: &Removing, mode: Mode) {
    let done = removing.progress.files.load(Relaxed);
    let heading = match (removing.stopping, mode) {
        (true, _) => "Stopping after the current item…".to_owned(),
        (false, Mode::Delete) => format!("Removing… {done} of {}", report::items(removing.total)),
        (false, Mode::DryRun) => format!("Checking… {done} of {}", report::items(removing.total)),
    };
    frame.render_widget(Line::from(heading.bold()).centered(), centered(area, area.width, 1));
}
