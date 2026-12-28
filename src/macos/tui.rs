//! The screens for apps and their files: state, reaction to keys and drawing.

use std::{
    io,
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
};

use anyhow::{anyhow, Result};
use ratatui::{
    crossterm::event::KeyCode,
    layout::Rect,
    style::{Color, Stylize},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::{
    api,
    apps::{self, App as MacApp, AppState, Places},
    files::{self, Group, Item, State, Subject, What},
    in_use::InUse,
    report,
    trash::{self, Outcome},
};
use crate::{
    delete::Mode,
    format,
    tui::{
        list::{Entry, List, Row},
        list_view::{draw_rows, section_line},
        view::{centered, draw_dialog, list_keys, pad_end, truncate_middle, Keys, ACCENT},
        App, Choice, MenuItem, Screen, Start,
    },
};

/// What the tools for apps work with. Tests replace it.
pub struct System {
    pub places: Arc<Places>,
    /// Moves one path to the Trash.
    pub trash: fn(&Path) -> io::Result<()>,
}

impl Default for System {
    fn default() -> System {
        System { places: Arc::new(Places::of_this_mac()), trash: api::trash }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTool {
    Apps,
    /// Files of apps that are gone.
    Leftovers,
}

pub const MENU: &[MenuItem] = &[
    MenuItem {
        tool: AppTool::Apps,
        title: "Installed apps",
        text: "See what they keep on the disk, remove unused ones",
        notes: [
            "Broken and unused apps come first. Each can go with everything it stored.",
            "What you remove goes to the Trash.",
        ],
    },
    MenuItem {
        tool: AppTool::Leftovers,
        title: "File leftovers",
        text: "Data, settings and caches of apps that are gone",
        notes: [
            "Grouped by app. Nothing that an installed app may use is offered.",
            "What you remove goes to the Trash.",
        ],
    },
];

pub enum AppScreen {
    Finding(JoinHandle<Vec<MacApp>>),
    Apps(List<MacApp>),
    /// Searching for files of apps.
    Looking {
        subject: Subject,
        worker: JoinHandle<Vec<Group>>,
    },
    Files(List<File>),
    /// Asks before anything is moved. It takes no answer before all of the question was on
    /// screen.
    Question {
        list: List<File>,
        shown: bool,
    },
    Trashing {
        subject: Subject,
        worker: JoinHandle<Result<Outcome>>,
    },
    Trashed {
        subject: Subject,
        outcome: Result<Outcome>,
    },
}

impl Entry for MacApp {
    type Section = AppState;
    type Tool = ();

    fn section(&self) -> AppState {
        self.state
    }

    fn is_removable(&self) -> bool {
        self.state != AppState::OfApple
    }

    fn starts_folded(section: AppState) -> bool {
        section == AppState::OfApple
    }
}

/// One item in a list of groups.
#[derive(Debug, Clone)]
pub struct File {
    pub item: Item,
    section: GroupId,
    starts_selected: bool,
}

/// The place of a group in [`Found::names`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupId {
    state: State,
    index: usize,
}

/// What a list of files came from.
pub struct Found {
    pub subject: Subject,
    names: Vec<String>,
}

impl Entry for File {
    type Section = GroupId;
    type Tool = Found;

    fn section(&self) -> GroupId {
        self.section
    }

    fn is_removable(&self) -> bool {
        self.item.keep.is_none()
    }

    fn starts_selected(&self) -> bool {
        self.starts_selected
    }

    fn starts_folded(section: GroupId) -> bool {
        section.state == State::Unknown
    }
}

/// The app itself is selected from the start, and its files are for the user to choose.
fn list_of_files(subject: Subject, groups: Vec<Group>) -> List<File> {
    let names = groups.iter().map(|group| group.name.clone()).collect();
    let files = groups.into_iter().enumerate().flat_map(|(index, group)| {
        let section = GroupId { state: group.state, index };
        group.items.into_iter().map(move |item| {
            let starts_selected = item.what == What::App && item.keep.is_none();
            File { item, section, starts_selected }
        })
    });
    List::new(Found { subject, names }, files.collect())
}

impl AppScreen {
    pub fn is_animated(&self) -> bool {
        matches!(self, AppScreen::Finding(_) | AppScreen::Looking { .. })
            || self.is_changing_something()
    }

    /// Whether leaving now would end something halfway.
    pub fn is_changing_something(&self) -> bool {
        matches!(self, AppScreen::Trashing { .. })
    }

    /// Takes in what is finished.
    pub fn tick(self) -> Screen {
        Screen::Apps(match self {
            AppScreen::Finding(worker) if worker.is_finished() => {
                let apps = worker.join().expect("looking for apps does not panic");
                AppScreen::Apps(List::new((), apps))
            }
            AppScreen::Looking { subject, worker } if worker.is_finished() => {
                let groups = worker.join().expect("looking for files does not panic");
                AppScreen::Files(list_of_files(subject, groups))
            }
            AppScreen::Trashing { subject, worker } if worker.is_finished() => {
                let outcome = worker.join().expect("moving files does not panic");
                AppScreen::Trashed { subject, outcome }
            }
            other => other,
        })
    }

    /// What was done, to leave in the terminal at the end.
    pub fn outcome(&self, _elevated: bool) -> Vec<String> {
        match self {
            AppScreen::Trashed { outcome: Ok(outcome), .. } => report::trash_lines(outcome),
            _ => Vec::new(),
        }
    }
}

impl App {
    pub fn open(&mut self, tool: AppTool) {
        self.choice = Choice::Apps(tool);
        match tool {
            AppTool::Apps => {
                let places = self.system.places.clone();
                let worker = thread::spawn(move || apps::find(&places));
                self.screen = Screen::Apps(AppScreen::Finding(worker));
            }
            AppTool::Leftovers => self.look(Subject::Leftovers),
        }
    }

    fn look(&mut self, subject: Subject) {
        let (places, wanted) = (self.system.places.clone(), subject.clone());
        let worker = thread::spawn(move || files::find(&places, &wanted, &InUse::now()));
        self.screen = Screen::Apps(AppScreen::Looking { subject, worker });
    }

    /// Back to where the files on screen were chosen.
    fn leave_files(&mut self, subject: &Subject) {
        match subject {
            Subject::Apps(_) => self.open(AppTool::Apps),
            Subject::Leftovers => self.screen = Screen::Start(Start::default()),
        }
    }

    pub(crate) fn apps_key(&mut self, code: KeyCode) {
        let Screen::Apps(screen) = &mut self.screen else { return };
        match (screen, code) {
            // What is on its way to the Trash should arrive there.
            (AppScreen::Trashing { .. }, _) => {}
            (AppScreen::Question { .. }, KeyCode::Esc) => {
                self.change_screen(|screen| match screen {
                    Screen::Apps(AppScreen::Question { list, .. }) => {
                        Screen::Apps(AppScreen::Files(list))
                    }
                    other => other,
                });
            }
            (AppScreen::Question { shown, .. }, code) => {
                if *shown && code == KeyCode::Char('y') {
                    self.trash();
                }
            }
            (_, KeyCode::Char('q')) => self.quit = true,
            (AppScreen::Files(list), KeyCode::Esc) => {
                let subject = list.tool.subject.clone();
                self.leave_files(&subject);
            }
            (_, KeyCode::Esc) => self.screen = Screen::Start(Start::default()),
            (AppScreen::Apps(list), KeyCode::Char('d') | KeyCode::Char('i')) => {
                let mut paths: Vec<_> = list.selected().map(|app| app.path.clone()).collect();
                if let (true, Some(Row::Record(index))) = (paths.is_empty(), list.current()) {
                    paths.push(list.records[index].path.clone());
                }
                if !paths.is_empty() {
                    self.look(Subject::Apps(paths));
                }
            }
            (AppScreen::Apps(list), code) => list.key(code),
            (AppScreen::Files(list), KeyCode::Char('d')) if list.selected().next().is_some() => {
                self.change_screen(|screen| match screen {
                    Screen::Apps(AppScreen::Files(list)) => {
                        Screen::Apps(AppScreen::Question { list, shown: false })
                    }
                    other => other,
                });
            }
            (AppScreen::Files(list), code) => {
                // Nobody should select what they have not seen.
                let is_hidden = matches!(list.current(),
                    Some(Row::Section(section)) if list.is_folded(section));
                let unfold = is_hidden && code == KeyCode::Char(' ');
                list.key(if unfold { KeyCode::Right } else { code });
            }
            (AppScreen::Trashed { subject, .. }, KeyCode::Enter) => match subject {
                Subject::Apps(_) => self.open(AppTool::Apps),
                Subject::Leftovers => self.open(AppTool::Leftovers),
            },
            (AppScreen::Finding(_) | AppScreen::Looking { .. } | AppScreen::Trashed { .. }, _) => {}
        }
    }

    fn trash(&mut self) {
        let (places, mode, trash) = (self.system.places.clone(), self.mode, self.system.trash);
        let folder = match &self.log_folder {
            Ok(folder) => Ok(folder.clone()),
            Err(error) => Err(anyhow!("{error:#}")),
        };
        self.change_screen(|screen| match screen {
            Screen::Apps(AppScreen::Question { list, .. }) => {
                let selection = list.selected().map(|file| file.item.clone()).collect();
                let subject = list.tool.subject.clone();
                let worker = thread::spawn(move || {
                    trash::run(&places, &subject, selection, mode, &folder?, trash)
                });
                Screen::Apps(AppScreen::Trashing { subject: list.tool.subject, worker })
            }
            other => other,
        });
    }
}

/// Returns the keys that work here.
pub fn draw_apps(
    frame: &mut Frame,
    area: Rect,
    screen: &mut AppScreen,
    mode: Mode,
    _elevated: bool,
) -> Keys {
    let mut wait = |text: &'static str, note: &'static str| {
        let lines =
            vec![Line::from(text.bold()).centered(), Line::from(note.dark_gray()).centered()];
        frame.render_widget(Paragraph::new(lines), centered(area, area.width, 2));
    };
    match screen {
        AppScreen::Finding(_) => {
            wait("Looking at your apps…", "Measuring large ones takes a moment");
            vec![("Esc", "back"), ("q", "quit")]
        }
        AppScreen::Looking { .. } => {
            wait("Looking for files…", "macOS may ask whether your terminal may see them");
            vec![("Esc", "back"), ("q", "quit")]
        }
        AppScreen::Trashing { .. } => {
            wait("Moving to the Trash…", "");
            Keys::new()
        }
        AppScreen::Apps(list) => {
            draw_app_list(frame, area, list);
            list_keys(&[("i", "files")])
        }
        AppScreen::Files(list) => {
            draw_files(frame, area, list);
            list_keys(&[])
        }
        AppScreen::Question { list, shown } => {
            draw_files(frame, area, list);
            *shown = draw_question(frame, area, list, mode);
            if *shown {
                vec![("y", "move to the Trash"), ("Esc", "back")]
            } else {
                vec![("Enlarge the window", "to continue"), ("Esc", "back")]
            }
        }
        AppScreen::Trashed { outcome, .. } => {
            let (title, color, lines) = match outcome {
                Ok(outcome) => (" Done ", Color::Green, report::trash_lines(outcome)),
                Err(error) => (" Nothing was moved ", Color::Red, vec![format!("{error:#}")]),
            };
            let lines = lines.into_iter().map(Line::from).collect();
            draw_dialog(frame, area, title.to_owned(), color, lines);
            vec![("Enter", "back to the list"), ("Esc", "start"), ("q", "quit")]
        }
    }
}

fn draw_app_list(frame: &mut Frame, area: Rect, list: &mut List<MacApp>) {
    let details = match list.current() {
        Some(Row::Section(state)) => [state.hint().to_owned(), String::new()],
        Some(Row::Record(index)) => {
            let app = &list.records[index];
            [format!("{}  {}", app.reason, app.id), format::path(&app.path).into_owned()]
        }
        None => Default::default(),
    };
    let of_state = |state| list.records.iter().filter(|app| app.state == state).count();
    let title = Line::from(vec![
        " Installed apps  ".bold(),
        format!("{} broken", of_state(AppState::Broken)).red(),
        format!(", {} unused", of_state(AppState::Unused)).yellow(),
        format!(" of {}", list.records.len()).into(),
    ]);
    let bytes = list.selected().map(|app| app.size.bytes).sum();
    let status = selected(list.selected().count(), bytes);
    draw_rows(frame, area, list, "No apps found", |list, row, width| match row {
        Row::Section(state) => {
            let color = state_color(state);
            section_line(list, state, state != AppState::OfApple, state.title(), color)
        }
        Row::Record(index) => {
            let app = &list.records[index];
            let texts = [app.name.clone(), app.reason.clone()];
            let numbers = format!("{:>10} ", format::bytes(app.size.bytes));
            row_line(list, index, texts, numbers, width)
        }
    })
    .draw_texts(frame, title, details, status);
}

fn draw_files(frame: &mut Frame, area: Rect, list: &mut List<File>) {
    let details = match list.current() {
        Some(Row::Section(group)) => [group.state.hint().to_owned(), String::new()],
        Some(Row::Record(index)) => {
            let item = &list.records[index].item;
            let text = match &item.keep {
                Some(why) => format!("Stays: {why}"),
                None => {
                    let files = format::files(item.size.files);
                    format!("{files}, last changed {}", item.size.date())
                }
            };
            [text, format::path(&item.path).into_owned()]
        }
        None => Default::default(),
    };
    let all: u64 = list.records.iter().map(|file| file.item.size.bytes).sum();
    let all = format::bytes(all);
    let title = match (&list.tool.subject, list.tool.names.as_slice()) {
        (Subject::Leftovers, names) => Line::from(vec![
            " File leftovers  ".bold(),
            format!("{} groups", names.len()).yellow(),
            format!("  {all} in all").into(),
        ]),
        (_, [name]) => {
            Line::from(vec![format!(" {name}  ").bold(), format!("{all} on disk").into()])
        }
        (_, names) => Line::from(vec![
            format!(" {} apps  ", names.len()).bold(),
            format!("{all} on disk").into(),
        ]),
    };
    let bytes = list.selected().map(|file| file.item.size.bytes).sum();
    let status = selected(list.selected().count(), bytes);
    draw_rows(frame, area, list, "Nothing was left behind", |list, row, width| match row {
        Row::Section(group) => {
            let name = &list.tool.names[group.index];
            let (name, color) = match group.state {
                State::Installed => (name.clone(), Color::Green),
                State::Gone => (name.clone(), Color::Yellow),
                State::Unknown => (format!("? {name}"), Color::Gray),
            };
            section_line(list, group, true, &truncate_middle(&name, 60), color)
        }
        Row::Record(index) => {
            let item = &list.records[index].item;
            let texts = [item.what.title().to_owned(), format::path(&item.path).into_owned()];
            let size = format::bytes(item.size.bytes);
            row_line(list, index, texts, format!("{size:>10}  {:<10} ", item.size.date()), width)
        }
    })
    .draw_texts(frame, title, details, status);
}

fn selected(count: usize, bytes: u64) -> Line<'static> {
    Line::from(vec![
        " Selected ".into(),
        count.to_string().bold().fg(ACCENT),
        format!("  {}", format::bytes(bytes)).into(),
    ])
}

/// `[ ] first   second   numbers`, filling the width exactly.
fn row_line<T: Entry>(
    list: &List<T>,
    index: usize,
    [first, second]: [String; 2],
    numbers: String,
    width: usize,
) -> Line<'static> {
    let checkbox = match (list.is_removable(index), list.is_selected(index)) {
        (false, _) => "   ".into(),
        (true, false) => "[ ]".into(),
        (true, true) => "[x]".fg(ACCENT),
    };
    let room = width.saturating_sub(11 + numbers.width());
    let first_width = (room * 2 / 5).min(36);
    let second_width = room - first_width;
    Line::from(vec![
        "     ".into(),
        checkbox,
        " ".into(),
        pad_end(&truncate_middle(&first, first_width), first_width).into(),
        "  ".into(),
        pad_end(&truncate_middle(&second, second_width), second_width).dark_gray(),
        Span::raw(numbers),
    ])
}

