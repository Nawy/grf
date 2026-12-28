//! Commands that only macOS has, or has its own way of doing.

use std::io::Write;

use anyhow::Result;
use clap::Subcommand;

use super::{
    apps::{self, Places},
    files::{self, Subject},
    in_use::InUse,
    report,
    tui::AppTool,
};
use crate::{
    cli::{mode, ListArgs},
    tui,
};

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Show installed apps, find broken and unused ones and remove them with their files
    Apps(ListArgs),
    /// Find files that removed apps left behind, grouped by app
    Leftovers(ListArgs),
}

impl Command {
    pub fn run(self, out: &mut impl Write) -> Result<()> {
        let (tool, args) = match self {
            Command::Apps(args) => (AppTool::Apps, args),
            Command::Leftovers(args) => (AppTool::Leftovers, args),
        };
        if !args.list {
            return tui::run_apps(tool, mode(args.dry_run));
        }
        let places = Places::of_this_mac();
        match tool {
            AppTool::Apps => report::apps(&apps::find(&places), out),
            AppTool::Leftovers => {
                let groups = files::find(&places, &Subject::Leftovers, &InUse::now());
                report::groups(&groups, out)
            }
        }
    }
}
