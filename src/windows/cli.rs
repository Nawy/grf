//! Commands that only Windows has, or has its own way of doing.

use std::io::Write;

use anyhow::Result;
use clap::Subcommand;

use super::{
    files::{self, Places, Subject},
    records::{Registry, Tool},
    report,
    tui::AppTool,
};
use crate::{
    cli::{mode, ListArgs},
    tui,
};

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Show installed apps, find broken ones and take them off the list of Windows
    Apps(ListArgs),
    /// Find registry entries of programs that no longer exist
    Registry(ListArgs),
    /// Find files that apps left behind, grouped by app
    Leftovers(ListArgs),
}

impl Command {
    pub fn run(self, out: &mut impl Write) -> Result<()> {
        let (tool, args) = match self {
            Command::Apps(args) => (AppTool::Records(Tool::Apps), args),
            Command::Registry(args) => (AppTool::Records(Tool::Registry), args),
            Command::Leftovers(args) => (AppTool::Leftovers, args),
        };
        if !args.list {
            return tui::run_apps(tool, mode(args.dry_run));
        }
        let registry = Registry::of_this_pc();
        match tool {
            AppTool::Records(tool) => report::records(&tool.find(&registry)?, out),
            AppTool::Leftovers => {
                let groups = files::find(&registry, &Places::of_this_pc(), &Subject::Leftovers)?;
                report::groups(&groups, out)
            }
        }
    }
}
