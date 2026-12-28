//! Entries of the registry that the user can review, and where they are.

use std::{fmt, io};

use anyhow::Result;

use crate::{
    apps, leftovers,
    win::registry::{Access, Key, Value},
};

/// The two trees that hold settings of programs. Tests use trees of their own.
#[derive(Debug)]
pub struct Registry {
    pub machine: Key,
    pub user: Key,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    /// For all users; changes need administrator rights.
    Machine,
    User,
}

impl Registry {
    pub fn of_this_pc() -> Registry {
        Registry { machine: Key::local_machine(), user: Key::current_user() }
    }

    pub fn root(&self, root: Root) -> &Key {
        match root {
            Root::Machine => &self.machine,
            Root::User => &self.user,
        }
    }
}

/// What to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Apps,
    Registry,
}

impl Tool {
    pub fn find(self, registry: &Registry) -> Result<Vec<Record>> {
        match self {
            Tool::Apps => apps::find(registry),
            Tool::Registry => leftovers::find(registry),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Tool::Apps => "Installed apps",
            Tool::Registry => "Registry",
        }
    }
}

/// A key, or one value in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub root: Root,
    pub key: String,
    pub value: Option<String>,
}

impl Place {
    /// The key as registry tools spell it.
    pub fn full_key(&self) -> String {
        let root = match self.root {
            Root::Machine => "HKEY_LOCAL_MACHINE",
            Root::User => "HKEY_CURRENT_USER",
        };
        format!(r"{root}\{}", self.key)
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", one_line(&self.full_key()))?;
        match &self.value {
            Some(value) => write!(f, " → {}", one_line(value)),
            None => Ok(()),
        }
    }
}

/// Everything in a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contents {
    pub values: Vec<Value>,
    pub keys: Vec<(String, Contents)>,
}

impl Contents {
    /// Fails if anything in the key cannot be read, or is a link to elsewhere: such a
    /// key could not be restored.
    pub fn read(parent: &Key, path: &str) -> io::Result<Contents> {
        let key = parent.open_itself(path, Access::Read)?;
        if key.is_link()? {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let keys = key.subkeys()?.into_iter().map(|name| {
            let contents = Contents::read(&key, &name)?;
            Ok((name, contents))
        });
        Ok(Contents { keys: keys.collect::<io::Result<_>>()?, values: key.values()? })
    }

    /// Text of a value. Names are not case-sensitive.
    pub fn text(&self, name: &str) -> Option<String> {
        self.value(name)?.as_text()
    }

    /// A key directly below.
    pub fn key(&self, name: &str) -> Option<&Contents> {
        self.keys.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, key)| key)
    }

    pub fn value(&self, name: &str) -> Option<&Value> {
        self.values.iter().find(|value| value.name.eq_ignore_ascii_case(name))
    }
}

/// One thing in a list, with the reason why it is in its section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub section: Section,
    pub name: String,
    pub reason: String,
    pub place: Place,
    /// As found; for a single value just that one.
    pub contents: Contents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    AppGone,
    AppFilesGone,
    AppUninstallerGone,
    AppUnclear,
    AppWorks,
    Startup,
    AppPath,
    OpenWith,
    FileType,
    DefaultApp,
    Compatibility,
    History,
}

pub struct SectionInfo {
    pub section: Section,
    pub title: &'static str,
    pub hint: &'static str,
    /// Whether its records may be removed.
    pub removable: bool,
}

/// In display order, the same as in [`Section`].
pub const SECTIONS: &[SectionInfo] = &[
    SectionInfo {
        section: Section::AppGone,
        title: "Broken: the app is gone",
        hint: "Only the record is left",
        removable: true,
    },
    SectionInfo {
        section: Section::AppFilesGone,
        title: "Broken: files are gone, the uninstaller is there",
        hint: "Try to uninstall it in Windows first",
        removable: true,
    },
    SectionInfo {
        section: Section::AppUninstallerGone,
        title: "Broken: cannot be uninstalled",
        hint: "Its files may still be there and would stay",
        removable: true,
    },
    SectionInfo {
        section: Section::AppUnclear,
        title: "Cannot tell",
        hint: "Nothing proves that it is broken",
        removable: false,
    },
    SectionInfo {
        section: Section::AppWorks,
        title: "Working",
        hint: "Uninstall these in Windows",
        removable: false,
    },
    SectionInfo {
        section: Section::Startup,
        title: "Startup entries",
        hint: "Windows tries to start these at every sign-in",
        removable: true,
    },
    SectionInfo {
        section: Section::AppPath,
        title: "Program names",
        hint: "For the Run dialog and other programs",
        removable: true,
    },
    SectionInfo {
        section: Section::OpenWith,
        title: "Open with",
        hint: "Programs offered to open files",
        removable: true,
    },
    SectionInfo {
        section: Section::FileType,
        title: "File types and links",
        hint: "Nothing is left that could open these",
        removable: true,
    },
    SectionInfo {
        section: Section::DefaultApp,
        title: "Default apps",
        hint: "Programs offered in the settings for default apps",
        removable: true,
    },
    SectionInfo {
        section: Section::Compatibility,
        title: "Compatibility settings",
        hint: "Such as always run as administrator",
        removable: true,
    },
    SectionInfo {
        section: Section::History,
        title: "Program history",
        hint: "Names of programs that once ran",
        removable: true,
    },
];

impl Section {
    pub fn info(self) -> &'static SectionInfo {
        &SECTIONS[self as usize]
    }
}

/// Puts records into display order and makes their texts fit for a terminal.
pub fn sort(records: &mut [Record]) {
    for record in records.iter_mut() {
        record.name = one_line(&record.name);
        record.reason = one_line(&record.reason);
    }
    records.sort_by_cached_key(|record| {
        (record.section, record.name.to_lowercase(), record.place.to_string())
    });
}

/// Line breaks would garble a list, and other control characters the terminal.
pub fn one_line(text: &str) -> String {
    text.replace(char::is_control, " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_are_listed_in_their_own_order() {
        for (index, info) in SECTIONS.iter().enumerate() {
            assert_eq!(info.section as usize, index);
        }
    }
}
