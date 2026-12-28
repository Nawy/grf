//! Draws the current screen. Uses the terminal's own palette, so it follows the theme.

use std::sync::atomic::Ordering::Relaxed;

use ratatui::{
    layout::{Alignment, Constraint, Flex, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, LineGauge, Padding, Paragraph, Wrap},
    Frame,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{
    app::{App, Choice, Cleaning, Confirm, Picker, Scanning, Screen, Search, Start, CONFIRM_WORD},
    docker_view::draw_docker,
    list_view::{draw_list, draw_outcome, draw_question},
    page::Ask,
    page_view::{draw_ask, draw_page, draw_trashed},
    review::{Ages, Review},
};
use crate::{
    clean::Summary,
    delete::Mode,
    format,
    records::Tool,
    report,
    rules::{Category, RiskLevel, CATEGORIES},
    tree::{Row, Tally, Tree},
    win,
};

const DIALOG_WIDTH: u16 = 90;
const MIN_DIALOG_WIDTH: u16 = 50;
pub const ACCENT: Color = Color::Cyan;
const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// Readable on dark and light themes because it sets both colors.
pub const CURSOR: Style = Style::new().fg(Color::White).bg(Color::Indexed(238));

/// Keys with what they do.
pub type Keys = Vec<(&'static str, &'static str)>;

/// Keys of a list, with those in the middle that only some lists have.
pub fn list_keys(special: &[(&'static str, &'static str)], elevated: bool) -> Keys {
    let mut keys =
        vec![("↑↓", "move"), ("←→", "fold"), ("Space", "select"), ("a", "all"), ("d", "remove")];
    keys.extend(special);
    if !elevated {
        keys.push(("r", "as administrator"));
    }
    keys.extend([("Esc", "back"), ("q", "quit")]);
    keys
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [header, body, footer] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(0), Constraint::Length(1)])
            .areas(frame.area());
    draw_header(frame, header, app);
    let list_keys_shown;
    let keys: &[(&str, &str)] = match &mut app.screen {
        Screen::Start(start) => {
            draw_start(frame, body, start, app.choice, app.year);
            match app.choice {
                Choice::Files(Search::OldFiles) => &[
                    ("↑↓", "choose"),
                    ("←→", "change the year"),
                    ("Enter", "continue"),
                    ("q", "quit"),
                ],
                _ => &[("↑↓", "choose"), ("Enter", "continue"), ("q", "quit")],
            }
        }
        Screen::Pick(picker) => {
            draw_picker(frame, body, picker);
            &[("↑↓", "choose"), ("Enter", "scan"), ("Esc", "back"), ("q", "quit")]
        }
        Screen::Scanning(scanning) => {
            draw_scanning(frame, body, scanning);
            &[("Esc", "back"), ("q", "quit")]
        }
        Screen::Sorting(_) => {
            let line = centered(body, body.width, 1);
            frame.render_widget(Line::from("Sorting the results…".bold()).centered(), line);
            &[("Esc", "back"), ("q", "quit")]
        }
        Screen::Finding { .. } => {
            let line = centered(body, body.width, 1);
            frame.render_widget(Line::from("Reading the registry…".bold()).centered(), line);
            &[("Esc", "back"), ("q", "quit")]
        }
        Screen::List(list) => {
            draw_list(frame, body, list, app.elevated);
            let special: &[_] = if list.tool == Tool::Apps { &[("i", "files")] } else { &[] };
            list_keys_shown = list_keys(special, app.elevated);
            &list_keys_shown
        }
        Screen::Question { list, shown } => {
            draw_list(frame, body, list, app.elevated);
            *shown = draw_question(frame, body, list, app.mode, app.elevated);
            if *shown {
                &[("y", "remove"), ("Esc", "back")]
            } else {
                &[("Enlarge the window", "to continue"), ("Esc", "back")]
            }
        }
        Screen::Removing { .. } => {
            let line = centered(body, body.width, 1);
            frame.render_widget(Line::from("Saving and removing…".bold()).centered(), line);
            &[]
        }
        Screen::Removed { outcome, .. } => {
            draw_outcome(frame, body, outcome, app.elevated);
            &[("Enter", "back to the list"), ("Esc", "start"), ("q", "quit")]
        }
        Screen::Looking { .. } => {
            let line = centered(body, body.width, 1);
            frame.render_widget(Line::from("Looking for files…".bold()).centered(), line);
            &[("Esc", "back"), ("q", "quit")]
        }
        Screen::Files(page) => {
            draw_page(frame, body, page, app.elevated);
            if let Some(ask) = &page.ask {
                page.shown = draw_ask(frame, body, page, ask, app.mode, app.elevated);
            }
            match &page.ask {
                None => {
                    list_keys_shown = list_keys(&[("u", "uninstall")], app.elevated);
                    &list_keys_shown
                }
                Some(Ask::Uninstalling { .. }) => &[("Enter", "search again"), ("Esc", "back")],
                Some(_) if !page.shown => &[("Enlarge the window", "to continue"), ("Esc", "back")],
                Some(Ask::Remove) => &[("y", "remove"), ("Esc", "back")],
                Some(Ask::Uninstall { .. }) => &[("y", "uninstall"), ("Esc", "back")],
            }
        }
        Screen::Trashing { .. } => {
            let lines = vec![
                Line::from("Moving to the Recycle Bin…".bold()).centered(),
                Line::from(
                    "If something is too big for it, Windows asks you in a window".dark_gray(),
                )
                .centered(),
            ];
            frame.render_widget(Paragraph::new(lines), centered(body, body.width, 2));
            &[]
        }
        Screen::Trashed { outcome, .. } => {
            draw_trashed(frame, body, outcome, app.elevated);
            &[("Enter", "back to the list"), ("Esc", "start"), ("q", "quit")]
        }
        Screen::Review(review) => {
            draw_review(frame, body, review);
            if review.ages.is_some() {
                &[
                    ("↑↓", "move"),
                    ("←→", "fold"),
                    ("Space", "select"),
                    ("a", "all"),
                    ("d", "remove"),
                    ("q", "quit"),
                ]
            } else {
                &[
                    ("↑↓", "move"),
                    ("←→", "fold"),
                    ("Space", "select"),
                    ("a", "all"),
                    ("Tab", "level"),
                    ("d", "clean"),
                    ("q", "quit"),
                ]
            }
        }
        Screen::Confirm(confirm) => {
            draw_review(frame, body, &mut confirm.review);
            draw_confirm(frame, body, confirm, app.mode, app.elevated);
            if !confirm.shown {
                &[("Enlarge the window", "to continue"), ("Esc", "back")]
            } else if confirm.needs_word {
                &[("Enter", "remove"), ("Esc", "back")]
            } else {
                &[("y", "remove"), ("Esc", "back")]
            }
        }
        Screen::Cleaning(cleaning) => {
            draw_cleaning(frame, body, cleaning, app.mode);
            &[("Esc", "stop")]
        }
        Screen::Docker(screen) => {
            list_keys_shown = draw_docker(frame, body, screen, app.mode);
            &list_keys_shown
        }
        Screen::Done(summary) => {
            draw_done(frame, body, summary, app.elevated);
            &[("Enter", "new search"), ("q", "quit")]
        }
    };
    frame.render_widget(key_hints(keys), footer);
}

fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let title =
        Line::from(vec![" grf ".bold().fg(Color::Black).bg(ACCENT), " get rid of it".dark_gray()]);
    let mut badges = Vec::new();
    if app.mode == Mode::DryRun {
        badges.push(" DRY RUN ".bold().fg(Color::Black).bg(Color::Yellow));
        badges.push(" ".into());
    }
    badges.push(if app.elevated { "administrator ".into() } else { "standard user ".dark_gray() });
    frame.render_widget(title, area);
    frame.render_widget(Line::from(badges).alignment(Alignment::Right), area);
}

fn key_hints(keys: &[(&'static str, &'static str)]) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (key, action) in keys {
        spans.push(key.bold().fg(ACCENT));
        spans.push(format!(" {action}   ").dark_gray());
    }
    Line::from(spans)
}

fn draw_start(frame: &mut Frame, area: Rect, start: &Start, choice: Choice, year: u16) {
    const WIDTH: u16 = 78;
    let options = [
        (
            Choice::Files(Search::Garbage),
            "Garbage files",
            Line::from("Caches, temporary files, unused build output and more"),
        ),
        (
            Choice::Files(Search::OldFiles),
            "Old files",
            Line::from(vec![
                "Not touched since ".into(),
                format!("‹ January {year} ›").bold().fg(ACCENT),
            ]),
        ),
        (
            Choice::Records(Tool::Apps),
            Tool::Apps.title(),
            Line::from("See what they keep on the disk, remove broken ones"),
        ),
        (
            Choice::Leftovers,
            "File leftovers",
            Line::from("Folders, settings and logs of apps that are gone"),
        ),
        (
            Choice::Records(Tool::Registry),
            Tool::Registry.title(),
            Line::from("Find entries of programs that no longer exist"),
        ),
        (Choice::Docker, "Docker", Line::from("Images, build cache and more that nothing uses")),
    ];
    let mut lines = Vec::new();
    for (option, name, text) in options {
        let selected = option == choice;
        let mut spans = vec![
            Span::raw(if selected { " ▸ " } else { "   " }).fg(ACCENT),
            format!("{name:<16}").bold(),
        ];
        spans.extend(text.spans);
        let line = Line::from(spans);
        lines.push(if selected { line.style(CURSOR) } else { line });
        lines.push(Line::default());
    }
    let notes = match choice {
        Choice::Files(Search::Garbage) => {
            ["Safe items are selected for you, the rest is up to you.".to_owned(), "".into()]
        }
        Choice::Files(Search::OldFiles) => [
            format!("Files from {year} on are fine. Older ones are listed for you to review."),
            "Windows, installed programs and their settings are left out.".into(),
        ],
        Choice::Records(Tool::Apps) => [
            "All installed apps with a mark. Broken ones can be removed with their files.".into(),
            "Whatever you remove can be brought back.".into(),
        ],
        Choice::Leftovers => [
            "Grouped by app. Nothing that an installed app may use is offered.".into(),
            "What you remove goes to the Recycle Bin.".into(),
        ],
        Choice::Records(Tool::Registry) => [
            "Only places where nothing else depends on the entry are searched.".into(),
            "What you remove is saved first, so you can bring it back.".into(),
        ],
        Choice::Docker => [
            "Untagged images are selected for you, the rest is up to you.".into(),
            "Docker has to be running. What a container needs is not offered.".into(),
        ],
    };
    lines.extend(notes.map(|note| Line::from(format!("   {note}")).dark_gray()));
    let mut height = lines.len() as u16 + 3;
    if let Some(error) = &start.error {
        // Broken at words, which can take one line more than the width alone suggests.
        let width = usize::from(WIDTH) - 2;
        height += match error.width() + 1 {
            length if length <= width => 1,
            length => length.div_ceil(width) as u16 + 1,
        };
        lines.push(format!(" {error}").red().into());
    }
    let area = centered(area, WIDTH, height);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Color::DarkGray)
        .title(" What should grf look for? ".bold())
        .padding(Padding::top(1));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(block), area);
}

