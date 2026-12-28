//! What apps keep on the disk: their folder, settings, logs, shortcuts and the like.
//!
//! Only names connect a folder to an app. So this is strict when it says that a folder
//! belongs to an app that is gone, and generous when it looks for reasons to keep it.

use std::{
    collections::{btree_map::Entry, BTreeMap, HashSet},
    env, fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

use anyhow::Result;
use rayon::prelude::*;

use super::{
    api, apps, gate, leftovers, program,
    records::{Place, Record, Registry, Root, Section},
};
use crate::{
    format::{self, one_line},
    rules::DAY,
};

/// Folders that nobody used for this long may be shown even if no app is known.
const IDLE_DAYS: u64 = 30;

/// Where apps keep their files. Tests use folders of their own.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub programs: Vec<PathBuf>,
    pub data: Vec<PathBuf>,
    pub menus: Vec<PathBuf>,
    pub dumps: Option<PathBuf>,
    /// Has hidden folders such as `.app`.
    pub profile: Option<PathBuf>,
    /// Has folders with work of the user, such as saved games.
    pub documents: Vec<PathBuf>,
    /// Folders with programs that work by name.
    pub search_path: Vec<PathBuf>,
}

impl Places {
    pub fn of_this_pc() -> Places {
        let folder = |variable: &str, below: &str| {
            let base = PathBuf::from(env::var_os(variable)?);
            real(&if below.is_empty() { base } else { base.join(below) })
        };
        let all = |list: &[(&str, &str)]| -> Vec<PathBuf> {
            list.iter().filter_map(|(variable, below)| folder(variable, below)).collect()
        };
        const MENU: &str = r"Microsoft\Windows\Start Menu\Programs";
        Places {
            programs: all(&[
                ("ProgramW6432", ""),
                ("ProgramFiles(x86)", ""),
                ("LOCALAPPDATA", "Programs"),
            ]),
            data: all(&[
                ("APPDATA", ""),
                ("LOCALAPPDATA", ""),
                ("USERPROFILE", r"AppData\LocalLow"),
                ("ProgramData", ""),
            ]),
            menus: all(&[("APPDATA", MENU), ("ProgramData", MENU)]),
            dumps: folder("LOCALAPPDATA", "CrashDumps"),
            profile: folder("USERPROFILE", ""),
            documents: all(&[
                ("USERPROFILE", "Documents"),
                ("USERPROFILE", r"Documents\My Games"),
                ("USERPROFILE", "Saved Games"),
            ]),
            search_path: env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .filter(|folder| !program::is_in_windows(folder))
                .filter_map(|folder| real(&folder))
                .collect(),
        }
    }

    fn roots(&self) -> impl Iterator<Item = &PathBuf> {
        self.programs.iter().chain(&self.data).chain(&self.menus).chain(&self.documents)
    }
}

/// The location without links and without the `\\?\` that not all of Windows understands.
fn real(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    Some(PathBuf::from(&*format::path(&path)))
}

/// Whose files to look for.
#[derive(Debug, Clone)]
pub enum Subject {
    Apps(Vec<Record>),
    /// All apps that are gone.
    Leftovers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Gone,
    /// No app is known that these files belong to.
    Unknown,
    /// Has to be uninstalled before anything can be removed.
    Installed,
}

impl State {
    pub fn title(self) -> &'static str {
        match self {
            State::Gone => "Apps that are gone or broken",
            State::Unknown => "No app found: check yourself",
            State::Installed => "Installed",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            State::Gone => "What these apps left behind",
            State::Unknown => "These may belong to a portable program, a game or your own work",
            State::Installed => "Uninstall it first, then its leftovers can be removed",
        }
    }
}

/// An app with its files.
#[derive(Debug, Clone)]
pub struct Group {
    pub state: State,
    pub name: String,
    pub reason: String,
    /// The entry in the list of installed apps, if there still is one.
    pub record: Option<Record>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    Program,
    Data,
    Shortcut,
    CrashReport,
    /// Made by the user with the app, such as saved games.
    Work,
}

impl What {
    pub fn name(self) -> &'static str {
        match self {
            What::Program => "App folder",
            What::Data => "Data",
            What::Shortcut => "Shortcut",
            What::CrashReport => "Crash report",
            What::Work => "Your files",
        }
    }
}

/// A file or folder that can only be removed as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub what: What,
    pub path: PathBuf,
    /// Tells whether something else took its place later.
    pub created: u64,
    pub size: Size,
    /// Whether it is meant for all users, so that only an administrator can remove it.
    pub restricted: bool,
    /// Why it has to stay.
    pub keep: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Size {
    pub files: u64,
    pub bytes: u64,
    pub logs: u64,
    pub caches: u64,
    /// When the newest file was written.
    pub newest: u64,
    pub has_programs: bool,
}

