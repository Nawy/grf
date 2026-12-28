//! Text output for apps and their files.

use std::io::Write;

use anyhow::Result;

use super::{
    apps::App,
    files::{Group, Item},
    trash::{Outcome, NO_PERMISSION},
};
use crate::{delete::Mode, format};

/// Apps by state, each with the reason why it is there.
pub fn apps(apps: &[App], out: &mut impl Write) -> Result<()> {
    if apps.is_empty() {
        return Ok(writeln!(out, "Nothing found")?);
    }
    for (index, group) in apps.chunk_by(|a, b| a.state == b.state).enumerate() {
        let state = group[0].state;
        let gap = if index > 0 { "\n" } else { "" };
        writeln!(out, "{gap}{} ({}): {}", state.title(), group.len(), state.hint())?;
        for app in group {
            let line = format!(
                "  {:>10}  {:<40}  {}",
                format::bytes(app.size.bytes),
                app.name,
                app.reason
            );
            writeln!(out, "{}", line.trim_end())?;
        }
    }
    Ok(())
}

/// Files of apps, grouped by app.
pub fn groups(groups: &[Group], out: &mut impl Write) -> Result<()> {
    if groups.is_empty() {
        return Ok(writeln!(out, "Nothing found")?);
    }
    for (index, part) in groups.chunk_by(|a, b| a.state == b.state).enumerate() {
        let gap = if index > 0 { "\n" } else { "" };
        let state = part[0].state;
        writeln!(out, "{gap}{} ({}): {}", state.title(), part.len(), state.hint())?;
        for group in part {
            writeln!(out, "  {}", group.name)?;
            for item in &group.items {
                writeln!(
                    out,
                    "    {:>10}  {:<10}  {:<14}  {}{}",
                    format::bytes(item.size.bytes),
                    item.size.date(),
                    item.what.title(),
                    format::path(&item.path),
                    stays(item),
                )?;
            }
        }
    }
    Ok(())
}

fn stays(item: &Item) -> String {
    item.keep.as_ref().map(|why| format!("  (stays: {why})")).unwrap_or_default()
}

/// What became of the selected files of apps.
pub fn trash_lines(outcome: &Outcome) -> Vec<String> {
    let items = |count: usize| match count {
        1 => "1 file or folder".to_owned(),
        count => format!("{} files and folders", format::count(count as u64)),
    };
    let verb = match outcome.mode {
        Mode::Delete => "Moved",
        Mode::DryRun => "Dry run: would move",
    };
    let size = format::bytes(outcome.bytes);
    let mut lines = vec![format!("{verb} {} to the Trash ({size})", items(outcome.moved))];
    if let Some(why) = &outcome.stopped {
        lines.push(format!("Ended early: {why}"));
    }
    for (reason, count) in &outcome.kept {
        lines.push(format!("Kept {}: {reason}", items(*count)));
    }
    if outcome.kept.contains_key(NO_PERMISSION) {
        lines.push(
            "Move those to the Trash in the Finder, which can ask for your password".to_owned(),
        );
    }
    if outcome.mode == Mode::Delete && outcome.moved > 0 {
        lines.push("The space is free once you empty the Trash".to_owned());
    }
    lines.push(format!("Log: {}", format::path(&outcome.log)));
    lines
}