fn draw_picker(frame: &mut Frame, area: Rect, picker: &Picker) {
    const WIDTH: u16 = 78;
    let mut lines = Vec::new();
    for (index, drive) in picker.drives.iter().enumerate() {
        let used = drive.used_ratio();
        let bar_color = match used {
            _ if used >= 0.9 => Color::Red,
            _ if used >= 0.75 => Color::Yellow,
            _ => Color::Green,
        };
        let selected = index == picker.cursor;
        let line = Line::from(vec![
            Span::raw(if selected { " ▸ " } else { "   " }).fg(ACCENT),
            format!("{:<4}", drive.root).bold(),
            pad_end(&truncate_middle(&drive.label, 14), 15).into(),
            Span::raw(format!("{:<6}", drive.filesystem)).dim(),
            format!("[{}]", format::bar(used, 14)).fg(bar_color),
            format!(" {:>3.0}%", used * 100.0).into(),
            format!("  {:>10} free ", format::bytes(drive.free)).into(),
        ]);
        lines.push(if selected { line.style(CURSOR) } else { line });
        lines.push(Line::default());
    }
    if picker.drives.is_empty() {
        lines.push(" No local drives found".into());
    }
    if let Some(error) = &picker.error {
        lines.push(format!(" {error}").red().into());
    }
    let area = centered(area, WIDTH, lines.len() as u16 + 3);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Color::DarkGray)
        .title(" Which drive should be searched? ".bold())
        .padding(Padding::top(1));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_scanning(frame: &mut Frame, area: Rect, scanning: &Scanning) {
    let [status, _, cards, _, stats, _] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(6),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(area);

    let elapsed = scanning.started.elapsed();
    let spinner = SPINNER[(elapsed.as_millis() / 80) as usize % SPINNER.len()];
    let current = scanning.scan.progress.current_folder();
    let room = usize::from(status.width.saturating_sub(13));
    frame.render_widget(
        Line::from(vec![
            format!(" {spinner} ").fg(ACCENT),
            "Scanning ".bold(),
            truncate_middle(&format::path(&current), room).dark_gray(),
        ]),
        status,
    );

    if let Some(since) = scanning.since {
        draw_old_card(frame, cards, scanning.tree.category_total(Category::OldFiles), since);
    } else {
        draw_level_cards(frame, cards, &scanning.tree);
    }

    let progress = &scanning.scan.progress;
    let skipped = progress.denied.load(Relaxed) + progress.gated.load(Relaxed);
    let figures = [
        ("Scanned", format::count(progress.files.load(Relaxed))),
        ("Files/s", format::count(scanning.files_per_second as u64)),
        ("Elapsed", format!("{:.1} s", elapsed.as_secs_f64())),
        ("Skipped", format::count(skipped)),
    ];
    let spans = figures.into_iter().flat_map(|(name, value)| {
        [format!(" {name} ").dark_gray(), value.bold(), Span::raw("   ")]
    });
    frame.render_widget(Line::from_iter(spans), stats);
}

