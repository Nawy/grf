//! Command line definition and dispatch.

use std::io::{stdin, stdout, IsTerminal, Write};

use anyhow::{bail, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::{
    clean::Log,
    delete::Mode,
    docker::{self, Docker},
    files::{self, Places, Subject},
    headless,
    records::{Registry, Tool},
    report,
    rules::{RiskLevel, RuleSet},
    scan, tui, win,
};

/// Get rid of it: a fast, safety-first disk cleaner for Windows.
#[derive(Debug, Parser)]
#[command(version, max_term_width = 90, args_conflicts_with_subcommands = true)]
#[command(
    after_help = "Run grf without arguments to look for garbage, old files, broken apps, files of removed apps, dead registry entries or what Docker does not use, and clean up."
)]
pub struct Cli {
    /// Drive or folder to search, such as C: or D:\Projects
    target: Option<String>,
    /// Go through all steps, but keep every file
    #[arg(short = 'n', long)]
    dry_run: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Report what could be removed, without changing anything
    Scan {
        /// Drive or folder, such as C: or D:\Projects
        #[arg(default_value = "C:")]
        target: String,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Remove files without the interactive screen
    Clean(CleanArgs),
    /// Show installed apps, find broken ones and take them off the list of Windows
    Apps(ListArgs),
    /// Find registry entries of programs that no longer exist
    Registry(ListArgs),
    /// Find files that apps left behind, grouped by app
    Leftovers(ListArgs),
    /// Find images, build cache and more that Docker keeps without need
    Docker(ListArgs),
    /// List local drives and their free space
    Drives,
}

#[derive(Debug, Args)]
struct ListArgs {
    /// Print the list instead of opening the interactive screen
    #[arg(long, conflicts_with = "dry_run")]
    list: bool,
    /// Go through all steps, but keep every entry
    #[arg(short = 'n', long)]
    dry_run: bool,
}

#[derive(Debug, Args)]
struct CleanArgs {
    /// Drive or folder, such as C: or D:\Projects
    #[arg(default_value = "C:")]
    target: String,
    /// Highest risk level to remove; files that need a review are never included
    #[arg(long, value_enum, default_value_t = Level::Safe)]
    level: Level,
    /// Show and log what would be removed, but keep it
    #[arg(short = 'n', long)]
    dry_run: bool,
    /// Do not ask before removing
    #[arg(short, long)]
    yes: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Level {
    /// Caches and temporary files that nobody will miss
    Safe,
    /// Also things that must be downloaded or built again
    Caution,
}

impl Cli {
    pub fn run(self) -> Result<()> {
        let Some(command) = self.command else {
            let target = self.target.as_deref().map(scan::resolve).transpose()?;
            return tui::run(target, mode(self.dry_run));
        };
        let mut out = stdout().lock();
        match command {
            Command::Scan { target, json } => {
                let result = headless::scan(scan::resolve(&target)?, RuleSet::for_this_pc())?;
                if json {
                    report::scan_json(&result, &mut out)?;
                } else {
                    report::scan(&result, out.is_terminal(), &mut out)?;
                }
            }
            Command::Clean(args) => clean(args, &mut out)?,
            Command::Apps(args) => list(Tool::Apps, args, &mut out)?,
            Command::Registry(args) => list(Tool::Registry, args, &mut out)?,
            Command::Leftovers(args) => {
                if !args.list {
                    return tui::run_leftovers(mode(args.dry_run));
                }
                let registry = Registry::of_this_pc();
                let groups = files::find(&registry, &Places::of_this_pc(), &Subject::Leftovers)?;
                report::groups(&groups, &mut out)?;
            }
            Command::Docker(args) => {
                if !args.list {
                    return tui::run_docker(mode(args.dry_run));
                }
                let docker = Docker::local()?;
                report::docker(docker.version(), &docker::find(&docker)?, &mut out)?;
            }
            Command::Drives => report::drives(&win::drives(), &mut out)?,
        }
        Ok(out.flush()?)
    }
}

fn list(tool: Tool, args: ListArgs, out: &mut impl Write) -> Result<()> {
    if args.list {
        return report::records(&tool.find(&Registry::of_this_pc())?, out);
    }
    tui::run_list(tool, mode(args.dry_run))
}

fn clean(args: CleanArgs, out: &mut (impl Write + IsTerminal)) -> Result<()> {
    let ask = !args.yes && !args.dry_run;
    if ask && !stdin().is_terminal() {
        bail!(
            "cannot ask for confirmation here; add --yes to remove files or --dry-run to preview"
        );
    }
    let highest = match args.level {
        Level::Safe => RiskLevel::Safe,
        Level::Caution => RiskLevel::Caution,
    };
    let mode = mode(args.dry_run);

    let mut tree = headless::scan(scan::resolve(&args.target)?, RuleSet::for_this_pc())?.tree;
    tree.select_categories(|category| category.level() <= highest);
    report::selection(&tree, out)?;
    if tree.selected().files == 0 {
        return Ok(());
    }
    if ask && !confirmed(out)? {
        writeln!(out, "Nothing was removed.")?;
        return Ok(());
    }

    let log = Log::create_in(&Log::default_folder()?, tree.root(), mode)?;
    let summary = headless::clean(tree, mode, log);
    report::summary(&summary, win::is_elevated(), out)?;
    if summary.stopped.is_some() {
        bail!("not everything was cleaned");
    }
    Ok(())
}

fn mode(dry_run: bool) -> Mode {
    if dry_run {
        Mode::DryRun
    } else {
        Mode::Delete
    }
}

fn confirmed(out: &mut impl Write) -> Result<bool> {
    writeln!(out, "\nFor a list of every file, answer no and add --dry-run.")?;
    write!(out, "Remove these files permanently? [y/N] ")?;
    out.flush()?;
    let mut answer = String::new();
    stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}
