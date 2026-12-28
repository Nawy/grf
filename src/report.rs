//! Plain-text output for the non-interactive commands.

use std::io::Write;

use anyhow::Result;
use ratatui::crossterm::style::{Color, Stylize};
use serde_json::json;

use crate::{
    clean::Summary,
    delete::{Mode, Refusal},
    docker::{self, Item, Kind},
    files::Group,
    format,
    headless::ScanResult,
    records::Record,
    remove::{self, Outcome},
    rules::{Category, RiskLevel, CATEGORIES},
    trash,
    tree::{Tally, Tree},
    win::Drive,
};

/// Files listed for each category that needs a review.
const LARGEST_SHOWN: usize = 5;

pub fn scan(result: &ScanResult, color: bool, out: &mut impl Write) -> Result<()> {
    let tree = &result.tree;
    let root = format::path(tree.root());
    writeln!(
        out,
        "{root}  {} files scanned in {:.1} s",
        format::count(result.files),
        result.elapsed.as_secs_f64(),
    )?;
    for level in RiskLevel::ALL {
        let heading = format!("{:<34}{}", level.name(), tally(tree.level_total(level)));
        let heading =
            if color { heading.with(level_color(level)).bold().to_string() } else { heading };
        writeln!(out, "\n{heading}")?;
        for info in CATEGORIES.iter().filter(|info| info.level == level) {
            let total = tree.category_total(info.category);
            if total.files > 0 {
                writeln!(out, "  {:<32}{}   {}", info.title, tally(total), info.hint)?;
            }
            if level == RiskLevel::Review {
                for (path, size) in tree.largest_files(info.category, LARGEST_SHOWN) {
                    writeln!(out, "      {:>10}  {}", format::bytes(size), format::path(&path))?;
                }
            }
        }
    }
    writeln!(
        out,
        "\nSkipped: {} folders without access, {} protected items",
        format::count(result.denied),
        format::count(result.gated),
    )?;
    Ok(())
}

pub fn scan_json(result: &ScanResult, out: &mut impl Write) -> Result<()> {
    let tree = &result.tree;
    let level = |level| tree.level_total(level);
    let categories: Vec<_> = CATEGORIES
        .iter()
        .filter(|info| info.category != Category::OldFiles)
        .map(|info| {
            let total = tree.category_total(info.category);
            json!({
                "title": info.title,
                "level": info.level.number(),
                "files": total.files,
                "bytes": total.bytes,
            })
        })
        .collect();
    let document = json!({
        "root": format::path(tree.root()),
        "files_scanned": result.files,
        "seconds": result.elapsed.as_secs_f64(),
        "safe": level(RiskLevel::Safe),
        "caution": level(RiskLevel::Caution),
        "review": level(RiskLevel::Review),
        "categories": categories,
        "skipped": { "access_denied": result.denied, "protected": result.gated },
    });
    serde_json::to_writer_pretty(&mut *out, &document).map_err(std::io::Error::from)?;
    Ok(writeln!(out)?)
}

/// What a cleanup is about to remove.
pub fn selection(tree: &Tree, out: &mut impl Write) -> Result<()> {
    let total = tree.selected();
    if total.files == 0 {
        return Ok(writeln!(out, "Nothing to clean in {}", format::path(tree.root()))?);
    }
    writeln!(out, "{:<34}{}", format::path(tree.root()), tally(total))?;
    for info in CATEGORIES {
        let selected = tree.category_selected(info.category);
        if selected.files > 0 {
            writeln!(out, "  {:<32}{}   {}", info.title, tally(selected), info.hint)?;
        }
    }
    Ok(())
}