fn draw_old_card(frame: &mut Frame, area: Rect, total: Tally, since: u64) {
    let lines = vec![
        format::bytes(total.bytes).bold().fg(age_color(1.0)).into(),
        format::files(total.files).into(),
        Line::from("Projects and programs still in use are taken out at the end").dark_gray(),
    ];
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(age_color(1.0))
        .title(format!(" Not touched since {} ", win::date(since)).bold())
        .padding(Padding::horizontal(1));
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_level_cards(frame: &mut Frame, area: Rect, tree: &Tree) {
    let columns = Layout::horizontal([Constraint::Fill(1); 3]).spacing(1).areas::<3>(area);
    for (level, column) in RiskLevel::ALL.into_iter().zip(columns) {
        let total = tree.level_total(level);
        let lines = vec![
            format::bytes(total.bytes).bold().fg(level_color(level)).into(),
            format::files(total.files).into(),
            Line::from(level_meaning(level)).dark_gray(),
        ];
        let title = format!(" Level {} · {} ", level.number(), level.name());
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(level_color(level))
            .title(title.bold())
            .padding(Padding::horizontal(1));
        frame.render_widget(Paragraph::new(lines).block(block), column);
    }
}

fn draw_review(frame: &mut Frame, area: Rect, review: &mut Review) {
    let [tabs, top_rule, list, bottom_rule, detail, total] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let heading = match &review.ages {
        Some(ages) => old_heading(&review.tree, ages),
        None => level_tabs(review),
    };
    frame.render_widget(heading, tabs);
    for rule in [top_rule, bottom_rule] {
        frame.render_widget("─".repeat(rule.width.into()).dark_gray(), rule);
    }

    review.fit(list.height.into());
    let width = usize::from(list.width);
    let visible = review.rows.iter().enumerate().skip(review.offset).take(list.height.into());
    let lines: Vec<Line> = visible
        .map(|(index, row)| {
            let line = tree_row(&review.tree, review.ages.as_ref(), row, width);
            if index == review.cursor {
                line.style(CURSOR)
            } else {
                line
            }
        })
        .collect();
    if lines.is_empty() {
        let text = match review.ages {
            Some(_) => "Nothing old to review here",
            None => "Nothing to clean here",
        };
        frame.render_widget(Line::from(text.dark_gray()).centered(), list);
    }
    frame.render_widget(Paragraph::new(lines), list);

    if let Some(row) = review.current() {
        let path = review.tree.path(row.id);
        let hint = review.tree.category_at(row.id).info().hint;
        let text = match format::path(&path) {
            path if path.is_empty() => hint.to_owned(),
            path => path.into_owned(),
        };
        let text = truncate_middle(&text, width.saturating_sub(2));
        frame.render_widget(format!(" {text}").dark_gray(), detail);
    }
    let selected = review.tree.selected();
    frame.render_widget(
        Line::from(vec![
            " Selected ".into(),
            format::bytes(selected.bytes).bold().fg(ACCENT),
            format!(" in {}", format::files(selected.files)).into(),
        ]),
        total,
    );
}

fn old_heading(tree: &Tree, ages: &Ages) -> Line<'static> {
    let mut spans = vec![
        " Not touched since ".into(),
        win::date(ages.since).bold(),
        ", ".into(),
        "oldest".fg(age_color(1.0)),
        " first".into(),
    ];
    let left_out = tree.left_out();
    if left_out.files > 0 {
        let count = format::files(left_out.files);
        spans.push(format!("   {count} in active projects and programs left out").dark_gray());
    }
    Line::from(spans)
}

