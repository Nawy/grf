//! Registry entries that only point to a program which no longer exists.
//!
//! The places are a fixed list: in each of them an entry has no use without its
//! program. COM classes, services, shared DLLs and the like are left alone on purpose.

use std::{io, path::Path};

use anyhow::{Context, Result};

use super::{
    program::{self, Presence},
    records::{sort, Contents, Place, Record, Registry, Root, Section},
};
use crate::format;

const BOTH: [Root; 2] = [Root::Machine, Root::User];
const CLASSES: &str = r"SOFTWARE\Classes";
const COMPATIBILITY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\AppCompatFlags";
const MUI_CACHE: &str =
    r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";

pub fn find(registry: &Registry) -> Result<Vec<Record>> {
    let mut search = Search { registry, records: Vec::new() };
    search.run_all().context("cannot search the registry")?;
    let mut records = search.records;
    sort(&mut records);
    Ok(records)
}

struct Search<'a> {
    registry: &'a Registry,
    records: Vec<Record>,
}

impl Search<'_> {
    fn run_all(&mut self) -> io::Result<()> {
        for root in BOTH {
            for software in ["SOFTWARE", r"SOFTWARE\WOW6432Node"] {
                let current = format!(r"{software}\Microsoft\Windows\CurrentVersion");
                self.values(Section::Startup, root, &format!(r"{current}\Run"), |name, text| {
                    Some((name.to_owned(), missing(program::command(text))?))
                })?;
            }
            // Windows shows the same list to 32-bit programs.
            self.app_paths(root, r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths")?;
            self.programs_with_verbs(Section::OpenWith, root, &format!(r"{CLASSES}\Applications"))?;
            self.programs_with_verbs(Section::FileType, root, CLASSES)?;
            self.default_apps(root)?;
            let layers = format!(r"{COMPATIBILITY}\Layers");
            self.values(Section::Compatibility, root, &layers, |name, _| by_name(name))?;
        }
        let history = format!(r"{COMPATIBILITY}\Compatibility Assistant\Store");
        self.values(Section::History, Root::User, &history, |name, _| by_name(name))?;
        self.values(Section::History, Root::User, MUI_CACHE, |name, _| {
            let program = name
                .strip_suffix(".FriendlyAppName")
                .or_else(|| name.strip_suffix(".ApplicationCompany"))?;
            by_name(program)
        })
    }

    /// Checks every value of a key. `dead` gets its name and text, and returns what to
    /// show for those to list.
    fn values(
        &mut self,
        section: Section,
        root: Root,
        path: &str,
        dead: impl Fn(&str, &str) -> Option<(String, String)>,
    ) -> io::Result<()> {
        let Some(key) = optional(self.registry.root(root).open(path))? else { return Ok(()) };
        for value in key.values()? {
            // The default value is not an entry of its own in any of these places.
            if value.name.is_empty() {
                continue;
            }
            let text = value.as_text().unwrap_or_default();
            let Some((name, reason)) = dead(&value.name, &text) else { continue };
            let place = Place { root, key: path.to_owned(), value: Some(value.name.clone()) };
            let contents = Contents { values: vec![value], keys: Vec::new() };
            self.records.push(Record { section, name, reason, place, contents });
        }
        Ok(())
    }

    /// Names that work in the Run dialog.
    fn app_paths(&mut self, root: Root, path: &str) -> io::Result<()> {
        self.keys(Section::AppPath, root, path, |_, contents| {
            missing(program::path(&contents.text("")?))
        })
    }

    /// Keys whose `shell` part says how to open something.
    fn programs_with_verbs(&mut self, section: Section, root: Root, path: &str) -> io::Result<()> {
        let other = match root {
            Root::Machine => &self.registry.user,
            Root::User => &self.registry.machine,
        };
        self.keys(section, root, path, |name, contents| {
            if section == Section::FileType && !belongs_to_one_program(contents) {
                return None;
            }
            // Windows merges both, so a way to open it in the other one counts too.
            match optional(Contents::read(other, &format!(r"{path}\{name}"))) {
                Ok(Some(half)) if half.key("shell").is_some() => {
                    all_verbs_missing(&half)?;
                }
                Ok(_) => {}
                Err(_) => return None,
            }
            all_verbs_missing(contents)
        })
    }

    fn keys(
        &mut self,
        section: Section,
        root: Root,
        path: &str,
        dead: impl Fn(&str, &Contents) -> Option<String>,
    ) -> io::Result<()> {
        let Some(list) = optional(self.registry.root(root).open(path))? else { return Ok(()) };
        for name in list.subkeys()? {
            if section == Section::FileType && !is_file_type(&list, &name) {
                continue;
            }
            // Unreadable ones cannot be judged or restored.
            let Ok(contents) = Contents::read(&list, &name) else { continue };
            let Some(reason) = dead(&name, &contents) else { continue };
            let place = Place { root, key: format!(r"{path}\{name}"), value: None };
            self.records.push(Record { section, name, reason, place, contents });
        }
        Ok(())
    }

    /// Programs that offer themselves as default apps name a key that describes them.
    fn default_apps(&mut self, root: Root) -> io::Result<()> {
        let registry = self.registry;
        self.values(Section::DefaultApp, root, r"SOFTWARE\RegisteredApplications", |name, text| {
            let below = text.get(..9).filter(|start| start.eq_ignore_ascii_case(r"SOFTWARE\"));
            let program = &text[below?.len()..];
            // Windows looks after its own ones and those of Store apps.
            if name.starts_with("AppX")
                || ["microsoft\\", "classes\\"]
                    .iter()
                    .any(|own| program.to_ascii_lowercase().starts_with(own))
            {
                return None;
            }
            let is_gone = BOTH.into_iter().all(|root| {
                [text, &format!(r"SOFTWARE\WOW6432Node\{program}")].into_iter().all(|path| {
                    let result = registry.root(root).open(path);
                    result.is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
                })
            });
            is_gone.then(|| (name.to_owned(), format!("the key {text} is missing")))
        })
    }
}

/// Whether to look at a key in the list of classes at all: reading everything in there
/// would take long, and most of it is not about opening files.
fn is_file_type(classes: &super::registry::Key, name: &str) -> bool {
    // Many programs add their menu entries to these, for all files or folders.
    const SHARED: [&str; 13] = [
        "*",
        "AllFilesystemObjects",
        "AudioCD",
        "CompressedFolder",
        "DesktopBackground",
        "Directory",
        "Drive",
        "DVD",
        "Folder",
        "LibraryFolder",
        "Network",
        "SystemFileAssociations",
        "Unknown",
    ];
    // Extensions such as `.txt` are shared too, and `Applications` has its own section.
    !name.starts_with('.')
        && !name.eq_ignore_ascii_case("Applications")
        && !SHARED.iter().any(|shared| shared.eq_ignore_ascii_case(name))
        && classes.open(&format!(r"{name}\shell")).is_ok()
}

/// Anything beyond the usual parts of a file type may come from another program and
/// still work.
fn belongs_to_one_program(class: &Contents) -> bool {
    class.keys.iter().all(|(name, _)| {
        ["shell", "DefaultIcon", "Application"].iter().any(|known| known.eq_ignore_ascii_case(name))
    })
}

/// The missing program if every way to open this leads to one.
fn all_verbs_missing(contents: &Contents) -> Option<String> {
    let mut first = None;
    for (_, verb) in &contents.key("shell")?.keys {
        let command = verb.key("command")?;
        // These take precedence over the text and lead elsewhere.
        if verb.key("DropTarget").is_some()
            || verb.key("shell").is_some()
            || command.value("DelegateExecute").is_some()
            || command.value("command").is_some()
        {
            return None;
        }
        let reason = missing(program::command(&command.text("")?))?;
        first.get_or_insert(reason);
    }
    first
}

/// For values that are named like the program they are about.
fn by_name(program: &str) -> Option<(String, String)> {
    let reason = missing(program::path(program))?;
    let name = Path::new(program).file_name()?.to_str()?;
    Some((name.to_owned(), reason))
}

fn missing(presence: Presence) -> Option<String> {
    match presence {
        Presence::Missing(path) => Some(format!("{} is missing", format::path(&path))),
        _ => None,
    }
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
