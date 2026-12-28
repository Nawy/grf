//! State of the interface and its reaction to keys and time.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{atomic::Ordering::Relaxed, mpsc::TryRecvError, Arc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{
    docker::DockerScreen,
    list::{List, Row},
    page::{Ask, Page},
    review::Review,
};
use crate::{
    clean::{self, Log, Summary},
    delete::Mode,
    docker::{self, Docker},
    files::{self, Group, Places, Subject},
    records::{Record, Registry, Tool},
    remove::{self, Outcome},
    rules::{OldFiles, RiskLevel, RuleSet},
    scan::{self, Scan},
    trash,
    tree::{Tally, Tree},
    win::{self, Drive},
};

/// Longest time spent on incoming results before the screen is drawn again.
const TICK_BUDGET: Duration = Duration::from_millis(25);
/// How often the files-per-second figure is refreshed.
const RATE_WINDOW: Duration = Duration::from_millis(500);

pub struct App {
    pub screen: Screen,
    pub mode: Mode,
    pub elevated: bool,
    pub quit: bool,
    pub log_folder: Result<PathBuf>,
    pub choice: Choice,
    pub registry: Arc<Registry>,
    pub places: Arc<Places>,
    /// Moves one path to the Recycle Bin.
    pub recycle: fn(&Path) -> io::Result<()>,
    /// Starts a program with arguments.
    pub start: fn(&Path, &str) -> io::Result<()>,
    /// Starts `grf` with these arguments as administrator.
    pub restart: fn(&str) -> io::Result<()>,
    /// Finds Docker on this computer.
    pub docker: Arc<dyn Fn() -> Result<Docker, docker::Error> + Send + Sync>,
    /// In a search for old files, everything from this year on is fine.
    pub year: u16,
    /// Folder from the command line; without it the user picks a drive.
    pub target: Option<PathBuf>,
    rules: fn(Search, u16) -> RuleSet,
}

/// The tools on the start screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Files(Search),
    Records(Tool),
    /// Files of apps that are gone.
    Leftovers,
    Docker,
}

const CHOICES: [Choice; 6] = [
    Choice::Files(Search::Garbage),
    Choice::Files(Search::OldFiles),
    Choice::Records(Tool::Apps),
    Choice::Leftovers,
    Choice::Records(Tool::Registry),
    Choice::Docker,
];

impl Choice {
    fn step(self, by: isize) -> Choice {
        let position = CHOICES.iter().position(|choice| *choice == self).unwrap_or(0);
        CHOICES[position.saturating_add_signed(by).min(CHOICES.len() - 1)]
    }
}

/// What files to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    Garbage,
    OldFiles,
}

impl Search {
    /// Rules for real drives.
    pub fn rules(self, year: u16) -> RuleSet {
        match self {
            Search::Garbage => RuleSet::for_this_pc(),
            Search::OldFiles => RuleSet::old_files_on_this_pc(year),
        }
    }
}

const OLD_FILES: Choice = Choice::Files(Search::OldFiles);

/// Earliest year to choose.
const FIRST_YEAR: u16 = 1990;

pub enum Screen {
    Start(Start),
    Pick(Picker),
    Scanning(Scanning),
    /// Putting the results in order, which takes seconds for millions of files.
    Sorting(Sorting),
    Review(Review),
    Confirm(Confirm),
    Cleaning(Cleaning),
    Done(Summary),
    Finding {
        tool: Tool,
        worker: JoinHandle<Result<Vec<Record>>>,
    },
    List(List<Record>),
    /// Asks before anything in the list is removed. See [`Confirm::shown`].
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
    Docker(DockerScreen),
}

/// The choice of what to look for.
#[derive(Default)]
pub struct Start {
    /// Why the search did not start.
    pub error: Option<String>,
}

/// What has to be typed before files that need a review are removed.
pub const CONFIRM_WORD: &str = "CONFIRM";

/// The question before anything is removed, on top of the review.
pub struct Confirm {
    pub review: Review,
    pub needs_word: bool,
    pub typed: String,
    /// Whether the whole dialog has been on screen. It takes no answer before that, so
    /// keys typed ahead or a window that is too small cannot confirm something unseen.
    pub shown: bool,
    pub error: Option<String>,
}

