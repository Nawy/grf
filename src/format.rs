//! Human-readable numbers and paths.

use std::{borrow::Cow, path::Path};

/// Shows a path without the `\\?\` prefix used internally for long paths. File names can
/// contain control characters, which would garble the terminal.
pub fn path(path: &Path) -> Cow<'_, str> {
    match path.to_string_lossy() {
        text if text.contains(char::is_control) => Cow::Owned(one_line(&text)),
        Cow::Borrowed(text) => Cow::Borrowed(text.strip_prefix(r"\\?\").unwrap_or(text)),
        Cow::Owned(text) => Cow::Owned(text.trim_start_matches(r"\\?\").to_owned()),
    }
}

/// Line breaks would garble a list, and other control characters the terminal.
pub fn one_line(text: &str) -> String {
    text.replace(char::is_control, " ")
}

/// Formats a byte count with binary units, as they are common for disks.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if count < 1024 {
        return format!("{count} B");
    }
    let mut value = count as f64 / 1024.0;
    let mut unit = 0;
    // 1023.995 and up would print as "1024.00".
    while value >= 1023.995 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.2} {}", UNITS[unit])
}

/// Formats an integer with thousands separators.
pub fn count(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Formats a number of files, such as `1 file` or `1,420 files`.
pub fn files(number: u64) -> String {
    format!("{} {}", count(number), if number == 1 { "file" } else { "files" })
}

/// Draws a `width`-cell bar filled to `ratio` (clamped to 0..=1).
pub fn bar(ratio: f64, width: usize) -> String {
    let filled = (ratio.clamp(0.0, 1.0) * width as f64).round() as usize;
    "█".repeat(filled) + &"░".repeat(width - filled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_picks_the_largest_fitting_unit() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.00 KB");
        assert_eq!(bytes(1024 * 1024 - 1), "1.00 MB");
        assert_eq!(bytes(1_932_735_283), "1.80 GB");
        assert_eq!(bytes(u64::MAX), "16384.00 PB");
    }

    #[test]
    fn path_drops_the_long_path_prefix() {
        assert_eq!(path(Path::new(r"\\?\C:\a")), r"C:\a");
        assert_eq!(path(Path::new(r"C:\a")), r"C:\a");
    }

    #[test]
    fn count_groups_thousands() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1_000), "1,000");
        assert_eq!(count(34_200_100), "34,200,100");
        assert_eq!(files(1), "1 file");
        assert_eq!(files(1_420), "1,420 files");
    }

    #[test]
    fn bar_is_always_the_requested_width() {
        assert_eq!(bar(0.8, 10), "████████░░");
        assert_eq!(bar(7.0, 4), "████");
        assert_eq!(bar(f64::NAN, 4), "░░░░");
    }
}