/// Red for the oldest files, gray for those that only just count as old.
fn age_color(age: f64) -> Color {
    let blend = |gray: f64, red: f64| (gray + (red - gray) * age) as u8;
    Color::Rgb(blend(128.0, 240.0), blend(128.0, 60.0), blend(128.0, 60.0))
}

fn level_tabs(review: &Review) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    let tabs = [None].into_iter().chain(RiskLevel::ALL.map(Some));
    for tab in tabs {
        let (name, total, color) = match tab {
            None => {
                let total: Tally =
                    RiskLevel::ALL.map(|level| review.tree.level_total(level)).into_iter().sum();
                ("All".to_owned(), total, ACCENT)
            }
            Some(level) => (
                format!("L{} {}", level.number(), level.name()),
                review.tree.level_total(level),
                level_color(level),
            ),
        };
        let text = format!(" {name} {} ", format::bytes(total.bytes));
        spans.push(if tab == review.tab {
            text.bold().fg(Color::Black).bg(color)
        } else {
            text.fg(color)
        });
        spans.push(" ".into());
    }
    Line::from(spans)
}

/// `▾ [x] name …   1,420 files   1.85 GB`, filling the width exactly.
/// After a search for old files the date follows, and the age gives the color.
fn tree_row(tree: &Tree, ages: Option<&Ages>, row: &Row, width: usize) -> Line<'static> {
    let (total, selected) = (tree.total_in(row.id), tree.selected_in(row.id));
    let color = level_color(tree.category_at(row.id).level());
    let arrow = match (row.is_folder, row.is_expanded) {
        (false, _) => " ",
        (true, false) => "▸",
        (true, true) => "▾",
    };
    let checkbox = match selected {
        _ if selected == total => "[x]".fg(ACCENT),
        _ if selected.files == 0 => "[ ]".into(),
        _ => "[-]".fg(ACCENT),
    };
    let files = if row.is_folder { format::files(total.files) } else { String::new() };
    let mut figures = format!("{files:>16}{:>12} ", format::bytes(total.bytes));
    let mut style = Style::new();
    if let (Some(ages), 1..) = (ages, row.depth) {
        let touched = tree.touched(row.id);
        figures.push_str(&format!(" {} ", win::date(touched)));
        style = style.fg(age_color(ages.of(touched)));
    } else if ages.is_some() {
        figures.push_str(&" ".repeat(12));
    }

    let lead = format!(" {}{arrow} ", "  ".repeat(row.depth.min(20)));
    let room = width.saturating_sub(lead.width() + 4 + figures.width());
    let label = pad_end(&truncate_middle(&tree.label(row), room), room);
    let label = if row.depth == 0 { label.bold().fg(color) } else { Span::styled(label, style) };
    Line::from(vec![lead.into(), checkbox, " ".into(), label, Span::styled(figures, style)])
}