pub struct Cleaning {
    pub progress: Arc<clean::Progress>,
    pub total: Tally,
    pub stopping: bool,
    worker: JoinHandle<Summary>,
}

pub struct Sorting {
    /// See [`Scanning::since`].
    since: Option<u64>,
    worker: JoinHandle<Tree>,
}

pub struct Picker {
    search: Search,
    pub drives: Vec<Drive>,
    pub cursor: usize,
    /// Why the last choice did not work.
    pub error: Option<String>,
}

pub struct Scanning {
    pub root: PathBuf,
    pub scan: Scan,
    pub tree: Tree,
    /// The date of a search for old files.
    pub since: Option<u64>,
    pub started: Instant,
    pub files_per_second: f64,
    rate_sample: (Instant, u64),
}

impl App {
    pub fn new(mode: Mode, rules: fn(Search, u16) -> RuleSet) -> App {
        App {
            screen: Screen::Start(Start::default()),
            mode,
            elevated: win::is_elevated(),
            quit: false,
            log_folder: Log::default_folder(),
            choice: Choice::Files(Search::Garbage),
            registry: Arc::new(Registry::of_this_pc()),
            places: Arc::new(Places::of_this_pc()),
            recycle: win::recycle,
            start: win::start,
            restart: win::run_as_administrator,
            docker: Arc::new(Docker::local),
            year: win::current_year(),
            target: None,
            rules,
        }
    }

    /// Starts scanning `root`, a real path from [`scan::resolve`].
    fn scan(&mut self, search: Search, root: PathBuf) -> Result<()> {
        self.scan_with(root, (self.rules)(search, self.year))
    }

    /// Lists apps or registry entries.
    pub fn list(&mut self, tool: Tool) {
        let registry = self.registry.clone();
        self.choice = Choice::Records(tool);
        self.screen = Screen::Finding { tool, worker: thread::spawn(move || tool.find(&registry)) };
    }

    /// Shows the files of apps.
    pub fn look(&mut self, subject: Subject, preselect: bool) {
        self.choice = match subject {
            Subject::Apps(_) => Choice::Records(Tool::Apps),
            Subject::Leftovers => Choice::Leftovers,
        };
        let (registry, places) = (self.registry.clone(), self.places.clone());
        let wanted = subject.clone();
        let worker = thread::spawn(move || files::find(&registry, &places, &wanted));
        self.screen = Screen::Looking { subject, preselect, worker };
    }

    pub fn scan_with(&mut self, root: PathBuf, rules: RuleSet) -> Result<()> {
        let now = Instant::now();
        let since = rules.as_old_files().map(OldFiles::since);
        self.screen = Screen::Scanning(Scanning {
            since,
            scan: Scan::start(root.clone(), rules)?,
            tree: Tree::new(root.clone()),
            root,
            started: now,
            files_per_second: 0.0,
            rate_sample: (now, 0),
        });
        Ok(())
    }

    /// Whether the screen changes without any key press.
    pub fn is_animated(&self) -> bool {
        if let Screen::Docker(screen) = &self.screen {
            return screen.is_animated();
        }
        matches!(
            self.screen,
            Screen::Scanning(_)
                | Screen::Sorting(_)
                | Screen::Cleaning(_)
                | Screen::Finding { .. }
                | Screen::Removing { .. }
                | Screen::Looking { .. }
                | Screen::Trashing { .. }
        )
    }