impl Item {
    /// What is in there, such as `Settings and data, logs 2 MB`.
    pub fn content(&self) -> String {
        if self.what != What::Data {
            return self.what.name().to_owned();
        }
        let Size { bytes, logs, caches, .. } = self.size;
        let mut parts = Vec::new();
        if bytes > logs + caches || bytes == 0 {
            parts.push("settings and data".to_owned());
        }
        for (name, size) in [("logs", logs), ("cache", caches)] {
            if size > 0 {
                parts.push(format!("{name} {}", format::bytes(size)));
            }
        }
        let text = parts.join(", ");
        text[..1].to_uppercase() + &text[1..]
    }
}

/// Finds the files and measures them.
pub fn find(registry: &Registry, places: &Places, subject: &Subject) -> Result<Vec<Group>> {
    let mut groups = search(registry, places, subject)?;
    for item in groups.iter_mut().flat_map(|group| &mut group.items) {
        item.restricted = places.roots().any(|root| is_within(&item.path, root))
            && !places.profile.iter().any(|profile| is_within(&item.path, profile));
    }
    groups.par_iter_mut().flat_map(|group| &mut group.items).for_each(|item| {
        item.size = measure(&item.path);
    });
    if matches!(subject, Subject::Leftovers) {
        let recent = api::now().saturating_sub(IDLE_DAYS * DAY);
        let is_recent = |group: &Group| group.items.iter().any(|item| item.size.newest >= recent);
        groups.retain(|group| {
            group.state != State::Unknown
                || !is_recent(group) && group.items.iter().any(|item| item.size.files > 0)
        });
        for group in &mut groups {
            if group.state == State::Gone && is_recent(group) {
                group.state = State::Unknown;
                group.reason = "Used within a month, so it may be installed elsewhere".to_owned();
            } else if group.state == State::Unknown
                && !group.reason.starts_with("Still")
                && group.items.iter().any(|item| item.size.has_programs)
            {
                group.reason = "Contains a program, which may still work".to_owned();
            }
        }
    }
    groups.sort_by_cached_key(|group| (group.state, group.name.to_lowercase()));
    Ok(groups)
}

/// The same without sizes, which take most of the time.
pub fn search(registry: &Registry, places: &Places, subject: &Subject) -> Result<Vec<Group>> {
    let world = World::new(registry, places)?;
    Ok(match subject {
        Subject::Apps(records) => records.iter().map(|record| world.app(record)).collect(),
        Subject::Leftovers => world.leftovers(),
    })
}

/// A sign that a program is installed.
struct Installed {
    name: String,
    keys: Vec<String>,
    publisher: Option<String>,
    folder: Option<PathBuf>,
    /// For those in the list of installed apps.
    place: Option<Place>,
}

/// An app whose files are wanted.
#[derive(Default)]
struct Wanted {
    name: String,
    reason: String,
    keys: Vec<String>,
    /// Names of its programs without extension.
    programs: Vec<String>,
}

struct World<'a> {
    places: &'a Places,
    records: Vec<Record>,
    installed: Vec<Installed>,
    lost: Vec<Wanted>,
    /// Folders in the usual places. Listed once, because every app looks at all of them.
    folders: Vec<Folder>,
    /// Name and content of all shortcuts in the Start menu, in lower case.
    shortcuts: Vec<(PathBuf, String)>,
}

/// Reads shortcuts without their format: paths are in there as plain text, either with
/// one or with two bytes for each character.
fn read_shortcuts(places: &Places) -> Vec<(PathBuf, String)> {
    let mut pending = places.menus.clone();
    let mut all = Vec::new();
    while let Some(folder) = pending.pop() {
        for file in files(&folder) {
            let is_link = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            if let (true, Ok(bytes)) = (is_link, fs::read(&file)) {
                // Two bytes for each character can start at an even or an odd place.
                let wide = |bytes: &[u8]| {
                    let units =
                        bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair));
                    String::from_utf16_lossy(&units.collect::<Vec<_>>())
                };
                let odd = wide(bytes.get(1..).unwrap_or_default());
                let text = [api::ansi_text(&bytes), wide(&bytes), odd].join("\n");
                all.push((file, text.to_lowercase()));
            }
        }
        pending.extend(folders(&folder));
    }
    all
}

struct Folder {
    what: What,
    path: PathBuf,
    key: String,
    /// The folders in there, with their keys.
    below: Vec<(PathBuf, String)>,
}

fn list_folders(places: &Places) -> Vec<Folder> {
    let programs = places.programs.iter().map(|root| (What::Program, root));
    let data = places.data.iter().map(|root| (What::Data, root));
    let all: Vec<_> = programs
        .chain(data)
        .flat_map(|(what, root)| folders(root).into_iter().map(move |path| (what, path)))
        .filter(|(_, path)| !is_shared(&folder_key(path)))
        .collect();
    let list = all.into_par_iter().map(|(what, path)| {
        let below = folders(&path).into_iter().map(|below| {
            let key = folder_key(&below);
            (below, key)
        });
        Folder { what, key: folder_key(&path), below: below.collect(), path }
    });
    list.collect()
}