fn state_color(state: AppState) -> Color {
    match state {
        AppState::Broken => Color::Red,
        AppState::Unused => Color::Yellow,
        AppState::Used => Color::Green,
        AppState::OfApple => Color::Gray,
    }
}

/// Returns whether all of the question was visible.
fn draw_question(frame: &mut Frame, area: Rect, list: &List<File>, mode: Mode) -> bool {
    let kinds =
        [What::App, What::Data, What::Settings, What::Cache, What::Logs, What::BackgroundJob];
    let mut lines = Vec::new();
    for what in kinds {
        let of_kind = || list.selected().map(|file| &file.item).filter(|item| item.what == what);
        if of_kind().next().is_some() {
            let bytes = format::bytes(of_kind().map(|item| item.size.bytes).sum());
            lines.push(Line::from(vec![
                format!("{:>5}  ", of_kind().count()).bold(),
                format!("{:<16}{bytes:>10}", what.title()).into(),
            ]));
        }
    }
    lines.push(Line::default());
    lines.push(match mode {
        Mode::Delete => "You can put them back from there until you empty the Trash.".into(),
        Mode::DryRun => "Dry run: everything is checked and logged, nothing is moved.".into(),
    });
    let title = " Move these to the Trash? ".to_owned();
    draw_dialog(frame, area, title, ACCENT, lines)
}