    /// Takes in background results. Returns whether more are already waiting.
    pub fn tick(&mut self) -> bool {
        match &mut self.screen {
            Screen::Scanning(scanning) => match scanning.receive() {
                Received::Waiting => return true,
                Received::UpToDate => {}
                Received::Finished => self.change_screen(|screen| match screen {
                    Screen::Scanning(Scanning { mut tree, since, .. }) => {
                        let worker = thread::spawn(move || {
                            tree.finish();
                            tree
                        });
                        Screen::Sorting(Sorting { since, worker })
                    }
                    other => other,
                }),
            },
            Screen::Sorting(sorting) if sorting.worker.is_finished() => {
                self.change_screen(|screen| match screen {
                    Screen::Sorting(Sorting { since, worker }) => {
                        let tree = worker.join().expect("sorting does not panic");
                        Screen::Review(Review::new(tree, since))
                    }
                    other => other,
                });
            }
            Screen::Cleaning(cleaning) if cleaning.worker.is_finished() => {
                self.change_screen(|screen| match screen {
                    Screen::Cleaning(cleaning) => {
                        Screen::Done(cleaning.worker.join().expect("the cleanup does not panic"))
                    }
                    other => other,
                });
            }
            Screen::Finding { worker, .. } if worker.is_finished() => {
                self.change_screen(|screen| match screen {
                    Screen::Finding { tool, worker } => {
                        match worker.join().expect("reading the registry does not panic") {
                            Ok(records) => Screen::List(List::new(tool, records)),
                            Err(error) => {
                                Screen::Start(Start { error: Some(format!("{error:#}")) })
                            }
                        }
                    }
                    other => other,
                });
            }
            Screen::Removing { worker, .. } if worker.is_finished() => {
                self.change_screen(|screen| match screen {
                    Screen::Removing { tool, worker } => {
                        let outcome = worker.join().expect("removing entries does not panic");
                        Screen::Removed { tool, outcome }
                    }
                    other => other,
                });
            }
            Screen::Looking { worker, .. } if worker.is_finished() => {
                self.change_screen(|screen| match screen {
                    Screen::Looking { subject, preselect, worker } => {
                        match worker.join().expect("looking for files does not panic") {
                            Ok(groups) => Screen::Files(Page::new(subject, groups, preselect)),
                            Err(error) => {
                                Screen::Start(Start { error: Some(format!("{error:#}")) })
                            }
                        }
                    }
                    other => other,
                });
            }
            Screen::Trashing { worker, .. } if worker.is_finished() => {
                self.change_screen(|screen| match screen {
                    Screen::Trashing { subject, worker } => {
                        let outcome = worker.join().expect("moving files does not panic");
                        Screen::Trashed { subject, outcome }
                    }
                    other => other,
                });
            }
            Screen::Docker(screen) if screen.is_animated() => {
                self.change_screen(|screen| match screen {
                    Screen::Docker(screen) => screen.tick(),
                    other => other,
                });
            }
            _ => {}
        }
        false
    }

    /// Replaces the screen with one made from its parts.
    pub(super) fn change_screen(&mut self, change: impl FnOnce(Screen) -> Screen) {
        let placeholder = Screen::Start(Start::default());
        self.screen = change(std::mem::replace(&mut self.screen, placeholder));
    }