impl World<'_> {
    fn new<'a>(registry: &Registry, places: &'a Places) -> Result<World<'a>> {
        let apps::Apps { shown: records, hidden } = apps::find_all(registry)?;
        let is_gone =
            |record: &Record| matches!(record.section, Section::AppGone | Section::AppFilesGone);
        let mut lost: BTreeMap<String, Wanted> = BTreeMap::new();
        for app in records.iter().filter(|record| is_gone(record)).map(wanted) {
            add_lost(&mut lost, app);
        }
        let present = records.iter().chain(&hidden).filter(|record| !is_gone(record));
        let mut installed: Vec<Installed> = present
            .map(|record| Installed {
                name: record.name.clone(),
                keys: wanted(record).keys,
                publisher: record.contents.text("Publisher").map(|name| publisher_key(&name)),
                folder: app_folder(record),
                place: Some(record.place.clone()),
            })
            .collect();
        installed.extend(other_programs(registry, places));
        for entry in leftovers::find(registry)? {
            if let Some(app) = from_history(&entry, places) {
                add_lost(&mut lost, app);
            }
        }
        Ok(World {
            places,
            records,
            installed,
            lost: lost.into_values().collect(),
            folders: list_folders(places),
            shortcuts: read_shortcuts(places),
        })
    }

    /// The files of one app. Its record may be gone by now.
    fn app(&self, record: &Record) -> Group {
        let current = self.records.iter().find(|current| current.place == record.place);
        let folder = app_folder(record);
        let app = wanted(record);
        // Programs in the app folder are its own, but only if that is a folder of its own.
        let is_link = recorded_folder(record).is_some_and(|folder| is_behind_link(&folder));
        let own =
            folder.as_ref().filter(|folder| !is_link && self.why_not_own(folder, &app).is_none());
        // An app with an entry of its own is another one, even in the same folder.
        let is_own = |sign: &Installed| match &sign.place {
            Some(place) => *place == record.place,
            None => matches!((&sign.folder, own),
                (Some(sign), Some(own)) if is_within(sign, own)),
        };
        let mut items = self.files_of(&app, &is_own);
        if let Some(mut item) = folder.clone().and_then(|folder| item(What::Program, folder)) {
            items.retain(|other| !is_within(&other.path, &item.path));
            item.keep = is_link
                .then(|| "behind a link".to_owned())
                .or_else(|| self.why_not_own(&item.path, &app))
                .or_else(|| self.why_shared(&item.path, &app, &is_own));
            items.insert(0, item);
        }
        let (state, reason) = match current {
            Some(current) if current.section.info().removable => {
                (State::Gone, current.reason.clone())
            }
            Some(current) => (State::Installed, current.reason.clone()),
            None => (State::Gone, "Not installed any more".to_owned()),
        };
        if state == State::Installed {
            for item in &mut items {
                item.keep = Some("the app is installed".to_owned());
            }
        }
        Group { state, name: record.name.clone(), reason, record: current.cloned(), items }
    }

    /// A record can name any folder, even `C:\Program Files`.
    fn why_not_own(&self, folder: &Path, app: &Wanted) -> Option<String> {
        if !gate::may_recycle(folder)
            || self.places.roots().any(|root| is_within(root, folder))
            || self.places.profile.iter().any(|profile| is_within(profile, folder))
        {
            return Some("not a folder of its own".to_owned());
        }
        let key = folder_key(folder);
        let is_named_alike = !is_shared(&key)
            && (similar(&key, &name_key(&app.name))
                || app.programs.iter().any(|program| similar(&key, &name_key(program))));
        (!is_named_alike).then(|| "its name does not match the app".to_owned())
    }

    /// Whether another app may be in the app folder, or be the one it really belongs to.
    fn why_shared(
        &self,
        folder: &Path,
        app: &Wanted,
        is_own: &dyn Fn(&Installed) -> bool,
    ) -> Option<String> {
        if let Some(name) = self.other_inside(folder, is_own) {
            return Some(format!("also contains {name}"));
        }
        // A new version often keeps the folder of an old one, and does not always say so.
        let names = [folder_key(folder), name_key(&app.name)];
        let others = self.installed.iter().filter(|sign| sign.place.is_some() && !is_own(sign));
        let mut others = others
            .filter(|sign| sign.keys.iter().any(|key| names.iter().any(|name| similar(name, key))));
        if let Some(other) = others.next() {
            return Some(format!("may be used by {}", other.name));
        }
        // It may be the folder of a publisher with several apps.
        let is_publisher = |sign: &&Installed| {
            sign.publisher.as_ref().is_some_and(|publisher| similar(publisher, &names[0]))
        };
        let mut others = self.installed.iter().filter(|sign| sign.place.is_some() && !is_own(sign));
        if let Some(other) = others.find(is_publisher) {
            return Some(format!("may be shared with {}", other.name));
        }
        // Usual parts of one program.
        const PARTS: [&str; 14] = [
            "lib",
            "libs",
            "libraries",
            "plugin",
            "plugins",
            "addons",
            "extensions",
            "runtime",
            "jre",
            "jdk",
            "redist",
            "drivers",
            "resources",
            "modules",
        ];
        let is_other = |path: &PathBuf| {
            let key = folder_key(path);
            !is_generic(&key)
                && !is_shared(&key)
                && !PARTS.contains(&key.as_str())
                && !app.keys.iter().any(|own| similar(own, &key))
                && contains_program(path, 3)
        };
        let other = folders(folder).into_iter().find(is_other)?;
        Some(format!("also contains {}", file_name(&other)))
    }

    /// The name of another program that is installed in this folder.
    fn installed_inside(
        &self,
        folder: &Path,
        is_own: &dyn Fn(&Installed) -> bool,
    ) -> Option<String> {
        let is_inside = |sign: &&Installed| {
            sign.folder.as_ref().is_some_and(|inner| is_within(inner, folder)) && !is_own(sign)
        };
        self.installed.iter().find(is_inside).map(|sign| sign.name.clone())
    }

    /// The name of another installed app that is, or has files, in this folder.
    fn other_inside(&self, folder: &Path, is_own: &dyn Fn(&Installed) -> bool) -> Option<String> {
        if let Some(name) = self.installed_inside(folder, is_own) {
            return Some(name);
        }
        let below = folders(folder);
        let deeper = below.iter().flat_map(|path| folders(path));
        let names: HashSet<String> = below
            .iter()
            .cloned()
            .chain(deeper)
            .map(|path| folder_key(&path))
            .filter(|key| !is_generic(key) && !is_shared(key))
            .collect();
        let apps = self.installed.iter().filter(|sign| sign.place.is_some());
        apps.filter(|sign| sign.keys.iter().any(|key| names.contains(key)))
            .find(|sign| !is_own(sign))
            .map(|sign| sign.name.clone())
    }

    fn files_of(&self, app: &Wanted, is_own: &dyn Fn(&Installed) -> bool) -> Vec<Item> {
        let is_match = |path: &Path| app.keys.contains(&folder_key(path));
        let mut items = Vec::new();
        let mut add = |what, path: PathBuf| {
            if let Some(mut item) = item(what, path) {
                item.keep = self
                    .user_of(&folder_key(&item.path), is_own)
                    .map(|other| format!("may be used by {}", other.name))
                    .or_else(|| {
                        // A part of the app may well be called like another app.
                        let key = folder_key(&item.path);
                        let other = match is_named_after(&key, app) {
                            true => self.installed_inside(&item.path, is_own)?,
                            false => self.other_inside(&item.path, is_own)?,
                        };
                        Some(format!("also contains {other}"))
                    });
                if !gate::may_recycle(&item.path) {
                    item.keep = Some("protected".to_owned());
                }
                if let (None, Some(name)) = (&item.keep, self.started_from(&item.path)) {
                    item.keep = Some(format!("{name} in the Start menu starts a program in there"));
                }
                items.push(item);
            }
        };
        for folder in &self.folders {
            if app.keys.contains(&folder.key) {
                add(folder.what, folder.path.clone());
                continue;
            }
            // Folders of a publisher stay, even if nothing else is in there.
            for (path, key) in &folder.below {
                if app.keys.contains(key) {
                    add(folder.what, path.clone());
                }
            }
        }
        for menu in &self.places.menus {
            let below = folders(menu).into_iter().flat_map(|folder| files(&folder));
            files(menu)
                .into_iter()
                .chain(folders(menu))
                .chain(below)
                .filter(|path| {
                    let is_link = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
                    is_link && app.keys.contains(&name_key(&stem(path)))
                        || !is_link && path.is_dir() && is_match(path)
                })
                .for_each(|path| add(What::Shortcut, path));
        }
        for path in self.places.dumps.iter().flat_map(|folder| files(folder)) {
            // `app.exe.1234.dmp`
            let name = file_name(&path).to_lowercase();
            if app.programs.iter().any(|program| name.starts_with(&format!("{program}.exe."))) {
                add(What::CrashReport, path);
            }
        }
        for folder in self.places.profile.iter().flat_map(|profile| folders(profile)) {
            let name = file_name(&folder);
            if name.starts_with('.') && !is_shared(&name_key(&name)) && is_match(&folder) {
                add(What::Data, folder);
            }
        }
        for folder in self.places.documents.iter().flat_map(|documents| folders(documents)) {
            if is_match(&folder) {
                add(What::Work, folder);
            }
        }
        // A shortcut may be in a folder that goes as a whole.
        let all: Vec<_> = items.iter().map(|item| item.path.clone()).collect();
        items.retain(|item| {
            !all.iter().any(|other| *other != item.path && is_within(&item.path, other))
        });
        items.sort_by(|a, b| (a.what, &a.path).cmp(&(b.what, &b.path)));
        items
    }

    /// A shortcut that leads to an existing program in this folder.
    fn started_from(&self, folder: &Path) -> Option<String> {
        let start = format!("{}\\", lower(folder));
        let is_live = |text: &str| {
            text.match_indices(&start).any(|(at, _)| {
                let path = &text[at..];
                path.find(".exe").is_some_and(|end| Path::new(&path[..end + 4]).is_file())
            })
        };
        self.shortcuts.iter().find(|(_, text)| is_live(text)).map(|(file, _)| stem(file))
    }

    /// Something installed that may use a folder with this name.
    fn user_of(&self, key: &str, ignore: &dyn Fn(&Installed) -> bool) -> Option<&Installed> {
        self.installed.iter().find(|sign| {
            sign.keys.iter().chain(&sign.publisher).any(|other| similar(key, other))
                && !ignore(sign)
        })
    }

    fn leftovers(&self) -> Vec<Group> {
        let mut taken = HashSet::new();
        let mut groups = Vec::new();
        for app in &self.lost {
            let mut items = self.files_of(app, &|_| false);
            items.retain(|item| item.keep.is_none() && taken.insert(lower(&item.path)));
            if !items.is_empty() {
                // After an update the program may be next to where it was.
                let is_there =
                    items.iter().any(|item| has_program_of(&item.path, &app.programs, 4));
                let named_alike =
                    items.iter().find_map(|item| self.other_inside(&item.path, &|_| false));
                let (state, reason) = if is_there {
                    (State::Unknown, "Still contains its program, which may work".to_owned())
                } else if let Some(other) = named_alike {
                    (State::Unknown, format!("Still contains a folder that is named like {other}"))
                } else {
                    (State::Gone, app.reason.clone())
                };
                groups.push(Group {
                    state,
                    name: one_line(&app.name),
                    reason: one_line(&reason),
                    record: None,
                    items,
                });
            }
        }
        let mut unknown: BTreeMap<String, Group> = BTreeMap::new();
        for folder in self.folders.iter().filter(|folder| folder.what == What::Data) {
            let is_used = |key: &str| self.user_of(key, &|_| false).is_some();
            let is_taken = |path: &Path| taken.contains(&lower(path));
            if is_taken(&folder.path)
                || !gate::may_recycle(&folder.path)
                || is_used(&folder.key)
                || folder.below.iter().any(|(path, key)| is_taken(path) || is_used(key))
            {
                continue;
            }
            let Some(item) = item(What::Data, folder.path.clone()) else { continue };
            if self.started_from(&item.path).is_some()
                || self.other_inside(&item.path, &|_| false).is_some()
            {
                continue;
            }
            unknown
                .entry(folder.key.clone())
                .or_insert_with(|| Group {
                    state: State::Unknown,
                    name: one_line(&file_name(&item.path)),
                    reason: "Nothing with this name is installed".to_owned(),
                    record: None,
                    items: Vec::new(),
                })
                .items
                .push(item);
        }
        groups.extend(unknown.into_values());
        groups
    }
}