fn draw_confirm(frame: &mut Frame, area: Rect, confirm: &mut Confirm, mode: Mode, elevated: bool) {
    let tree = &confirm.review.tree;
    let mut lines = Vec::new();
    for level in RiskLevel::ALL {
        let selected = tree.level_selected(level);
        if selected.files > 0 {
            lines.push(Line::from(vec![
                format!("{:<10}", level.name()).bold().fg(level_color(level)),
                format!(
                    "{:>12}{:>18}",
                    format::bytes(selected.bytes),
                    format::files(selected.files)
                )
                .into(),
            ]));
        }
    }
    lines.push(Line::default());
    lines.push(match mode {
        Mode::Delete => "Files are removed permanently, not moved to the Recycle Bin.".into(),
        Mode::DryRun => "Dry run: every step is checked and logged, no file is removed.".into(),
    });
    let restricted: Tally = CATEGORIES
        .iter()
        .filter(|info| info.category.needs_admin())
        .map(|info| tree.category_selected(info.category))
        .sum();
    if restricted.files > 0 && !elevated {
        let note = format!(
            "{} ({}) may be kept: they need administrator rights.",
            format::files(restricted.files),
            format::bytes(restricted.bytes)
        );
        lines.push(note.yellow().into());
    }
    if confirm.needs_word {
        lines.push(Line::default());
        lines.push(
            "Some may be the only copy. Synced files also disappear from the cloud.".red().into(),
        );
        lines.push(Line::from(vec![
            format!("Type {CONFIRM_WORD} to continue: ").into(),
            confirm.typed.clone().bold(),
            "▏".fg(ACCENT),
        ]));
    }
    if let Some(error) = &confirm.error {
        lines.push(Line::default());
        lines.push(error.clone().red().into());
    }
    let title = format!(" Remove {}? ", format::bytes(tree.selected().bytes));
    let border = if confirm.needs_word { Color::Red } else { ACCENT };
    confirm.shown = draw_dialog(frame, area, title, border, lines);
}

fn draw_cleaning(frame: &mut Frame, area: Rect, cleaning: &Cleaning, mode: Mode) {
    let files = cleaning.progress.files.load(Relaxed);
    let bytes = cleaning.progress.bytes.load(Relaxed);
    let ratio = files as f64 / cleaning.total.files.max(1) as f64;
    let area = centered(area, DIALOG_WIDTH, 5);
    let [title, gauge, _, figures, current] =
        Layout::vertical([Constraint::Length(1); 5]).areas(area);
    let heading = match (cleaning.stopping, mode) {
        (true, _) => "Stopping…",
        (false, Mode::Delete) => "Removing files",
        (false, Mode::DryRun) => "Checking files (dry run)",
    };
    frame.render_widget(heading.bold(), title);
    let gauge_widget = LineGauge::default()
        .ratio(ratio.min(1.0))
        .filled_symbol("█")
        .unfilled_symbol("░")
        .filled_style(ACCENT)
        .unfilled_style(Color::DarkGray);
    frame.render_widget(gauge_widget, gauge);
    let text = format!(
        "{} of {}   {} of {}",
        format::count(files),
        format::files(cleaning.total.files),
        format::bytes(bytes),
        format::bytes(cleaning.total.bytes),
    );
    frame.render_widget(text, figures);
    let path = truncate_middle(&format::path(&cleaning.progress.current()), current.width.into());
    frame.render_widget(path.dark_gray(), current);
}

