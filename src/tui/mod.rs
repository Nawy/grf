//! The interactive screens. `app` holds state and reacts to keys, `view` draws it.

mod app;
mod docker;
mod docker_view;
mod list;
mod list_view;
mod page;
mod page_view;
mod review;
mod view;

use std::{
    io::{stdin, stdout, IsTerminal},
    path::PathBuf,
    time::Duration,
};

use anyhow::{bail, Result};
use ratatui::{
    crossterm::event::{self, Event, KeyEventKind},
    DefaultTerminal,
};

pub use app::{App, Choice, Screen, Search};
pub use docker::DockerScreen;
pub use view::draw;

use crate::{delete::Mode, files::Subject, records::Tool, report};

const FRAME: Duration = Duration::from_millis(33);
const IDLE: Duration = Duration::from_secs(1);

/// Runs the interface until the user leaves. Without a target it asks for a drive.
pub fn run(target: Option<PathBuf>, mode: Mode) -> Result<()> {
    let mut app = App::new(mode, Search::rules);
    app.target = target;
    run_app(app)
}

/// Starts with the list of apps or registry entries.
pub fn run_list(tool: Tool, mode: Mode) -> Result<()> {
    let mut app = App::new(mode, Search::rules);
    app.list(tool);
    run_app(app)
}

/// Starts with the files of apps that are gone.
pub fn run_leftovers(mode: Mode) -> Result<()> {
    let mut app = App::new(mode, Search::rules);
    app.look(Subject::Leftovers, false);
    run_app(app)
}

/// Starts with what Docker keeps without need.
pub fn run_docker(mode: Mode) -> Result<()> {
    let mut app = App::new(mode, Search::rules);
    app.find_in_docker();
    run_app(app)
}

fn run_app(mut app: App) -> Result<()> {
    if !stdin().is_terminal() || !stdout().is_terminal() {
        bail!("the interactive screen needs a terminal; try `grf scan`, `grf clean`, `grf apps --list`, `grf leftovers --list`, `grf registry --list` or `grf docker --list`");
    }
    // Also restores the terminal if anything panics.
    let mut terminal = ratatui::try_init()?;
    let result = run_loop(&mut terminal, &mut app);
    ratatui::restore();
    // The result screen is gone now, so leave its content in the terminal.
    if let Screen::Done(summary) = &app.screen {
        report::summary(summary, app.elevated, &mut stdout())?;
    }
    if let Screen::Removed { outcome: Ok(outcome), .. } = &app.screen {
        report::outcome_lines(outcome, app.elevated).iter().for_each(|line| println!("{line}"));
    }
    if let Screen::Trashed { outcome: Ok(outcome), .. } = &app.screen {
        report::trash_lines(outcome, app.elevated).iter().for_each(|line| println!("{line}"));
    }
    if let Screen::Docker(DockerScreen::Removed(Ok(outcome))) = &app.screen {
        report::docker_lines(outcome).iter().for_each(|line| println!("{line}"));
    }
    result
}

fn run_loop(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    while !app.quit {
        let more_waiting = app.tick();
        terminal.draw(|frame| draw(frame, app))?;
        let mut patience = match (more_waiting, app.is_animated()) {
            (true, _) => Duration::ZERO,
            (false, true) => FRAME,
            (false, false) => IDLE,
        };
        // Handle everything that piled up before drawing again.
        while !app.quit && event::poll(patience)? {
            if let Event::Key(key) = event::read()? {
                // Windows also reports key releases.
                if key.kind != KeyEventKind::Release {
                    app.key(key);
                }
            }
            patience = Duration::ZERO;
        }
    }
    Ok(())
}