/// Whether this is exactly the name of the app or of its program.
fn is_named_after(key: &str, app: &Wanted) -> bool {
    key == name_key(&app.name) || app.programs.iter().any(|program| key == name_key(program))
}

/// What a record says about the names of an app.
fn wanted(record: &Record) -> Wanted {
    let mut keys = vec![name_key(&record.name)];
    let mut programs = Vec::new();
    if let Some(icon) = icon_program(record) {
        programs.push(stem(&icon).to_lowercase());
    }
    programs.retain(|program| !is_generic(program));
    keys.extend(programs.iter().map(|program| name_key(program)));
    if let Some(folder) = app_folder(record) {
        // Some apps are in a folder that is named after their publisher.
        let key = folder_key(&folder);
        let publisher = record.contents.text("Publisher").map(|name| publisher_key(&name));
        if publisher.as_ref() != Some(&key) && keys.iter().any(|name| similar(name, &key)) {
            keys.push(key);
        }
    }
    keys.retain(|key| !is_generic(key) && !is_shared(key));
    Wanted { name: record.name.clone(), reason: record.reason.clone(), keys, programs }
}

/// The program that the icon in the list of apps comes from.
fn icon_program(record: &Record) -> Option<PathBuf> {
    let icon = record.contents.text("DisplayIcon")?;
    let file = match icon.rsplit_once(',') {
        Some((file, number)) if number.trim().parse::<i32>().is_ok() => file,
        _ => &icon,
    };
    let file = PathBuf::from(program::expand(file.trim().trim_matches('"')));
    let is_program = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    (is_program && file.is_absolute() && !program::is_in_windows(&file)).then_some(file)
}

