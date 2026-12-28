//! The screens for apps, their files and the registry: state and reaction to keys.

mod list_view;
mod page;
mod page_view;

use std::{
    io,
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
};

use anyhow::Result;
use ratatui::{
    crossterm::event::KeyCode, layout::Rect, style::Stylize, text::Line, widgets::Paragraph, Frame,
};

use self::{
    list_view::{draw_list, draw_outcome, draw_question},
    page::{Ask, Page},
    page_view::{draw_ask, draw_page, draw_trashed},
};
use super::{
    api,
    files::{self, Group, Places, Subject},
    records::{Record, Registry, Tool},
    remove::{self, Outcome},
    report, trash,
};
use crate::{
    delete::Mode,
    tui::{
        list::{List, Row},
        view::{centered, list_keys, Keys},
        App, Choice, MenuItem, Screen, Start,
    },
};

/// What the tools for apps work with. Tests replace it.
pub struct System {
    pub registry: Arc<Registry>,
    pub places: Arc<Places>,
    /// Moves one path to the Recycle Bin.
    pub recycle: fn(&Path) -> io::Result<()>,
    /// Starts a program with arguments.
    pub start: fn(&Path, &str) -> io::Result<()>,
    /// Starts `grf` with these arguments as administrator.
    pub restart: fn(&str) -> io::Result<()>,
}

