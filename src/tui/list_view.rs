//! Draws a list with sections.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Stylize},
    text::Line,
    widgets::Paragraph,
    Frame,
};

use super::{
    list::{Entry, List, Row},
    view::{truncate_middle, ACCENT, CURSOR},
};

/// The lines around the rows of a list.
pub struct Around {
    heading: Rect,
    details: [Rect; 2],
    total: Rect,
}

/// Draws the visible rows, and rules above and below.
pub fn draw_rows<T: Entry>(
    frame: &mut Frame,
    area: Rect,
    list: &mut List<T>,
    if_empty: &'static str,
    draw_row: impl Fn(&List<T>, Row<T::Section>, usize) -> Line<'static>,
) -> Around {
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
    for rule in [top_rule, bottom_rule] {
        frame.render_widget("─".repeat(rule.width.into()).dark_gray(), rule);
    }

    list.fit(body.height.into());
    let visible = list.rows.iter().enumerate().skip(list.offset).take(body.height.into());
    let lines: Vec<Line> = visible
        .map(|(index, row)| {
            let line = draw_row(list, *row, body.width.into());
            if index == list.cursor {
                line.style(CURSOR)
            } else {
                line
            }
        })
        .collect();
    if lines.is_empty() {
        frame.render_widget(Line::from(if_empty.dark_gray()).centered(), body);
    }
    frame.render_widget(Paragraph::new(lines), body);
    Around { heading, details: [detail, place], total }
}

impl Around {
    pub fn draw_texts(
        self,
        frame: &mut Frame,
        heading: Line,
        [first, second]: [String; 2],
        total: Line,
    ) {
        let [detail, place] = self.details;
        let room = usize::from(detail.width).saturating_sub(2);
        frame.render_widget(heading, self.heading);
        frame.render_widget(format!(" {}", truncate_middle(&first, room)), detail);
        frame.render_widget(format!(" {}", truncate_middle(&second, room)).dark_gray(), place);
        frame.render_widget(total, self.total);
    }
}

/// `▾ [-] title (count)`
pub fn section_line<T: Entry>(
    list: &List<T>,
    section: T::Section,
    is_removable: bool,
    title: &str,
    color: Color,
) -> Line<'static> {
    let arrow = if list.is_folded(section) { "▸" } else { "▾" };
    let (selected, all) = list.count(section);
    let checkbox = match selected {
        _ if !is_removable => "   ".into(),
        0 => "[ ]".into(),
        _ if selected == all => "[x]".fg(ACCENT),
        _ => "[-]".fg(ACCENT),
    };
    Line::from(vec![
        format!(" {arrow} ").into(),
        checkbox,
        format!(" {title} ").bold().fg(color),
        format!("({all})").dark_gray(),
    ])
}