/// Two sources may know the same app.
fn add_lost(lost: &mut BTreeMap<String, Wanted>, app: Wanted) {
    match lost.entry(name_key(&app.name)) {
        Entry::Vacant(entry) => {
            entry.insert(app);
        }
        Entry::Occupied(mut entry) => {
            entry.get_mut().keys.extend(app.keys);
            entry.get_mut().programs.extend(app.programs);
        }
    }
}

/// Where the app is, or was. If it is there, without links and short names.
pub fn app_folder(record: &Record) -> Option<PathBuf> {
    let folder = recorded_folder(record)?;
    let folder: PathBuf = Path::new(&*format::path(&folder)).components().collect();
    Some(real(&folder).unwrap_or(folder))
}

/// Whether any part of the path is a link. Another user may have made it to lead astray.
fn is_behind_link(path: &Path) -> bool {
    path.ancestors().any(|part| part.symlink_metadata().is_ok_and(|entry| entry.is_symlink()))
}

/// Many records do not say where the app is, so that of its programs counts.
fn recorded_folder(record: &Record) -> Option<PathBuf> {
    let text = record.contents.text("InstallLocation").unwrap_or_default();
    let text = program::expand(text.trim().trim_matches('"').trim());
    if !text.is_empty() {
        let folder: PathBuf = Path::new(&text).components().collect();
        return folder.is_absolute().then_some(folder);
    }
    let uninstaller = record
        .contents
        .text("UninstallString")
        .filter(|line| !line.to_ascii_lowercase().contains("msiexec"))
        .and_then(|line| program::split(&line))
        .map(|(program, _)| program)
        .filter(|program| program.is_absolute() && !program::is_in_windows(program));
    let program = icon_program(record).or(uninstaller)?;
    let mut folder = program.parent()?;
    // `C:\App\bin\app.exe`
    while ["bin", "app", "application", "uninstall", "x64", "win64", "resources"]
        .contains(&file_name(folder).to_lowercase().as_str())
    {
        folder = folder.parent()?;
    }
    let is_kept_apart = lower(folder).contains("package cache")
        || lower(folder).contains("installshield installation information");
    (!is_kept_apart).then(|| folder.components().collect())
}

