//! Text output for registry entries and files of apps.

use std::io::Write;

use anyhow::Result;

use super::{
    files::Group,
    records::Record,
    remove::{self, Outcome},
    trash,
};
use crate::{delete::Mode, format};

/// Records by section, each with the reason why it is there.
pub fn records(records: &[Record], out: &mut impl Write) -> Result<()> {
    if records.is_empty() {
        return Ok(writeln!(out, "Nothing found")?);
    }
    for (index, group) in records.chunk_by(|a, b| a.section == b.section).enumerate() {
        let info = group[0].section.info();
        let gap = if index > 0 { "\n" } else { "" };
        writeln!(out, "{gap}{} ({}): {}", info.title, group.len(), info.hint)?;
        for record in group {
            writeln!(out, "  {:<44}  {}", record.name, record.reason)?;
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
            writeln!(out, "  {}  ({})", group.name, group.reason)?;
            for item in &group.items {
                writeln!(
                    out,
                    "    {:>10}  {:<10}  {}  {}",
                    format::bytes(item.size.bytes),
                    item.size.date(),
                    format::path(&item.path),
                    item.content(),
                )?;
            }
        }
    }
    Ok(())
}

/// What became of the selected registry entries.
pub fn outcome_lines(outcome: &Outcome, elevated: bool) -> Vec<String> {
    let entries = |count: usize| match count {
        1 => "1 entry".to_owned(),
        count => format!("{} entries", format::count(count as u64)),
    };
    let verb = match outcome.mode {
        Mode::Delete => "Removed",
        Mode::DryRun => "Dry run: would remove",
    };
    let mut lines = vec![format!("{verb} {}", entries(outcome.removed))];
    if let Some(why) = &outcome.stopped {
        lines.push(format!("Ended early: {why}"));
    }
    for (reason, count) in &outcome.kept {
        lines.push(format!("Kept {}: {reason}", entries(*count)));
    }
    if !elevated && outcome.kept.contains_key(remove::NO_PERMISSION) {
        lines.push("Run grf as administrator to remove those".to_owned());
    }
    if let Some(backup) = &outcome.backup {
        lines.push(format!("To bring them back, open {}", format::path(backup)));
    }
    lines.push(format!("Log: {}", format::path(&outcome.log)));
    lines
}

/// What became of the selected files of apps and their records.
pub fn trash_lines(outcome: &trash::Outcome, elevated: bool) -> Vec<String> {
    let items = |count: usize| match count {
        1 => "1 file or folder".to_owned(),
        count => format!("{} files and folders", format::count(count as u64)),
    };
    let verb = match outcome.mode {
        Mode::Delete => "Moved",
        Mode::DryRun => "Dry run: would move",
    };
    let mut lines = Vec::new();
    if outcome.moved > 0 || !outcome.kept.is_empty() || outcome.records.is_none() {
        let size = format::bytes(outcome.bytes);
        lines.push(format!("{verb} {} to the Recycle Bin ({size})", items(outcome.moved)));
    }
    if let Some(why) = &outcome.stopped {
        lines.push(format!("Ended early: {why}"));
    }
    for (reason, count) in &outcome.kept {
        lines.push(format!("Kept {}: {reason}", items(*count)));
    }
    match outcome.records_kept {
        0 => {}
        1 => lines.push("Kept 1 entry, because its app folder stays".to_owned()),
        count => lines.push(format!("Kept {count} entries, because their app folders stay")),
    }
    if outcome.without_record > 0 {
        lines.push(
            "An app folder could not be moved after its entry was removed. The backup below \
             brings the entry back"
                .to_owned(),
        );
    }
    if !elevated && outcome.kept.contains_key(trash::NO_PERMISSION) {
        lines.push("Run grf as administrator to remove those".to_owned());
    }
    lines.push(format!("Log: {}", format::path(&outcome.log)));
    if let Some(records) = &outcome.records {
        lines.push(String::new());
        lines.extend(outcome_lines(records, elevated));
    }
    lines
}
