//! The screens for Docker: state and reaction to keys and time.

use std::{
    sync::{atomic::Ordering::Relaxed, Arc},
    thread::{self, JoinHandle},
};

use anyhow::{anyhow, Result};
use ratatui::crossterm::event::KeyCode;

use super::{
    app::{App, Choice, Screen, Start, CONFIRM_WORD},
    list::{Entry, List},
};
use crate::{
    clean::Progress,
    docker::{self, Docker, Item, Kind, Outcome},
    rules::RiskLevel,
};

impl Entry for Item {
    type Section = Kind;
    type Tool = Docker;

    fn section(&self) -> Kind {
        self.kind
    }

    fn is_removable(&self) -> bool {
        true
    }

    fn starts_selected(&self) -> bool {
        docker::info(self.kind).level == RiskLevel::Safe
    }
}

pub enum DockerScreen {
    /// Takes a while if Docker has to measure big volumes.
    Finding(JoinHandle<Result<List<Item>>>),
    List(List<Item>),
    /// Asks before anything is removed.
    Question(Question),
    Removing(Removing),
    Removed(Result<Outcome>),
}

pub struct Question {
    pub list: List<Item>,
    pub needs_word: bool,
    pub typed: String,
    /// Whether all of the question was on screen. It takes no answer before that.
    pub shown: bool,
}

pub struct Removing {
    pub progress: Arc<Progress>,
    pub total: usize,
    pub stopping: bool,
    worker: JoinHandle<Result<Outcome>>,
}

impl DockerScreen {
    pub fn is_animated(&self) -> bool {
        matches!(self, DockerScreen::Finding(_) | DockerScreen::Removing(_))
    }

    /// Takes in what is finished.
    pub(super) fn tick(self) -> Screen {
        Screen::Docker(match self {
            DockerScreen::Finding(worker) if worker.is_finished() => {
                match worker.join().expect("asking Docker does not panic") {
                    Ok(list) => DockerScreen::List(list),
                    Err(error) => {
                        return Screen::Start(Start { error: Some(format!("{error:#}")) })
                    }
                }
            }
            DockerScreen::Removing(removing) if removing.worker.is_finished() => {
                DockerScreen::Removed(
                    removing.worker.join().expect("removing from Docker does not panic"),
                )
            }
            other => other,
        })
    }
}

impl App {
    /// Looks for what Docker keeps without need.
    pub fn find_in_docker(&mut self) {
        self.choice = Choice::Docker;
        let connect = self.docker.clone();
        self.screen = Screen::Docker(DockerScreen::Finding(thread::spawn(move || {
            let docker = connect()?;
            let items = docker::find(&docker)?;
            Ok(List::new(docker, items))
        })));
    }

    pub(super) fn docker_key(&mut self, code: KeyCode, is_ctrl_c: bool) {
        let Screen::Docker(screen) = &mut self.screen else { return };
        // The run ends after the current item and still shows its result.
        if let DockerScreen::Removing(removing) = screen {
            // Docker may hang, and what it is doing goes on without us.
            if is_ctrl_c && removing.stopping {
                self.quit = true;
            } else if is_ctrl_c || matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
                removing.stopping = true;
                removing.progress.cancel.store(true, Relaxed);
            }
            return;
        }
        match (screen, code) {
            (DockerScreen::Question(_), KeyCode::Esc) => {
                self.change_screen(|screen| match screen {
                    Screen::Docker(DockerScreen::Question(question)) => {
                        Screen::Docker(DockerScreen::List(question.list))
                    }
                    other => other,
                })
            }
            (DockerScreen::Question(question), code) => {
                let is_confirmed = question.is_confirmed_by(code);
                if is_confirmed {
                    self.remove_from_docker();
                }
            }
            (_, KeyCode::Char('q')) => self.quit = true,
            (_, KeyCode::Esc) => self.screen = Screen::Start(Start::default()),
            (DockerScreen::List(list), KeyCode::Char('d')) if list.selected().next().is_some() => {
                self.change_screen(|screen| match screen {
                    Screen::Docker(DockerScreen::List(list)) => {
                        Screen::Docker(DockerScreen::Question(Question::new(list)))
                    }
                    other => other,
                });
            }
            (DockerScreen::List(list), code) => list.key(code),
            (DockerScreen::Removed(_), KeyCode::Enter) => self.find_in_docker(),
            _ => {}
        }
    }

    fn remove_from_docker(&mut self) {
        let mode = self.mode;
        let folder = match &self.log_folder {
            Ok(folder) => Ok(folder.clone()),
            Err(error) => Err(anyhow!("{error:#}")),
        };
        self.change_screen(|screen| match screen {
            Screen::Docker(DockerScreen::Question(Question { list, .. })) => {
                let selected: Vec<Item> = list.selected().cloned().collect();
                let progress = Arc::new(Progress::default());
                Screen::Docker(DockerScreen::Removing(Removing {
                    progress: progress.clone(),
                    total: selected.len(),
                    stopping: false,
                    worker: thread::spawn(move || {
                        docker::run(&list.tool, &selected, mode, &folder?, &progress)
                    }),
                }))
            }
            other => other,
        });
    }
}

impl Question {
    fn new(list: List<Item>) -> Question {
        let needs_word =
            list.selected().any(|item| docker::info(item.kind).level == RiskLevel::Review);
        Question { list, needs_word, typed: String::new(), shown: false }
    }

    /// Takes a key and returns whether the answer is yes.
    fn is_confirmed_by(&mut self, code: KeyCode) -> bool {
        match code {
            _ if !self.shown => {}
            KeyCode::Char('y') if !self.needs_word => return true,
            KeyCode::Enter => return self.needs_word && self.typed == CONFIRM_WORD,
            KeyCode::Backspace => {
                self.typed.pop();
            }
            KeyCode::Char(char) if self.needs_word && self.typed.len() < CONFIRM_WORD.len() => {
                self.typed.push(char);
            }
            _ => {}
        }
        false
    }
}