    pub fn key(&mut self, key: KeyEvent) {
        let ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl_c
            && !matches!(
                self.screen,
                Screen::Cleaning(_)
                    | Screen::Removing { .. }
                    | Screen::Trashing { .. }
                    | Screen::Docker(DockerScreen::Removing(_))
            )
        {
            self.quit = true;
            return;
        }
        if !ctrl_c && key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
            return;
        }
        match &mut self.screen {
            Screen::Start(_) => match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.choice = self.choice.step(-1),
                KeyCode::Down | KeyCode::Char('j') => self.choice = self.choice.step(1),
                KeyCode::Left | KeyCode::Char('h') if self.choice == OLD_FILES => {
                    self.year = (self.year - 1).max(FIRST_YEAR);
                }
                KeyCode::Right | KeyCode::Char('l') if self.choice == OLD_FILES => {
                    self.year = (self.year + 1).min(win::current_year());
                }
                KeyCode::Enter => self.leave_start(),
                KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
                _ => {}
            },
            Screen::Pick(picker) => match key.code {
                KeyCode::Up | KeyCode::Char('k') => picker.cursor = picker.cursor.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    picker.cursor = (picker.cursor + 1).min(picker.drives.len().saturating_sub(1));
                }
                KeyCode::Enter => self.scan_picked(),
                KeyCode::Esc => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            },
            // Leaving the screen drops the scan, which stops it.
            Screen::Scanning(_)
            | Screen::Sorting(_)
            | Screen::Finding { .. }
            | Screen::Looking { .. } => match key.code {
                KeyCode::Esc => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            },
            Screen::Review(review) => match key.code {
                KeyCode::Char('q') => self.quit = true,
                KeyCode::Char('d') if review.tree.selected().files > 0 => {
                    self.change_screen(|screen| match screen {
                        Screen::Review(review) => Screen::Confirm(Confirm::new(review)),
                        other => other,
                    });
                }
                code => review.key(code),
            },
            Screen::Confirm(confirm) => match key.code {
                KeyCode::Esc => self.change_screen(|screen| match screen {
                    Screen::Confirm(confirm) => Screen::Review(confirm.review),
                    other => other,
                }),
                _ if !confirm.shown => {}
                KeyCode::Char('y') if !confirm.needs_word => self.clean(),
                KeyCode::Enter if confirm.needs_word && confirm.typed == CONFIRM_WORD => {
                    self.clean()
                }
                KeyCode::Backspace => {
                    confirm.typed.pop();
                }
                KeyCode::Char(char)
                    if confirm.needs_word && confirm.typed.len() < CONFIRM_WORD.len() =>
                {
                    confirm.typed.push(char);
                }
                _ => {}
            },
            // The run ends at the next file and still shows its result.
            Screen::Cleaning(cleaning) => {
                if ctrl_c || matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                    cleaning.stopping = true;
                    cleaning.progress.cancel.store(true, Relaxed);
                }
            }
            Screen::List(list) => match key.code {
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
                        Screen::List(list) => Screen::Question { list, shown: false },
                        other => other,
                    });
                }
                code => list.key(code),
            },
            Screen::Question { shown, .. } => match key.code {
                KeyCode::Esc => self.change_screen(|screen| match screen {
                    Screen::Question { list, .. } => Screen::List(list),
                    other => other,
                }),
                KeyCode::Char('y') if *shown => self.remove(),
                _ => {}
            },
            // This takes a moment only, and stopping halfway helps nobody.
            Screen::Removing { .. } => {}
            Screen::Removed { tool, .. } => match key.code {
                KeyCode::Enter => {
                    let tool = *tool;
                    self.list(tool);
                }
                KeyCode::Esc => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            },
            Screen::Files(page) => match (&page.ask, key.code) {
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
            Screen::Trashing { .. } => {}
            Screen::Trashed { subject, .. } => match key.code {
                KeyCode::Enter => match subject {
                    Subject::Apps(_) => self.list(Tool::Apps),
                    Subject::Leftovers => self.look(Subject::Leftovers, false),
                },
                KeyCode::Esc => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            },
            Screen::Docker(_) => self.docker_key(key.code, ctrl_c),
            Screen::Done(_) => match key.code {
                KeyCode::Enter => self.screen = Screen::Start(Start::default()),
                KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
                _ => {}
            },
        }
    }

    /// Starts removing the selection. Without a log nothing is removed.
    fn clean(&mut self) {
        let Screen::Confirm(confirm) = &mut self.screen else { return };
        let mode = self.mode;
        let log = match &self.log_folder {
            Ok(folder) => Log::create_in(folder, confirm.review.tree.root(), mode),
            Err(error) => Err(anyhow::anyhow!("{error:#}")),
        };
        let log = match log {
            Ok(log) => log,
            Err(error) => {
                confirm.error = Some(format!("{error:#}"));
                return;
            }
        };
        self.change_screen(|screen| match screen {
            Screen::Confirm(Confirm { review: Review { tree, .. }, .. }) => {
                let progress = Arc::new(clean::Progress::default());
                Screen::Cleaning(Cleaning {
                    total: tree.selected(),
                    progress: progress.clone(),
                    stopping: false,
                    worker: thread::spawn(move || clean::run(tree, mode, log, &progress)),
                })
            }
            other => other,
        });
    }

    fn remove(&mut self) {
        let (registry, mode) = (self.registry.clone(), self.mode);
        let folder = match &self.log_folder {
            Ok(folder) => Ok(folder.clone()),
            Err(error) => Err(anyhow::anyhow!("{error:#}")),
        };
        self.change_screen(|screen| match screen {
            Screen::Question { list, .. } => {
                let (tool, selected) = (list.tool, list.selected().cloned().collect());
                let worker =
                    thread::spawn(move || remove::run(&registry, tool, selected, mode, &folder?));
                Screen::Removing { tool, worker }
            }
            other => other,
        });
    }

    /// Moves the selected files to the Recycle Bin and removes the selected records.
    fn trash(&mut self) {
        let (registry, places) = (self.registry.clone(), self.places.clone());
        let (mode, recycle) = (self.mode, self.recycle);
        let folder = match &self.log_folder {
            Ok(folder) => Ok(folder.clone()),
            Err(error) => Err(anyhow::anyhow!("{error:#}")),
        };
        self.change_screen(|screen| match screen {
            Screen::Files(page) => {
                let (subject, selection) = (page.subject.clone(), page.selection());
                let worker = thread::spawn(move || {
                    trash::run(&registry, &places, &subject, selection, mode, &folder?, recycle)
                });
                Screen::Trashing { subject: page.subject, worker }
            }
            other => other,
        });
    }

    fn uninstall(&mut self) {
        let Screen::Files(page) = &mut self.screen else { return };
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
        match (self.start)(&program, &arguments) {
            Ok(()) => page.ask(Ask::Uninstalling { name }),
            Err(error) => page.error = Some(format!("cannot start the uninstaller: {error}")),
        }
    }

    fn restart_as_administrator(&mut self) {
        let (tool, error) = match &mut self.screen {
            Screen::List(List { tool: Tool::Registry, error, .. }) => ("registry", error),
            Screen::List(List { error, .. }) => ("apps", error),
            Screen::Files(Page { subject: Subject::Apps(_), error, .. }) => ("apps", error),
            Screen::Files(Page { error, .. }) => ("leftovers", error),
            _ => return,
        };
        let dry_run = if self.mode == Mode::DryRun { " --dry-run" } else { "" };
        match (self.restart)(&format!("{tool}{dry_run}")) {
            Ok(()) => self.quit = true,
            Err(why) => *error = Some(format!("cannot restart as administrator: {why}")),
        }
    }

    fn leave_start(&mut self) {
        let search = match self.choice {
            Choice::Files(search) => search,
            Choice::Records(tool) => return self.list(tool),
            Choice::Leftovers => return self.look(Subject::Leftovers, false),
            Choice::Docker => return self.find_in_docker(),
        };
        let Some(target) = self.target.clone() else {
            self.screen = Screen::Pick(Picker::new(search));
            return;
        };
        if let Err(error) = self.scan(search, target) {
            self.screen = Screen::Start(Start { error: Some(format!("{error:#}")) });
        }
    }

    fn scan_picked(&mut self) {
        let Screen::Pick(picker) = &self.screen else { return };
        let Some(drive) = picker.drives.get(picker.cursor) else { return };
        let search = picker.search;
        let started = scan::resolve(&drive.root).and_then(|root| self.scan(search, root));
        if let (Err(error), Screen::Pick(picker)) = (started, &mut self.screen) {
            picker.error = Some(format!("{error:#}"));
        }
    }
}

