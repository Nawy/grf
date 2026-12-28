//! State of the interface and its reaction to keys and time.

use std::{
    path::PathBuf,
    sync::{atomic::Ordering::Relaxed, mpsc::TryRecvError, Arc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{docker::DockerScreen, review::Review};
use crate::{
    clean::{self, Log, Summary},
    delete::Mode,
    docker::{self, Docker},
    drive::Drive,
    platform::{
        api,
        tui::{AppScreen, AppTool, System, MENU},
    },
    rules::{OldFiles, RiskLevel, RuleSet},
    scan::{self, Scan},
    tree::{Tally, Tree},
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
    /// What the tools for apps work with.
    pub system: System,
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
    Apps(AppTool),
    Docker,
}

/// A tool of the system on the start screen.
pub struct MenuItem {
    pub tool: AppTool,
    pub title: &'static str,
    pub text: &'static str,
    pub notes: [&'static str; 2],
}

impl Choice {
    /// In the order of the start screen.
    pub(super) fn all() -> Vec<Choice> {
        let files = [Search::Garbage, Search::OldFiles].map(Choice::Files);
        let apps = MENU.iter().map(|item| Choice::Apps(item.tool));
        files.into_iter().chain(apps).chain([Choice::Docker]).collect()
    }

    fn step(self, by: isize) -> Choice {
        let all = Choice::all();
        let position = all.iter().position(|choice| *choice == self).unwrap_or(0);
        all[position.saturating_add_signed(by).min(all.len() - 1)]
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
    Apps(AppScreen),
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
            elevated: api::is_elevated(),
            quit: false,
            log_folder: Log::default_folder(),
            choice: Choice::Files(Search::Garbage),
            system: System::default(),
            docker: Arc::new(Docker::local),
            year: api::current_year(),
            target: None,
            rules,
        }
    }

    /// Starts scanning `root`, a real path from [`scan::resolve`].
    fn scan(&mut self, search: Search, root: PathBuf) -> Result<()> {
        self.scan_with(root, (self.rules)(search, self.year))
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
        if let Screen::Apps(screen) = &self.screen {
            return screen.is_animated();
        }
        matches!(self.screen, Screen::Scanning(_) | Screen::Sorting(_) | Screen::Cleaning(_))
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
            Screen::Apps(screen) if screen.is_animated() => {
                self.change_screen(|screen| match screen {
                    Screen::Apps(screen) => screen.tick(),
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
    pub(crate) fn change_screen(&mut self, change: impl FnOnce(Screen) -> Screen) {
        let placeholder = Screen::Start(Start::default());
        self.screen = change(std::mem::replace(&mut self.screen, placeholder));
    }

    pub fn key(&mut self, key: KeyEvent) {
        let ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        let is_changing_something = match &self.screen {
            Screen::Cleaning(_) | Screen::Docker(DockerScreen::Removing(_)) => true,
            Screen::Apps(screen) => screen.is_changing_something(),
            _ => false,
        };
        if ctrl_c && !is_changing_something {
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
                    self.year = (self.year + 1).min(api::current_year());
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
            Screen::Scanning(_) | Screen::Sorting(_) => match key.code {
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
            Screen::Apps(_) => self.apps_key(key.code),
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

    fn leave_start(&mut self) {
        let search = match self.choice {
            Choice::Files(search) => search,
            Choice::Apps(tool) => return self.open(tool),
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
        let drives = api::drives();
        let cursor = drives.iter().position(api::is_system_drive).unwrap_or(0);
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