pub fn summary(summary: &Summary, elevated: bool, out: &mut impl Write) -> Result<()> {
    for line in summary_lines(summary, elevated) {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// The outcome of a cleanup in words, shared by the command line and the TUI.
pub fn summary_lines(summary: &Summary, elevated: bool) -> Vec<String> {
    let verb = match summary.mode {
        Mode::Delete => "Freed",
        Mode::DryRun => "Dry run: would free",
    };
    let mut lines = vec![format!(
        "{verb} {} by removing {}",
        format::bytes(summary.removed.bytes),
        format::files(summary.removed.files),
    )];
    if let Some(why) = &summary.stopped {
        lines.push(format!("Ended early: {why}"));
    }
    for (reason, count) in &summary.kept {
        lines.push(format!("Kept {}: {reason}", format::files(*count)));
    }
    if !elevated && summary.kept.contains_key(Refusal::AccessDenied.reason()) {
        lines.push("Run grf as administrator to remove files that denied access".to_owned());
    }
    lines.push(format!("Log: {}", format::path(&summary.log)));
    lines
}

fn tally(tally: Tally) -> String {
    format!("{:>10}  {:>10} files", format::bytes(tally.bytes), format::count(tally.files))
}

fn level_color(level: RiskLevel) -> Color {
    match level {
        RiskLevel::Safe => Color::Green,
        RiskLevel::Caution => Color::Yellow,
        RiskLevel::Review => Color::Red,
    }
}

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

/// What Docker keeps without need, by kind.
pub fn docker(version: &str, items: &[Item], out: &mut impl Write) -> Result<()> {
    writeln!(out, "Docker {version}")?;
    if items.is_empty() {
        return Ok(writeln!(out, "\nNothing unused found")?);
    }
    for kind in Kind::ALL {
        let of_kind = || items.iter().filter(|item| item.kind == kind);
        if of_kind().next().is_none() {
            continue;
        }
        let info = docker::info(kind);
        let bytes = format::bytes(of_kind().filter_map(|item| item.size).sum());
        writeln!(
            out,
            "\n{} ({}), {}, {bytes}: {}",
            info.title,
            of_kind().count(),
            info.level.name(),
            info.hint
        )?;
        for item in of_kind() {
            let line = format!("  {:>10}  {:<44}  {}", docker_size(item), item.name, item.detail);
            writeln!(out, "{}", line.trim_end())?;
        }
    }
    Ok(())
}

pub fn items(count: usize) -> String {
    match count {
        1 => "1 item".to_owned(),
        count => format!("{} items", format::count(count as u64)),
    }
}

pub fn docker_size(item: &Item) -> String {
    item.size.map_or_else(|| "unknown".to_owned(), format::bytes)
}

/// What became of the selected items of Docker.
pub fn docker_lines(outcome: &docker::Outcome) -> Vec<String> {
    let (verb, about) = match outcome.mode {
        Mode::Delete => ("Removed", "about"),
        Mode::DryRun => ("Dry run: would remove", "freeing about"),
    };
    let mut lines = vec![format!(
        "{verb} {}, {about} {}",
        items(outcome.removed),
        format::bytes(outcome.bytes)
    )];
    if let Some(why) = &outcome.stopped {
        lines.push(format!("Ended early: {why}"));
    }
    for (reason, count) in &outcome.kept {
        lines.push(format!("Kept {}: {reason}", items(*count)));
    }
    if outcome.mode == Mode::Delete && outcome.bytes > 0 {
        lines.push(
            "Docker can use the space again. Docker Desktop may not give it back to the drive \
             by itself; the README tells how"
                .to_owned(),
        );
    }
    lines.push(format!("Log: {}", format::path(&outcome.log)));
    lines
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

pub fn drives(drives: &[Drive], out: &mut impl Write) -> Result<()> {
    for drive in drives {
        writeln!(
            out,
            "{}  {:<20} {:<6} [{}] {:>3.0}%  {:>10} free of {}",
            drive.root,
            drive.label,
            drive.filesystem,
            format::bar(drive.used_ratio(), 20),
            drive.used_ratio() * 100.0,
            format::bytes(drive.free),
            format::bytes(drive.total),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_mentions_an_early_end_and_missing_rights() {
        let summary = Summary {
            mode: Mode::Delete,
            removed: Tally { files: 1, bytes: 1024 },
            kept: [(Refusal::AccessDenied.reason(), 2)].into(),
            log: "log".into(),
            stopped: Some("stopped by you".into()),
        };
        let text = summary_lines(&summary, false).join("\n");
        for part in [
            "Freed 1.00 KB by removing 1 file",
            "Ended early: stopped by you",
            "Kept 2 files",
            "administrator",
        ] {
            assert!(text.contains(part), "{part} missing in {text}");
        }
        assert!(!summary_lines(&summary, true).join("\n").contains("administrator"));
    }

    #[test]
    fn drives_shows_every_column() {
        let drive = Drive {
            root: r"C:\".into(),
            label: "System".into(),
            filesystem: "NTFS".into(),
            total: 100 << 30,
            free: 25 << 30,
        };
        let mut out = Vec::new();
        drives(&[drive], &mut out).unwrap();
        let line = String::from_utf8(out).unwrap();
        for part in [r"C:\", "System", "NTFS", "75%", "25.00 GB free of 100.00 GB"] {
            assert!(line.contains(part), "{part} missing in {line}");
        }
    }
}