impl Picker {
    fn new(search: Search) -> Picker {
        let drives = win::drives();
        let system = std::env::var("SystemDrive").unwrap_or_default();
        let is_system = |drive: &Drive| Path::new(&drive.root).starts_with(format!("{system}\\"));
        let cursor = drives.iter().position(is_system).unwrap_or(0);
        Picker { search, cursor, drives, error: None }
    }
}

impl Confirm {
    fn new(review: Review) -> Confirm {
        let needs_word = review.tree.level_selected(RiskLevel::Review).files > 0;
        Confirm { review, needs_word, typed: String::new(), shown: false, error: None }
    }
}

enum Received {
    Waiting,
    UpToDate,
    Finished,
}

impl Scanning {
    fn receive(&mut self) -> Received {
        let start = Instant::now();
        let (sampled, files_then) = self.rate_sample;
        if sampled.elapsed() >= RATE_WINDOW {
            let files = self.scan.progress.files.load(Relaxed);
            self.files_per_second = (files - files_then) as f64 / sampled.elapsed().as_secs_f64();
            self.rate_sample = (start, files);
        }
        while start.elapsed() < TICK_BUDGET {
            match self.scan.batches.try_recv() {
                Ok(batch) => self.tree.add(batch),
                Err(TryRecvError::Empty) => return Received::UpToDate,
                Err(TryRecvError::Disconnected) => return Received::Finished,
            }
        }
        Received::Waiting
    }
}