impl Default for System {
    fn default() -> System {
        System {
            registry: Arc::new(Registry::of_this_pc()),
            places: Arc::new(Places::of_this_pc()),
            recycle: api::recycle,
            start: api::start,
            restart: api::run_as_administrator,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTool {
    Records(Tool),
    /// Files of apps that are gone.
    Leftovers,
}

pub const MENU: &[MenuItem] = &[
    MenuItem {
        tool: AppTool::Records(Tool::Apps),
        title: "Installed apps",
        text: "See what they keep on the disk, remove broken ones",
        notes: [
            "All installed apps with a mark. Broken ones can be removed with their files.",
            "Whatever you remove can be brought back.",
        ],
    },
    MenuItem {
        tool: AppTool::Leftovers,
        title: "File leftovers",
        text: "Folders, settings and logs of apps that are gone",
        notes: [
            "Grouped by app. Nothing that an installed app may use is offered.",
            "What you remove goes to the Recycle Bin.",
        ],
    },
    MenuItem {
        tool: AppTool::Records(Tool::Registry),
        title: "Registry",
        text: "Find entries of programs that no longer exist",
        notes: [
            "Only places where nothing else depends on the entry are searched.",
            "What you remove is saved first, so you can bring it back.",
        ],
    },
];

pub enum AppScreen {
    Finding {
        tool: Tool,
        worker: JoinHandle<Result<Vec<Record>>>,
    },
    List(List<Record>),
    /// Asks before anything in the list is removed. It takes no answer before all of the
    /// question was on screen.
    Question {
        list: List<Record>,
        shown: bool,
    },
    Removing {
        tool: Tool,
        worker: JoinHandle<Result<Outcome>>,
    },
    Removed {
        tool: Tool,
        outcome: Result<Outcome>,
    },
    /// Searching for files of apps.
    Looking {
        subject: Subject,
        /// See [`Page::new`].
        preselect: bool,
        worker: JoinHandle<Result<Vec<Group>>>,
    },
    Files(Page),
    Trashing {
        subject: Subject,
        worker: JoinHandle<Result<trash::Outcome>>,
    },
    Trashed {
        subject: Subject,
        outcome: Result<trash::Outcome>,
    },
}

impl AppScreen {
    pub fn is_animated(&self) -> bool {
        matches!(self, AppScreen::Finding { .. } | AppScreen::Looking { .. })
            || self.is_changing_something()
    }

    /// Whether leaving now would end something halfway.
    pub fn is_changing_something(&self) -> bool {
        matches!(self, AppScreen::Removing { .. } | AppScreen::Trashing { .. })
    }

    /// Takes in what is finished.
    pub fn tick(self) -> Screen {
        let failed =
            |error: anyhow::Error| Screen::Start(Start { error: Some(format!("{error:#}")) });
        Screen::Apps(match self {
            AppScreen::Finding { tool, worker } if worker.is_finished() => {
                match worker.join().expect("reading the registry does not panic") {
                    Ok(records) => AppScreen::List(List::new(tool, records)),
                    Err(error) => return failed(error),
                }
            }
            AppScreen::Removing { tool, worker } if worker.is_finished() => {
                let outcome = worker.join().expect("removing entries does not panic");
                AppScreen::Removed { tool, outcome }
            }
            AppScreen::Looking { subject, preselect, worker } if worker.is_finished() => {
                match worker.join().expect("looking for files does not panic") {
                    Ok(groups) => AppScreen::Files(Page::new(subject, groups, preselect)),
                    Err(error) => return failed(error),
                }
            }
            AppScreen::Trashing { subject, worker } if worker.is_finished() => {
                let outcome = worker.join().expect("moving files does not panic");
                AppScreen::Trashed { subject, outcome }
            }
            other => other,
        })
    }

    /// What was done, to leave in the terminal at the end.
    pub fn outcome(&self, elevated: bool) -> Vec<String> {
        match self {
            AppScreen::Removed { outcome: Ok(outcome), .. } => {
                report::outcome_lines(outcome, elevated)
            }
            AppScreen::Trashed { outcome: Ok(outcome), .. } => {
                report::trash_lines(outcome, elevated)
            }
            _ => Vec::new(),
        }
    }
}

impl App {
    pub fn open(&mut self, tool: AppTool) {
        match tool {
            AppTool::Records(tool) => self.list(tool),
            AppTool::Leftovers => self.look(Subject::Leftovers, false),
        }
    }

    /// Lists apps or registry entries.
    pub fn list(&mut self, tool: Tool) {
        let registry = self.system.registry.clone();
        self.choice = Choice::Apps(AppTool::Records(tool));
        self.screen = Screen::Apps(AppScreen::Finding {
            tool,
            worker: thread::spawn(move || tool.find(&registry)),
        });
    }

    /// Shows the files of apps.
    pub fn look(&mut self, subject: Subject, preselect: bool) {
        self.choice = match subject {
            Subject::Apps(_) => Choice::Apps(AppTool::Records(Tool::Apps)),
            Subject::Leftovers => Choice::Apps(AppTool::Leftovers),
        };
        let (registry, places) = (self.system.registry.clone(), self.system.places.clone());
        let wanted = subject.clone();
        let worker = thread::spawn(move || files::find(&registry, &places, &wanted));
        self.screen = Screen::Apps(AppScreen::Looking { subject, preselect, worker });
    }

    pub(crate) fn apps_key(&mut self, code: KeyCode) {
        let Screen::Apps(screen) = &mut self.screen else { return };
        match screen {
            // Leaving the screen drops the result.
            AppScreen::Finding { .. } | AppScreen::Looking { .. } => match code {
                KeyCode::Esc => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            },
            AppScreen::List(list) => match code {
                KeyCode::Char('q') => self.quit = true,
                KeyCode::Esc => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('r') if !self.elevated => self.restart_as_administrator(),
                KeyCode::Char('i') if list.tool == Tool::Apps => {
                    if let Some(Row::Record(index)) = list.current() {
                        let app = list.records[index].clone();
                        self.look(Subject::Apps(vec![app]), false);
                    }
                }
                // Their folders may be left, so these have a page to choose from.
                KeyCode::Char('d')
                    if list.tool == Tool::Apps && list.selected().next().is_some() =>
                {
                    let apps = list.selected().cloned().collect();
                    self.look(Subject::Apps(apps), true);
                }
                KeyCode::Char('d') if list.selected().next().is_some() => {
                    self.change_screen(|screen| match screen {
                        Screen::Apps(AppScreen::List(list)) => {
                            Screen::Apps(AppScreen::Question { list, shown: false })
                        }
                        other => other,
                    });
                }
                code => list.key(code),
            },
            AppScreen::Question { shown, .. } => match code {
                KeyCode::Esc => self.change_screen(|screen| match screen {
                    Screen::Apps(AppScreen::Question { list, .. }) => {
                        Screen::Apps(AppScreen::List(list))
                    }
                    other => other,
                }),
                KeyCode::Char('y') if *shown => self.remove(),
                _ => {}
            },
            // This takes a moment only, and stopping halfway helps nobody.
            AppScreen::Removing { .. } => {}
            AppScreen::Removed { tool, .. } => match code {
                KeyCode::Enter => {
                    let tool = *tool;
                    self.list(tool);
                }
                KeyCode::Esc => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            },
            AppScreen::Files(page) => match (&page.ask, code) {
                (Some(Ask::Uninstalling { .. }), KeyCode::Enter) => {
                    let subject = page.subject.clone();
                    self.look(subject, false);
                }
                (Some(_), KeyCode::Esc) => page.ask = None,
                (Some(Ask::Remove), KeyCode::Char('y')) if page.shown => self.trash(),
                (Some(Ask::Uninstall { .. }), KeyCode::Char('y')) if page.shown => self.uninstall(),
                (Some(_), _) => {}
                (None, KeyCode::Char('q')) => self.quit = true,
                (None, KeyCode::Esc) => match page.subject {
                    Subject::Apps(_) => self.list(Tool::Apps),
                    Subject::Leftovers => self.screen = Screen::Start(Start::default()),
                },
                (None, KeyCode::Char('r')) if !self.elevated => self.restart_as_administrator(),
                (None, code) => page.key(code),
            },
            // What is on its way to the Recycle Bin should arrive there.
            AppScreen::Trashing { .. } => {}
            AppScreen::Trashed { subject, .. } => match code {
                KeyCode::Enter => match subject {
                    Subject::Apps(_) => self.list(Tool::Apps),
                    Subject::Leftovers => self.look(Subject::Leftovers, false),
                },
                KeyCode::Esc => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            },
        }
    }

    fn remove(&mut self) {
        let (registry, mode) = (self.system.registry.clone(), self.mode);
        let folder = match &self.log_folder {
            Ok(folder) => Ok(folder.clone()),
            Err(error) => Err(anyhow::anyhow!("{error:#}")),
        };
        self.change_screen(|screen| match screen {
            Screen::Apps(AppScreen::Question { list, .. }) => {
                let (tool, selected) = (list.tool, list.selected().cloned().collect());
                let worker =
                    thread::spawn(move || remove::run(&registry, tool, selected, mode, &folder?));
                Screen::Apps(AppScreen::Removing { tool, worker })
            }
            other => other,
        });
    }

    /// Moves the selected files to the Recycle Bin and removes the selected records.
    fn trash(&mut self) {
        let (registry, places) = (self.system.registry.clone(), self.system.places.clone());
        let (mode, recycle) = (self.mode, self.system.recycle);
        let folder = match &self.log_folder {
            Ok(folder) => Ok(folder.clone()),
            Err(error) => Err(anyhow::anyhow!("{error:#}")),
        };
        self.change_screen(|screen| match screen {
            Screen::Apps(AppScreen::Files(page)) => {
                let (subject, selection) = (page.subject.clone(), page.selection());
                let worker = thread::spawn(move || {
                    trash::run(&registry, &places, &subject, selection, mode, &folder?, recycle)
                });
                Screen::Apps(AppScreen::Trashing { subject: page.subject, worker })
            }
            other => other,
        });
    }

    fn uninstall(&mut self) {
        let Screen::Apps(AppScreen::Files(page)) = &mut self.screen else { return };
        let Some(Ask::Uninstall { name, program, arguments, by_user }) = page.ask.take() else {
            return;
        };
        // Any program of the user could have written that command.
        if by_user && self.elevated {
            page.error =
                Some("Start grf without administrator rights to uninstall this app".to_owned());
            return;
        }
        if self.mode == Mode::DryRun {
            page.error = Some("Dry run: the uninstaller was not started".to_owned());
            return;
        }
        match (self.system.start)(&program, &arguments) {
            Ok(()) => page.ask(Ask::Uninstalling { name }),
            Err(error) => page.error = Some(format!("cannot start the uninstaller: {error}")),
        }
    }

    fn restart_as_administrator(&mut self) {
        let (tool, error) = match &mut self.screen {
            Screen::Apps(AppScreen::List(List { tool: Tool::Registry, error, .. })) => {
                ("registry", error)
            }
            Screen::Apps(AppScreen::List(List { error, .. })) => ("apps", error),
            Screen::Apps(AppScreen::Files(Page { subject: Subject::Apps(_), error, .. })) => {
                ("apps", error)
            }
            Screen::Apps(AppScreen::Files(Page { error, .. })) => ("leftovers", error),
            _ => return,
        };
        let dry_run = if self.mode == Mode::DryRun { " --dry-run" } else { "" };
        match (self.system.restart)(&format!("{tool}{dry_run}")) {
            Ok(()) => self.quit = true,
            Err(why) => *error = Some(format!("cannot restart as administrator: {why}")),
        }
    }
}

/// Returns the keys that work here.
pub fn draw_apps(
    frame: &mut Frame,
    body: Rect,
    screen: &mut AppScreen,
    mode: Mode,
    elevated: bool,
) -> Keys {
    match screen {
        AppScreen::Finding { .. } => {
            let line = centered(body, body.width, 1);
            frame.render_widget(Line::from("Reading the registry…".bold()).centered(), line);
            vec![("Esc", "back"), ("q", "quit")]
        }
        AppScreen::List(list) => {
            draw_list(frame, body, list, elevated);
            let special: &[_] = if list.tool == Tool::Apps { &[("i", "files")] } else { &[] };
            keys_with_restart(special, elevated)
        }
        AppScreen::Question { list, shown } => {
            draw_list(frame, body, list, elevated);
            *shown = draw_question(frame, body, list, mode, elevated);
            if *shown {
                vec![("y", "remove"), ("Esc", "back")]
            } else {
                vec![("Enlarge the window", "to continue"), ("Esc", "back")]
            }
        }
        AppScreen::Removing { .. } => {
            let line = centered(body, body.width, 1);
            frame.render_widget(Line::from("Saving and removing…".bold()).centered(), line);
            Keys::new()
        }
        AppScreen::Removed { outcome, .. } => {
            draw_outcome(frame, body, outcome, elevated);
            vec![("Enter", "back to the list"), ("Esc", "start"), ("q", "quit")]
        }
        AppScreen::Looking { .. } => {
            let line = centered(body, body.width, 1);
            frame.render_widget(Line::from("Looking for files…".bold()).centered(), line);
            vec![("Esc", "back"), ("q", "quit")]
        }
        AppScreen::Files(page) => {
            draw_page(frame, body, page, elevated);
            if let Some(ask) = &page.ask {
                page.shown = draw_ask(frame, body, page, ask, mode, elevated);
            }
            match &page.ask {
                None => keys_with_restart(&[("u", "uninstall")], elevated),
                Some(Ask::Uninstalling { .. }) => vec![("Enter", "search again"), ("Esc", "back")],
                Some(_) if !page.shown => {
                    vec![("Enlarge the window", "to continue"), ("Esc", "back")]
                }
                Some(Ask::Remove) => vec![("y", "remove"), ("Esc", "back")],
                Some(Ask::Uninstall { .. }) => vec![("y", "uninstall"), ("Esc", "back")],
            }
        }
        AppScreen::Trashing { .. } => {
            let lines = vec![
                Line::from("Moving to the Recycle Bin…".bold()).centered(),
                Line::from(
                    "If something is too big for it, Windows asks you in a window".dark_gray(),
                )
                .centered(),
            ];
            frame.render_widget(Paragraph::new(lines), centered(body, body.width, 2));
            Keys::new()
        }
        AppScreen::Trashed { outcome, .. } => {
            draw_trashed(frame, body, outcome, elevated);
            vec![("Enter", "back to the list"), ("Esc", "start"), ("q", "quit")]
        }
    }
}

/// The keys of a list, and the one for more rights.
fn keys_with_restart(special: &[(&'static str, &'static str)], elevated: bool) -> Keys {
    let mut special = special.to_vec();
    if !elevated {
        special.push(("r", "as administrator"));
    }
    list_keys(&special)
}
