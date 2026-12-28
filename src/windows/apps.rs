//! The apps that Windows lists as installed, and whether they are.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

use super::{
    program::{self, Presence},
    records::{sort, Contents, Place, Record, Registry, Root, Section},
};
use crate::format;

const UNINSTALL: [(Root, &str); 3] = [
    (Root::Machine, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
    (Root::Machine, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
    (Root::User, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
];

/// All apps that Windows shows, broken ones first.
pub fn find(registry: &Registry) -> Result<Vec<Record>> {
    Ok(find_all(registry)?.shown)
}

pub struct Apps {
    pub shown: Vec<Record>,
    /// Those that Windows does not list. They are a sign that something is installed.
    pub hidden: Vec<Record>,
}

pub fn find_all(registry: &Registry) -> Result<Apps> {
    let (mut shown, mut hidden) = (Vec::new(), Vec::new());
    for (root, path) in UNINSTALL {
        let list = match registry.root(root).open(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            list => list.context("cannot read the list of installed apps")?,
        };
        for id in list.subkeys().context("cannot read the list of installed apps")? {
            // One odd record must not hide the others.
            let empty = Contents { values: Vec::new(), keys: Vec::new() };
            let contents = Contents::read(&list, &id).unwrap_or(empty);
            let (section, reason) = judge(registry, &id, &contents);
            let place = Place { root, key: format!(r"{path}\{id}"), value: None };
            let (list, name) = match shown_name(&contents) {
                Some(name) => (&mut shown, name),
                None => (&mut hidden, filled(&contents, "DisplayName").unwrap_or(id)),
            };
            list.push(Record { section, name, reason, place, contents });
        }
    }
    sort(&mut shown);
    Ok(Apps { shown, hidden })
}

/// `None` for records that Windows hides as well: parts and updates of other programs.
fn shown_name(app: &Contents) -> Option<String> {
    let is_hidden = app.value("SystemComponent").and_then(|value| value.as_number()) == Some(1)
        || filled(app, "ParentKeyName").is_some()
        || filled(app, "ReleaseType")
            .is_some_and(|kind| kind.contains("Update") || kind == "Hotfix");
    let name = filled(app, "DisplayName")?;
    (!is_hidden).then_some(name)
}

fn filled(app: &Contents, name: &str) -> Option<String> {
    app.text(name).map(|text| text.trim().to_owned()).filter(|text| !text.is_empty())
}

enum Uninstaller {
    Works,
    Gone(String),
    Unclear(String),
    /// The record does not name any.
    None,
}

fn judge(registry: &Registry, id: &str, app: &Contents) -> (Section, String) {
    let line = filled(app, "UninstallString");
    let uninstaller = match &line {
        None => Uninstaller::None,
        Some(line) => uninstaller(registry, id, line),
    };
    let location = filled(app, "InstallLocation");
    let folder = location.as_deref().map(program::filled_folder);
    let has_program = filled(app, "DisplayIcon").is_some_and(|icon| shows_program(&icon, &line));

    if has_program || folder == Some(Presence::Present) {
        return match uninstaller {
            Uninstaller::Gone(why) => (Section::AppUninstallerGone, why),
            Uninstaller::Unclear(why) => (Section::AppUnclear, why),
            Uninstaller::Works | Uninstaller::None => {
                (Section::AppWorks, location.unwrap_or_default())
            }
        };
    }
    match (folder, uninstaller) {
        (Some(Presence::Missing(path)), Uninstaller::Gone(_) | Uninstaller::None) => {
            (Section::AppGone, missing(&path))
        }
        (Some(Presence::Missing(path)), Uninstaller::Works) => {
            (Section::AppFilesGone, missing(&path))
        }
        (_, Uninstaller::Works) => (Section::AppWorks, String::new()),
        (_, Uninstaller::Unclear(why)) => (Section::AppUnclear, why),
        (Some(Presence::Unknown(why)), _) => {
            (Section::AppUnclear, format!("{}: {why}", location.unwrap_or_default()))
        }
        // Without a folder in the record, that of the uninstaller has to do.
        (_, Uninstaller::Gone(why)) => match line.as_deref().map(program::command) {
            Some(Presence::Missing(program)) if is_folder_gone(&program) => (Section::AppGone, why),
            _ => (Section::AppUninstallerGone, why),
        },
        (_, Uninstaller::None) => {
            (Section::AppUnclear, "the record names no folder and no uninstaller".to_owned())
        }
    }
}

fn missing(path: &Path) -> String {
    format!("{} is missing", format::path(path))
}

/// Whether an app that does not say where it is went together with its uninstaller.
fn is_folder_gone(program: &Path) -> bool {
    // Many installers keep a copy of themselves apart from the app. Cleaning that up
    // says nothing about the app.
    let data = std::env::var("ProgramData").unwrap_or_default();
    let text = program.to_string_lossy().to_ascii_lowercase();
    let is_kept_apart = (!data.is_empty() && text.starts_with(&data.to_ascii_lowercase()))
        || ["package cache", "installshield installation information"]
            .iter()
            .any(|folder| text.contains(folder));
    if is_kept_apart {
        return false;
    }
    let folder = program.parent().and_then(Path::to_str);
    folder.is_some_and(|folder| matches!(program::filled_folder(folder), Presence::Missing(_)))
}

/// Whether the icon comes from an existing program, which then must be the app itself.
fn shows_program(icon: &str, uninstall: &Option<String>) -> bool {
    // `C:\App\app.exe,0`: the number selects an icon.
    let file = match icon.rsplit_once(',') {
        Some((file, number)) if number.trim().parse::<i32>().is_ok() => file,
        _ => icon,
    };
    let file = program::expand(file.trim().trim_matches('"')).to_lowercase();
    let is_uninstaller = uninstall
        .as_deref()
        .is_some_and(|line| program::expand(line).to_lowercase().contains(&file));
    file.ends_with(".exe")
        && !is_uninstaller
        && !program::is_in_windows(Path::new(&file))
        && program::path(&file) == Presence::Present
}

fn uninstaller(registry: &Registry, id: &str, line: &str) -> Uninstaller {
    if line.to_ascii_lowercase().contains("msiexec") {
        let product = product_code(line).or_else(|| product_code(id));
        return match product {
            Some(product) => installer_package(registry, &product),
            None => Uninstaller::Unclear("unusual uninstall command".to_owned()),
        };
    }
    match program::command(line) {
        Presence::Present => Uninstaller::Works,
        Presence::Missing(path) => Uninstaller::Gone(missing(&path)),
        Presence::Unknown(why) => Uninstaller::Unclear(format!("its uninstaller: {why}")),
    }
}

/// How to start the uninstaller of an app, if it has one that is there.
pub fn uninstall_command(record: &Record) -> Option<(PathBuf, String)> {
    let line = filled(&record.contents, "UninstallString")?;
    if line.to_ascii_lowercase().contains("msiexec") {
        if record.section == Section::AppUninstallerGone || record.section == Section::AppGone {
            return None;
        }
        // Such a line removes a patch of another product.
        let text = line.to_ascii_lowercase();
        if text.contains("/package")
            || text.split_whitespace().any(|word| word.starts_with("/p{") || word == "/p")
            || text.matches('{').count() > 1
        {
            return None;
        }
        let id = record.place.key.rsplit('\\').next()?;
        let product = product_code(&line).or_else(|| product_code(id))?;
        // Many records say `/I`, which would offer to repair the app.
        let program = program::expand(r"%SystemRoot%\System32\msiexec.exe");
        return Some((program.into(), format!("/X{product}")));
    }
    program::split(&line).filter(|(program, _)| program.is_absolute() && program.is_file())
}

/// The first `{8-4-4-4-12}` in a text.
fn product_code(text: &str) -> Option<String> {
    let code = text.get(text.find('{')?..)?.get(..38)?;
    let is_code = code.char_indices().all(|(at, char)| match at {
        0 => char == '{',
        37 => char == '}',
        9 | 14 | 19 | 24 => char == '-',
        _ => char.is_ascii_hexdigit(),
    });
    is_code.then(|| code.to_owned())
}

/// Windows Installer's own spelling of a product code: the first three groups
/// backwards, then every pair of digits swapped.
fn packed(product: &str) -> String {
    let digits: Vec<char> = product.chars().filter(char::is_ascii_hexdigit).collect();
    let groups = [8, 4, 4, 2, 2, 2, 2, 2, 2, 2, 2];
    let mut rest = digits.as_slice();
    let mut out = String::with_capacity(32);
    for size in groups {
        let (group, tail) = rest.split_at(size);
        out.extend(group.iter().rev());
        rest = tail;
    }
    out.to_ascii_uppercase()
}

/// Windows Installer can only uninstall with its copy of the package, or the original.
fn installer_package(registry: &Registry, product: &str) -> Uninstaller {
    const USERS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData";
    let unclear = || Uninstaller::Unclear("no access to the data of Windows Installer".to_owned());
    let users = match registry.machine.open(USERS) {
        Ok(users) => users,
        Err(_) => return unclear(),
    };
    let Ok(names) = users.subkeys() else { return unclear() };
    let mut result = Uninstaller::Gone("Windows Installer does not know this app".to_owned());
    for user in names {
        let path = format!(r"{user}\Products\{}\InstallProperties", packed(product));
        let properties = match users.open(&path) {
            Ok(properties) => properties,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return unclear(),
        };
        let Ok(values) = properties.values() else { return unclear() };
        let properties = Contents { values, keys: Vec::new() };
        let Some(package) = filled(&properties, "LocalPackage") else { return unclear() };
        // Not `program::path`, because this one belongs inside Windows.
        match fs::metadata(&package) {
            Ok(_) => return Uninstaller::Works,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return unclear(),
        }
        if may_have_original(registry, product, &properties) {
            return Uninstaller::Unclear("its installer may still be there".to_owned());
        }
        result = Uninstaller::Gone(format!("its installer {package} is missing"));
    }
    result
}

/// Whether the file that a product was installed from could still be there.
fn may_have_original(registry: &Registry, product: &str, properties: &Contents) -> bool {
    let Some(folder) = filled(properties, "InstallSource") else { return false };
    let path = format!(r"SOFTWARE\Classes\Installer\Products\{}\SourceList", packed(product));
    let sources = registry.machine.open(&path).and_then(|key| key.values());
    let name = sources
        .ok()
        .and_then(|values| filled(&Contents { values, keys: Vec::new() }, "PackageName"));
    let original = match name {
        Some(name) => program::path(&format!(r"{}\{name}", folder.trim_end_matches('\\'))),
        None => program::filled_folder(&folder),
    };
    !matches!(original, Presence::Missing(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_products_are_uninstalled() {
        let command = |line: &str| {
            uninstall_command(&Record {
                section: Section::AppWorks,
                name: String::new(),
                reason: String::new(),
                place: Place { root: Root::User, key: r"Uninstall\app".to_owned(), value: None },
                contents: Contents {
                    values: vec![crate::windows::registry::Value::text("UninstallString", line)],
                    keys: Vec::new(),
                },
            })
        };
        let (a, b) =
            ("{7C3DDC52-B63F-463D-B41E-9D619EF93823}", "{7C3DDC52-B63F-463D-B41E-9D619EF93824}");
        assert_eq!(command(&format!("MsiExec.exe /I{a}")).unwrap().1, format!("/X{a}"));
        assert_eq!(command(&format!("msiexec /package {a} /uninstall {b}")), None);
        assert_eq!(command(&format!("msiexec /p {b}")), None);
        assert!(command(&format!("MsiExec.exe /X{a} /passive")).is_some());
        assert_eq!(command("rundll32 a,b"), None);
        assert_eq!(command(r"C:\no-such\un.exe /S"), None);
    }

    #[test]
    fn product_codes_are_found_and_packed() {
        let code = "{7C3DDC52-B63F-463D-B41E-9D619EF93823}";
        assert_eq!(product_code(&format!("MsiExec.exe /X{code} /q")).as_deref(), Some(code));
        assert_eq!(packed(code), "25CDD3C7F36BD3644BE1D916E99F8332");
        for other in ["MsiExec.exe /X", "{7C3DDC52}", "{7C3DDC52-B63F-463D-B41E-9D619EF9382é"] {
            assert_eq!(product_code(other), None);
        }
    }
}
