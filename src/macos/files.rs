//! Files of apps in the user's `Library`: those of installed apps, and those that removed
//! apps left behind.
//!
//! Nothing says which app a folder there belongs to except its name, so names are all
//! this can go by. What could belong to several apps stays.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use rayon::prelude::*;

use super::{
    api,
    apps::{self, plain_name, vendor, App, Identity, Known, Places, Size},
    gate::{is_of_apple, is_of_macos, may_trash},
    in_use::InUse,
};
use crate::{format::one_line, rules::DAY};

/// Files that were changed within this time are in use by something, even if no app that
/// they could belong to is found.
const RECENT_DAYS: u64 = 14;

/// What to look for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// Files of the apps at these paths, and the apps themselves.
    Apps(Vec<PathBuf>),
    /// Files of apps that are gone.
    Leftovers,
}

/// In display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum State {
    Installed,
    Gone,
    Unknown,
}

impl State {
    pub fn title(self) -> &'static str {
        match self {
            State::Installed => "Installed",
            State::Gone => "Apps that are gone",
            State::Unknown => "Maybe of apps that are gone",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            State::Installed => "The app and its files",
            State::Gone => "No app, command or background job of this vendor is on this Mac",
            State::Unknown => "It is not certain which app they belong to, or that it is gone",
        }
    }
}

/// An app with its files.
#[derive(Debug, Clone)]
pub struct Group {
    pub name: String,
    pub state: State,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    App,
    Data,
    Settings,
    Cache,
    Logs,
    BackgroundJob,
}

impl What {
    pub fn title(self) -> &'static str {
        match self {
            What::App => "The app itself",
            What::Data => "Data",
            What::Settings => "Settings",
            What::Cache => "Cache",
            What::Logs => "Logs",
            What::BackgroundJob => "Background job",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub path: PathBuf,
    pub what: What,
    pub size: Size,
    /// Disk and number of the file, which tell a replaced one apart.
    pub(super) identity: (u64, u64),
    /// Why it has to stay, if so.
    pub keep: Option<String>,
}

/// Something in `Library` that may belong to an app.
struct Candidate {
    path: PathBuf,
    what: What,
    /// Like `com.vendor.app`, if the name has this form.
    id: Option<String>,
    /// The name in all forms to compare with those of apps.
    names: Vec<String>,
    /// Several apps of a vendor can share it.
    is_shared: bool,
}

/// Finds files of `subject`, biggest groups first.
pub fn find(places: &Places, subject: &Subject, in_use: &InUse) -> Vec<Group> {
    let apps = apps::find(places);
    let known = Known::new(places, &apps);
    let candidates = candidates(&places.library, &known);
    let mut groups = match subject {
        Subject::Apps(paths) => of_apps(paths, &apps, &known, candidates, in_use),
        Subject::Leftovers => leftovers(candidates, &known, in_use),
    };
    groups.sort_by_key(|group| {
        let bytes: u64 = group.items.iter().map(|item| item.size.bytes).sum();
        (group.state, std::cmp::Reverse(bytes), group.name.clone())
    });
    groups
}

fn of_apps(
    paths: &[PathBuf],
    apps: &[App],
    known: &Known,
    candidates: Vec<Candidate>,
    in_use: &InUse,
) -> Vec<Group> {
    let mut found: HashMap<&Path, Vec<Candidate>> = HashMap::new();
    for candidate in candidates {
        if let Some(app) = owner(&candidate, apps) {
            if paths.contains(&app.path) {
                found.entry(&app.path).or_default().push(candidate);
            }
        }
    }
    let wanted = apps.iter().filter(|app| paths.contains(&app.path));
    wanted
        .map(|app| {
            let is_running = in_use.is_used(&app.path);
            let others: Vec<(&str, &Identity)> = apps
                .iter()
                .filter(|other| other.path != app.path)
                .map(|other| (other.name.as_str(), &other.identity))
                .chain(known.elsewhere.iter().map(|(name, identity)| (name.as_str(), identity)))
                .collect();
            let why_stays = |candidate: &Candidate| {
                if is_running {
                    return Some("the app is running, quit it first".to_owned());
                }
                let user = others.iter().find(|(_, other)| shares(candidate, &app.identity, other));
                user.map(|(name, _)| format!("{name} may use it too"))
            };
            let itself = Candidate {
                path: app.path.clone(),
                what: What::App,
                id: None,
                names: Vec::new(),
                is_shared: false,
            };
            let mut items: Vec<Item> = [itself]
                .into_iter()
                .chain(found.remove(app.path.as_path()).unwrap_or_default())
                .filter_map(|candidate| {
                    let keep = why_stays(&candidate);
                    item(candidate, keep, in_use)
                })
                .collect();
            items.sort_by(|a, b| (a.what, &a.path).cmp(&(b.what, &b.path)));
            Group { name: app.name.clone(), state: State::Installed, items }
        })
        .collect()
}

/// The app that a file belongs to. The longest identifier wins, so that the files of
/// `com.vendor.app.beta` do not count as those of `com.vendor.app`.
fn owner<'a>(candidate: &Candidate, apps: &'a [App]) -> Option<&'a App> {
    if let Some(id) = &candidate.id {
        let fits = |app: &App| {
            app.identity.ids.iter().filter(|own| is_part(id, own)).map(String::len).max()
        };
        let best = apps.iter().filter_map(|app| Some((fits(app)?, app)));
        if let Some((_, app)) = best.max_by_key(|(length, _)| *length) {
            return Some(app);
        }
    }
    apps.iter().find(|app| candidate.names.iter().any(|name| app.identity.names.contains(name)))
}

