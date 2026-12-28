//! The non-interactive commands: progress goes to stderr, results to the caller.

use std::{
    io::{stderr, IsTerminal, Write},
    path::PathBuf,
    sync::{atomic::Ordering::Relaxed, mpsc::RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;

use crate::{
    clean::{self, Log, Summary},
    delete::Mode,
    format,
    rules::RuleSet,
    scan::Scan,
    tree::Tree,
};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub struct ScanResult {
    pub tree: Tree,
    pub files: u64,
    pub denied: u64,
    pub gated: u64,
    pub elapsed: Duration,
}

pub fn scan(root: PathBuf, rules: RuleSet) -> Result<ScanResult> {
    let start = Instant::now();
    let mut tree = Tree::new(root.clone());
    let scan = Scan::start(root, rules)?;
    let mut status = StatusLine::new();
    loop {
        match scan.batches.recv_timeout(PROGRESS_INTERVAL) {
            Ok(batch) => tree.add(batch),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        status.update(|| {
            let files = scan.progress.files.load(Relaxed);
            format!("Scanning... {} files", format::count(files))
        });
    }
    tree.finish();
    Ok(ScanResult {
        tree,
        files: scan.progress.files.load(Relaxed),
        denied: scan.progress.denied.load(Relaxed),
        gated: scan.progress.gated.load(Relaxed),
        elapsed: start.elapsed(),
    })
}

pub fn clean(tree: Tree, mode: Mode, log: Log) -> Summary {
    let total = tree.selected();
    let progress = clean::Progress::default();
    let mut status = StatusLine::new();
    thread::scope(|scope| {
        let worker = scope.spawn(|| clean::run(tree, mode, log, &progress));
        while !worker.is_finished() {
            status.update(|| {
                let files = progress.files.load(Relaxed);
                format!(
                    "Removing... {} of {} files",
                    format::count(files),
                    format::count(total.files)
                )
            });
            thread::sleep(Duration::from_millis(10));
        }
        worker.join().expect("the cleanup does not panic")
    })
}

/// One line on stderr, rewritten in place and removed at the end. Silent when redirected.
struct StatusLine {
    enabled: bool,
    drawn: Option<Instant>,
}

impl StatusLine {
    fn new() -> StatusLine {
        StatusLine { enabled: stderr().is_terminal(), drawn: None }
    }

    fn update(&mut self, text: impl FnOnce() -> String) {
        let due = self.drawn.is_none_or(|drawn| drawn.elapsed() >= PROGRESS_INTERVAL);
        if self.enabled && due {
            eprint!("\r\x1b[K{}", text());
            let _ = stderr().flush();
            self.drawn = Some(Instant::now());
        }
    }
}

impl Drop for StatusLine {
    fn drop(&mut self) {
        if self.drawn.is_some() {
            eprint!("\r\x1b[K");
        }
    }
}