/// An app that Windows remembers although its program is missing.
fn from_history(entry: &Record, places: &Places) -> Option<Wanted> {
    if entry.section != Section::History {
        return None;
    }
    let value = entry.contents.values.first()?;
    let path = value
        .name
        .strip_suffix(".FriendlyAppName")
        .or_else(|| value.name.strip_suffix(".ApplicationCompany"))
        .unwrap_or(&value.name);
    let program = Path::new(path);
    // Elsewhere there are downloads and programs that the user is building.
    let is_usual = places.programs.iter().chain(&places.data).any(|root| is_within(program, root));
    let text = lower(program);
    let is_passing = [r"\temp\", r"\go-build", r"\pending\", r"\package cache\", r"\windowsapps\"]
        .iter()
        .any(|part| text.contains(part));
    let stem = stem(program).to_lowercase();
    let is_installer = ["setup", "install", "unins", "update"].iter().any(|w| stem.contains(w));
    if !is_usual || is_passing || is_installer {
        return None;
    }
    let shown = value
        .name
        .ends_with(".FriendlyAppName")
        .then(|| value.as_text())
        .flatten()
        .filter(|name| !name.to_lowercase().ends_with(".exe") && !name.trim().is_empty());
    let name = shown.unwrap_or_else(|| self::stem(program));
    if is_generic(&stem) && is_generic(&name_key(&name)) {
        return None;
    }
    let mut keys = vec![name_key(&name), name_key(&stem)];
    keys.retain(|key| !is_generic(key) && !is_shared(key));
    let programs = if is_generic(&stem) { Vec::new() } else { vec![stem] };
    Some(Wanted {
        name: name.trim().to_owned(),
        reason: format!("{path} is missing"),
        keys,
        programs,
    })
}

/// Programs that are not in the list of installed apps.
fn other_programs(registry: &Registry, places: &Places) -> Vec<Installed> {
    let sign = |name: String, folder: Option<PathBuf>| {
        let keys = vec![name_key(&name)];
        Installed { name, keys, publisher: None, folder, place: None }
    };
    let mut signs = Vec::new();
    let candidates: Vec<PathBuf> = places
        .programs
        .iter()
        .flat_map(|root| folders(root))
        .flat_map(|folder| folders(&folder).into_iter().chain([folder]))
        .collect();
    let with_programs: Vec<PathBuf> =
        candidates.into_par_iter().filter(|folder| contains_program(folder, 3)).collect();
    signs.extend(with_programs.into_iter().map(|path| sign(file_name(&path), Some(path))));
    for folder in &places.search_path {
        for file in files(folder) {
            let extension = file.extension().unwrap_or_default().to_ascii_lowercase();
            if ["exe", "cmd", "bat"].iter().any(|known| extension == *known) {
                signs.push(sign(stem(&file), Some(file)));
            }
        }
    }
    const NAMES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
    for root in [Root::Machine, Root::User] {
        let names = registry.root(root).open(NAMES).and_then(|key| key.subkeys());
        for name in names.unwrap_or_default() {
            let path = registry.root(root).open(&format!(r"{NAMES}\{name}"));
            let path = path
                .and_then(|key| key.values())
                .ok()
                .and_then(|values| values.iter().find(|value| value.name.is_empty())?.as_text());
            let path = path.map(|path| program::expand(path.trim().trim_matches('"')));
            if let Some(path) = path.map(PathBuf::from).filter(|path| path.exists()) {
                signs.push(sign(stem(Path::new(&name)), Some(path)));
            }
        }
    }
    // `SpotifyAB.SpotifyMusic_1.2.3.4_x64__zpdnekdrzrea0`
    const STORE: &str = r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let store = registry.user.open(STORE).and_then(|key| key.subkeys()).unwrap_or_default();
    for package in store {
        let name = package.split('_').next().unwrap_or_default();
        let keys = [name, name.rsplit('.').next().unwrap_or_default()].map(name_key).to_vec();
        signs.push(Installed {
            name: name.to_owned(),
            keys,
            publisher: None,
            folder: None,
            place: None,
        });
    }
    for sign in &mut signs {
        sign.keys.retain(|key| !key.is_empty());
    }
    signs
}

/// A name without version, spaces, punctuation and case.
fn name_key(name: &str) -> String {
    const NOISE: [&str; 8] =
        ["x64", "x86", "64bit", "32bit", "win64", "win32", "version", "edition"];
    let mut plain = String::new();
    let mut depth = 0;
    for char in name.chars() {
        match char {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ if depth <= 0 => plain.push(char),
            _ => {}
        }
    }
    let is_version = |word: &str| {
        let word = word.strip_prefix(['v', 'V']).unwrap_or(word);
        word.contains('.') && word.starts_with(|c: char| c.is_ascii_digit())
    };
    let words = plain.split_whitespace().filter(|word| !is_version(word)).map(|word| {
        word.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
    });
    words.filter(|word| !NOISE.contains(&word.as_str())).collect()
}

/// The same for the name of a folder.
fn folder_key(path: &Path) -> String {
    let name = file_name(path);
    let name = ["-desktop-updater", "-updater", "-nodejs"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(&name);
    name_key(name)
}

fn publisher_key(name: &str) -> String {
    const LEGAL: [&str; 14] = [
        "inc",
        "llc",
        "ltd",
        "gmbh",
        "corp",
        "corporation",
        "co",
        "company",
        "sa",
        "ab",
        "bv",
        "sro",
        "limited",
        "incorporated",
    ];
    let words = name.split([' ', ',']).map(name_key);
    words.filter(|word| !LEGAL.contains(&word.as_str())).collect()
}

/// Whether two names may mean the same program. Rather too often than too rarely.
fn similar(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    a == b && !a.is_empty()
        || short.chars().count() >= 4 && long.starts_with(short)
        || short.chars().count() >= 5 && long.contains(short)
}

/// Names that say nothing about the app.
fn is_generic(key: &str) -> bool {
    const GENERIC: [&str; 34] = [
        "app",
        "application",
        "api",
        "bin",
        "client",
        "server",
        "service",
        "helper",
        "launcher",
        "main",
        "game",
        "test",
        "setup",
        "install",
        "installer",
        "uninstall",
        "uninstaller",
        "update",
        "updater",
        "java",
        "javaw",
        "python",
        "pythonw",
        "node",
        "electron",
        "chrome",
        "run",
        "start",
        "gui",
        "tool",
        "tools",
        "maintenancetool",
        "crashreporter",
        "program",
    ];
    key.chars().count() < 3 || GENERIC.contains(&key) || key.starts_with("unins")
}

/// Folders that belong to Windows or to many programs at once.
fn is_shared(key: &str) -> bool {
    const SHARED: [&str; 67] = [
        "applicationdata",
        "apps",
        "assembly",
        "backup",
        "bin",
        "boostinterprocess",
        "cache",
        "cef",
        "clr",
        "comms",
        "commonfiles",
        "config",
        "connecteddevicesplatform",
        "crashdumps",
        "crashreportclient",
        "d3dscache",
        "data",
        "dbg",
        "desktop",
        "diagnostics",
        "documents",
        "elevateddiagnostics",
        "flexnet",
        "fontconfig",
        "gnupg",
        "grf",
        "gtk20",
        "gtk30",
        "history",
        "identities",
        "identitynexusintegration",
        "identityservice",
        "intel",
        "isolatedstorage",
        "java",
        "licensecb",
        "local",
        "logs",
        "microsoft",
        "microsoftcorporation",
        "mygames",
        "pace",
        "packagecache",
        "packagemanagement",
        "packages",
        "peerdistrepub",
        "placeholdertilelogofolder",
        "programs",
        "publishers",
        "python",
        "setup",
        "shared",
        "sentry",
        "servicehub",
        "softwaredistribution",
        "speech",
        "squirreltemp",
        "ssh",
        "startmenu",
        "state",
        "temp",
        "templates",
        "temporaryinternetfiles",
        "toastnotificationmanagercompat",
        "usoprivate",
        "usoshared",
        "virtualstore",
    ];
    key.chars().count() < 2
        || SHARED.contains(&key)
        || ["windows", "microsoft", "regid", "aws", "kube"].iter().any(|own| key.starts_with(own))
}

fn item(what: What, path: PathBuf) -> Option<Item> {
    let metadata = path.symlink_metadata().ok()?;
    (!metadata.is_symlink()).then(|| Item {
        what,
        path,
        created: metadata.creation_time(),
        size: Size::default(),
        restricted: false,
        keep: None,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Other,
    Log,
    Cache,
}

impl Kind {
    /// What a file or folder with this name holds; everything below a cache is cache.
    fn below(self, path: &Path) -> Kind {
        if self != Kind::Other {
            return self;
        }
        match file_name(path).to_lowercase() {
            name if name.contains("cache") || name == "crashpad" => Kind::Cache,
            name if name == "log" || name == "logs" || name.ends_with(".log") => Kind::Log,
            _ => Kind::Other,
        }
    }
}

fn measure(path: &Path) -> Size {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => measure_folder(path, Kind::Other),
        Ok(metadata) => measure_file(path, &metadata, Kind::Other),
        Err(_) => Size::default(),
    }
}

fn measure_file(path: &Path, metadata: &fs::Metadata, kind: Kind) -> Size {
    let bytes = metadata.file_size();
    let kind = kind.below(path);
    Size {
        files: 1,
        bytes,
        logs: if kind == Kind::Log { bytes } else { 0 },
        caches: if kind == Kind::Cache { bytes } else { 0 },
        newest: metadata.last_write_time(),
        has_programs: path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")),
    }
}

fn measure_folder(folder: &Path, kind: Kind) -> Size {
    let mut size = Size::default();
    let mut below = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(metadata) = entry.metadata() else { continue };
        if metadata.is_dir() {
            below.push(entry.path());
        } else if !metadata.is_symlink() {
            size = size.and(measure_file(&entry.path(), &metadata, kind));
        }
    }
    let below = below.par_iter().map(|path| measure_folder(path, kind.below(path)));
    size.and(below.reduce(Size::default, Size::and))
}

impl Size {
    fn and(self, other: Size) -> Size {
        Size {
            files: self.files + other.files,
            bytes: self.bytes + other.bytes,
            logs: self.logs + other.logs,
            caches: self.caches + other.caches,
            newest: self.newest.max(other.newest),
            has_programs: self.has_programs || other.has_programs,
        }
    }

    /// Date of the newest file.
    pub fn date(&self) -> String {
        if self.files == 0 {
            return "empty".to_owned();
        }
        api::date(self.newest)
    }
}

/// Whether one of these programs is in the folder. Without names, any program counts.
fn has_program_of(folder: &Path, names: &[String], depth: usize) -> bool {
    let is_wanted = |file: &PathBuf| {
        file.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            && (names.is_empty() || names.contains(&stem(file).to_lowercase()))
    };
    files(folder).iter().any(is_wanted)
        || depth > 0 && folders(folder).iter().any(|below| has_program_of(below, names, depth - 1))
}

fn contains_program(folder: &Path, depth: usize) -> bool {
    files(folder).iter().any(|file| {
        file.extension().is_some_and(|e| ["exe", "dll"].iter().any(|k| e.eq_ignore_ascii_case(k)))
    }) || depth > 0 && folders(folder).iter().any(|below| contains_program(below, depth - 1))
}

/// Folders directly below, without links.
fn folders(path: &Path) -> Vec<PathBuf> {
    entries(path, fs::FileType::is_dir)
}

fn files(path: &Path) -> Vec<PathBuf> {
    entries(path, fs::FileType::is_file)
}

fn entries(path: &Path, wanted: fn(&fs::FileType) -> bool) -> Vec<PathBuf> {
    let list = |path| -> io::Result<Vec<PathBuf>> {
        Ok(fs::read_dir(path)?
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| wanted(&kind)))
            .map(|entry| entry.path())
            .collect())
    };
    list(path).unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn lower(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Whether `path` is `folder` or below it. Windows ignores case.
pub fn is_within(path: &Path, folder: &Path) -> bool {
    Path::new(&lower(path)).starts_with(lower(folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_compared_without_version_and_punctuation() {
        for (name, key) in [
            ("7-Zip 24.09 (x64 edition)", "7zip"),
            ("Notepad++ (64-bit x64)", "notepad"),
            ("Guild Wars 2", "guildwars2"),
            ("Altair GraphQL Client 8.2.2", "altairgraphqlclient"),
            ("Ведьмак v1.2", "ведьмак"),
            ("(only)", ""),
        ] {
            assert_eq!(name_key(name), key);
        }
        assert_eq!(folder_key(Path::new(r"C:\x\obsidian-updater")), "obsidian");
        assert_eq!(publisher_key("Universal Audio, Inc."), "universalaudio");
    }

    #[test]
    fn similar_names_are_found_in_both_directions() {
        for (a, b) in [("uv", "uv"), ("code", "codeinsiders"), ("mybandicam", "bandicam")] {
            assert!(similar(a, b) && similar(b, a), "{a} {b}");
        }
        for (a, b) in [("", ""), ("go", "godot"), ("vlc", "vlcx"), ("helium", "chrome")] {
            assert!(!similar(a, b) && !similar(b, a), "{a} {b}");
        }
    }
}