fn draw_done(frame: &mut Frame, area: Rect, summary: &Summary, elevated: bool) {
    let mut lines: Vec<Line> =
        report::summary_lines(summary, elevated).into_iter().map(Line::from).collect();
    lines[0] = lines[0].clone().bold().green();
    draw_dialog(frame, area, " Done ".to_owned(), Color::Green, lines);
}

/// A framed box in the middle of the screen that hides what is below. Returns whether
/// all of it fits.
pub fn draw_dialog(
    frame: &mut Frame,
    area: Rect,
    title: String,
    border: Color,
    lines: Vec<Line>,
) -> bool {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(title.bold())
        .padding(Padding::new(2, 2, 1, 1));
    let inner_width = usize::from(DIALOG_WIDTH.min(area.width).saturating_sub(6)).max(1);
    // Wrapping at words can take one line more than the width alone suggests.
    let height = |line: &Line| match line.width() {
        width if width <= inner_width => 1,
        width => width.div_ceil(inner_width) + 1,
    };
    let height = lines.iter().map(height).sum::<usize>() as u16 + 4;
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let dialog = centered(area, DIALOG_WIDTH, height);
    frame.render_widget(Clear, dialog);
    frame.render_widget(text.block(block), dialog);
    dialog.height == height && dialog.width >= MIN_DIALOG_WIDTH
}

pub fn level_color(level: RiskLevel) -> Color {
    match level {
        RiskLevel::Safe => Color::Green,
        RiskLevel::Caution => Color::Yellow,
        RiskLevel::Review => Color::Red,
    }
}

fn level_meaning(level: RiskLevel) -> &'static str {
    match level {
        RiskLevel::Safe => "nobody will miss it",
        RiskLevel::Caution => "can be recreated",
        RiskLevel::Review => "look before removing",
    }
}

pub fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [area] = Layout::vertical([Constraint::Max(height)]).flex(Flex::Center).areas(area);
    let [area] = Layout::horizontal([Constraint::Max(width)]).flex(Flex::Center).areas(area);
    area
}

/// Pads to a display width; `format!` would count characters instead.
pub fn pad_end(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(text.width())))
}

/// Shortens `C:\Users\Dev\AppData\Cache` to `C:\Users\…\Cache`, keeping both ends.
pub fn truncate_middle(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let Some(room) = width.checked_sub(1) else { return String::new() };
    let tail_room = room.div_ceil(2);
    let head: String = take_width(text.chars(), room - tail_room);
    let tail: String = take_width(text.chars().rev(), tail_room);
    format!("{head}…{}", tail.chars().rev().collect::<String>())
}

fn take_width(chars: impl Iterator<Item = char>, width: usize) -> String {
    let mut used = 0;
    chars
        .take_while(|char| {
            used += char.width().unwrap_or(0);
            used <= width
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_fade_from_red_to_gray() {
        assert_eq!(age_color(1.0), Color::Rgb(240, 60, 60));
        assert_eq!(age_color(0.5), Color::Rgb(184, 94, 94));
        assert_eq!(age_color(0.0), Color::Rgb(128, 128, 128));
    }

    #[test]
    fn truncation_keeps_both_ends_within_the_width() {
        assert_eq!(truncate_middle("short", 10), "short");
        assert_eq!(truncate_middle("0123456789", 7), "012…789");
        assert_eq!(truncate_middle("0123456789", 0), "");
        assert_eq!(truncate_middle("0123456789", 1), "…");
        assert!(truncate_middle("日本語のファイル名", 7).width() <= 7);
    }
}