/// Whether another app may need the files of `app`.
fn shares(candidate: &Candidate, app: &Identity, other: &Identity) -> bool {
    let vendors =
        |app: &Identity| -> Vec<String> { app.ids.iter().filter_map(|id| vendor(id)).collect() };
    let same_name = candidate.names.iter().any(|name| other.names.contains(name));
    let same_id = candidate.id.as_ref().is_some_and(|id| other.ids.contains(id));
    let same_vendor = || {
        let own = vendors(app);
        vendors(other).iter().any(|vendor| own.contains(vendor))
    };
    same_name || same_id || candidate.is_shared && same_vendor()
}

/// Whether an identifier is `own` or something below it, such as a helper.
fn is_part(id: &str, own: &str) -> bool {
    id.strip_prefix(own).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn leftovers(candidates: Vec<Candidate>, known: &Known, in_use: &InUse) -> Vec<Group> {
    // Ordered, so that `com.vendor.app` comes before `com.vendor.app.helper`.
    let mut gone: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
    let mut named = Vec::new();
    let mut with_id: Vec<(String, Candidate)> = Vec::new();
    for mut candidate in candidates {
        match candidate.id.take() {
            Some(id) if known.may_need(&id) => {}
            Some(id) => with_id.push((id, candidate)),
            None => named.push(candidate),
        }
    }
    with_id.sort_by(|a, b| a.0.cmp(&b.0));
    for (id, candidate) in with_id {
        let app = gone.keys().find(|app| is_part(&id, app)).cloned();
        gone.entry(app.unwrap_or(id)).or_default().push(candidate);
    }
    let mut unknown = Vec::new();
    for candidate in named {
        if candidate.names.iter().any(|name| known.names.contains(name)) {
            continue;
        }
        let is_named_so = |id: &&String| {
            id.split('.').skip(1).any(|part| candidate.names.contains(&plain_name(part)))
        };
        let mut apps = gone.keys().filter(is_named_so);
        match (apps.next().cloned(), apps.next()) {
            (Some(app), None) => gone.entry(app).or_default().push(candidate),
            _ if is_app_data(&candidate) => unknown.push(candidate),
            _ => {}
        }
    }
    // Without Spotlight the app may be in a folder that nobody looked at.
    let state = if known.is_partial { State::Unknown } else { State::Gone };
    let gone = gone.into_iter().map(|(id, files)| (id, state, files));
    let unknown = unknown
        .into_iter()
        .map(|candidate| (file_name(&candidate.path), State::Unknown, vec![candidate]));
    let groups: Vec<_> = gone.chain(unknown).collect();
    let recent = api::now().saturating_sub(RECENT_DAYS * DAY);
    groups
        .into_par_iter()
        .filter_map(|(name, state, files)| {
            let mut items: Vec<Item> =
                files.into_iter().filter_map(|candidate| item(candidate, None, in_use)).collect();
            // One sign of life counts for all: the app may be somewhere else.
            let is_alive =
                items.iter().any(|item| item.size.newest >= recent || in_use.is_used(&item.path));
            items.sort_by(|a, b| (a.what, &a.path).cmp(&(b.what, &b.path)));
            (!items.is_empty() && !is_alive).then(|| Group { name: one_line(&name), state, items })
        })
        .collect()
}

/// Whether a folder has what apps made with web technology or browsers keep there. macOS
/// and command line tools have folders without identifiers too, but not like this.
fn is_app_data(candidate: &Candidate) -> bool {
    candidate.what == What::Data
        && ["Local Storage", "Local State", "Code Cache", "GPUCache"]
            .iter()
            .any(|name| candidate.path.join(name).exists())
}

fn item(candidate: Candidate, keep: Option<String>, in_use: &InUse) -> Option<Item> {
    let Candidate { path, what, .. } = candidate;
    let metadata = fs::symlink_metadata(&path).ok()?;
    if metadata.is_symlink() {
        return None;
    }
    let size = Size::of(&path);
    let keep = keep.or_else(|| {
        if !may_trash(&path) {
            Some("protected".to_owned())
        } else if size.is_partial {
            Some("macOS denies access to a part of it".to_owned())
        } else if in_use.is_used(&path) {
            Some("used by a running program".to_owned())
        } else {
            None
        }
    });
    Some(Item { identity: (metadata.dev(), metadata.ino()), path, what, size, keep })
}

/// Everything in the folders where apps keep files, except what belongs to Apple.
fn candidates(library: &Path, known: &Known) -> Vec<Candidate> {
    const FOLDERS: &[(&str, What)] = &[
        ("Application Support", What::Data),
        ("Containers", What::Data),
        ("Group Containers", What::Data),
        ("Application Scripts", What::Data),
        ("WebKit", What::Data),
        ("Preferences", What::Settings),
        ("Preferences/ByHost", What::Settings),
        ("Saved Application State", What::Settings),
        ("Caches", What::Cache),
        ("HTTPStorages", What::Cache),
        ("Cookies", What::Cache),
        ("Logs", What::Logs),
        ("LaunchAgents", What::BackgroundJob),
    ];
    let vendors: Vec<&str> = known.vendors.iter().filter_map(|id| id.split('.').nth(1)).collect();
    let mut candidates = Vec::new();
    for (folder, what) in FOLDERS {
        for item in fs::read_dir(library.join(folder)).into_iter().flatten().flatten() {
            let Some(candidate) = candidate(&item.path(), folder, *what) else { continue };
            // `Google/Chrome`: only what is inside belongs to one app.
            let is_vendor = candidate.id.is_none()
                && ["Application Support", "Caches", "Logs"].contains(folder)
                && item.file_type().is_ok_and(|kind| kind.is_dir())
                && candidate
                    .names
                    .iter()
                    .any(|name| vendors.contains(&name.as_str()) && !known.names.contains(name));
            if !is_vendor {
                candidates.push(candidate);
                continue;
            }
            for inner in fs::read_dir(item.path()).into_iter().flatten().flatten() {
                let Some(mut inner) = self::candidate(&inner.path(), folder, *what) else {
                    continue;
                };
                // Chrome calls itself `Google Chrome`.
                let with_vendor: Vec<String> =
                    inner.names.iter().map(|name| candidate.names[0].clone() + name).collect();
                inner.names.extend(with_vendor);
                candidates.push(inner);
            }
        }
    }
    candidates
}

fn candidate(path: &Path, folder: &str, what: What) -> Option<Candidate> {
    let name = file_name(path);
    if name.starts_with('.') {
        return None;
    }
    // Settings can be shared by a group too.
    let id = without_team(&name);
    let is_shared = folder == "Group Containers" || id != name;
    let id = [".plist", ".savedState", ".binarycookies"]
        .iter()
        .find_map(|end| id.strip_suffix(end))
        .unwrap_or(id);
    // `com.vendor.app.<number of this Mac>`
    let id = if folder == "Preferences/ByHost" { id.rsplit_once('.')?.0 } else { id };
    let id = id.to_lowercase();
    if is_of_system(&id) {
        return None;
    }
    // Only a folder can be told to be of an app by a plain name.
    let is_folder = path.is_dir();
    let has_id = is_identifier(&id);
    if !has_id && !is_folder {
        return None;
    }
    let mut names = Vec::new();
    if !has_id && !is_shared {
        let plain = plain_name(&name);
        // `IntelliJIdea2025.2` is a folder of IntelliJ IDEA.
        let without_version = plain.trim_end_matches(|char: char| char.is_ascii_digit());
        if without_version.chars().count() >= 3 && without_version != plain {
            names.push(without_version.to_owned());
        }
        names.insert(0, plain);
    }
    Some(Candidate { path: path.to_owned(), what, id: has_id.then_some(id), names, is_shared })
}

/// `group.com.vendor.app` and `AB12CD34EF.com.vendor.app` as `com.vendor.app`.
fn without_team(name: &str) -> &str {
    let is_team = |part: &str| {
        part.len() == 10 && part.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    let mut rest = name;
    while let Some((first, after)) = rest.split_once('.') {
        if !is_team(first) && !matches!(first, "group" | "groups") {
            break;
        }
        rest = after;
    }
    rest
}

/// `com.vendor.app`, which is what makes a name proof of an app. The first part has to be
/// a domain that vendors use: `main.kts.compiled` is no app.
fn is_identifier(id: &str) -> bool {
    const DOMAINS: &[&str] = &[
        "agency", "app", "biz", "cloud", "com", "company", "design", "dev", "digital", "edu",
        "games", "gov", "info", "int", "mil", "mobi", "name", "net", "online", "org", "pro",
        "site", "software", "studio", "systems", "tech", "tools", "xyz",
    ];
    let parts: Vec<&str> = id.split('.').collect();
    // Countries have two letters.
    let is_country = parts[0].len() == 2 && parts[0].bytes().all(|b| b.is_ascii_alphabetic());
    parts.len() >= 3
        && (is_country || DOMAINS.contains(&parts[0]))
        && parts.iter().all(|part| !part.is_empty())
}

/// Parts of macOS, including those that Apple bought or took over.
fn is_of_system(id: &str) -> bool {
    is_of_apple(id)
        || is_of_macos(id)
        || ["is.workflow.", "org.cups.", "org.webkit."].iter().any(|start| id.starts_with(start))
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_spotlight_no_app_is_certainly_gone() {
        let folder = tempfile::tempdir().unwrap();
        let old = std::fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH);
        fs::File::open(folder.path()).unwrap().set_times(old).unwrap();
        for (is_partial, state) in [(false, State::Gone), (true, State::Unknown)] {
            let candidate = Candidate {
                path: folder.path().to_owned(),
                what: What::Cache,
                id: Some("com.gone.app".into()),
                names: Vec::new(),
                is_shared: false,
            };
            let known = Known { is_partial, ..Known::default() };
            let in_use = InUse::from_paths(["/x".into()].into_iter());
            assert_eq!(leftovers(vec![candidate], &known, &in_use)[0].state, state);
        }
    }

    #[test]
    fn apps_elsewhere_share_files_too() {
        let identity = |id: &str| Identity { ids: [id.to_owned()].into(), ..Identity::default() };
        let path = Path::new("/nowhere/AB12CD34EF.com.vendor.shared");
        let shared = candidate(path, "Group Containers", What::Data).unwrap();
        let own = identity("com.vendor.word");
        assert!(shares(&shared, &own, &identity("com.vendor.excel")));
        assert!(!shares(&shared, &own, &identity("com.other.app")));
    }

    #[test]
    fn identifiers_are_told_from_other_names() {
        for id in ["com.vendor.app", "de.vendor.my-app.helper", "io.github.someone.tool"] {
            assert!(is_identifier(id), "{id}");
        }
        for name in [
            "Google",
            "default.store-shm",
            "com.app",
            "a..b.c",
            "2.10.5",
            "main.kts.compiled.cache",
        ] {
            assert!(!is_identifier(name), "{name}");
        }
        assert!(is_part("com.vendor.app.helper", "com.vendor.app"));
        assert!(!is_part("com.vendor.app2", "com.vendor.app"));
    }

    #[test]
    fn shared_folders_are_named_after_a_team_or_group() {
        assert_eq!(without_team("group.com.vendor.app"), "com.vendor.app");
        assert_eq!(without_team("4FG648TM2A.group.com.vendor.app"), "com.vendor.app");
        assert_eq!(without_team("com.vendor.app"), "com.vendor.app");
    }

    #[test]
    fn what_belongs_to_macos_is_no_candidate() {
        for (name, folder) in [
            ("com.apple.dock.plist", "Preferences"),
            ("group.com.apple.notes", "Group Containers"),
            ("243LU875E5.groups.com.apple.podcasts", "Group Containers"),
            ("group.is.workflow.my.app", "Group Containers"),
            ("org.cups.PrintingPrefs.plist", "Preferences"),
            ("loginwindow.plist", "Preferences"),
            ("AddressBook", "Application Support"),
            (".GlobalPreferences.plist", "Preferences"),
        ] {
            let path = Path::new("/nowhere").join(name);
            assert!(candidate(&path, folder, What::Data).is_none(), "{name}");
        }
        let path = Path::new("/nowhere/group.com.Vendor.App.plist");
        let found = candidate(path, "Preferences", What::Settings).unwrap();
        assert_eq!((found.id.as_deref(), found.is_shared), (Some("com.vendor.app"), true));
        let path = Path::new("/nowhere/com.App.Mac.1A2B.plist");
        let found = candidate(path, "Preferences/ByHost", What::Settings).unwrap();
        assert_eq!(found.id.as_deref(), Some("com.app.mac"));
    }
}
