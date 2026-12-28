//! Apps on this Mac: where they are, what they call themselves and when they were used.

use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use plist::{Dictionary, Value};
use rayon::prelude::*;

use super::{api, disk, gate::is_of_apple};
use crate::{format::one_line, rules::DAY, scan::Stamp};

/// How long nobody has to open an app before it counts as unused.
const UNUSED_DAYS: u64 = 180;

/// Where apps and everything about them is. Tests use folders of their own.
#[derive(Debug, Clone)]
pub struct Places {
    /// Folders with apps.
    pub apps: Vec<PathBuf>,
    /// The folder of the user with the data of apps.
    pub library: PathBuf,
    /// Folders that say what is started in the background.
    pub agents: Vec<PathBuf>,
    /// Folders with commands.
    pub commands: Vec<PathBuf>,
    /// Folders with plug-ins and other parts that work without an app.
    pub plugins: Vec<PathBuf>,
    /// Whether to ask Spotlight for apps elsewhere and for when they were last used.
    pub spotlight: bool,
}

/// Below `Library`, that of the Mac or that of the user.
const PLUGINS: &[&str] = &[
    "Audio/Plug-Ins",
    "Extensions",
    "Input Methods",
    "Internet Plug-Ins",
    "PreferencePanes",
    "QuickLook",
    "Screen Savers",
    "Spotlight",
];

/// Where stores keep the games that they install, among the data of apps.
const GAMES: &[&str] =
    &["Application Support/Steam/steamapps/common", "Application Support/itch/apps"];

impl Places {
    pub fn of_this_mac() -> Places {
        let home = api::home().unwrap_or_default();
        let library = home.join("Library");
        let mut commands: Vec<PathBuf> =
            env::var_os("PATH").iter().flat_map(env::split_paths).collect();
        commands.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        commands.extend([".local/bin", ".cargo/bin", "go/bin"].map(|folder| home.join(folder)));
        Places {
            apps: vec!["/Applications".into(), home.join("Applications")],
            agents: vec![
                "/Library/LaunchAgents".into(),
                "/Library/LaunchDaemons".into(),
                "/Library/PrivilegedHelperTools".into(),
                library.join("LaunchAgents"),
            ],
            plugins: ["/Library".as_ref(), library.as_path()]
                .iter()
                .flat_map(|library| PLUGINS.iter().map(|folder| library.join(folder)))
                .collect(),
            library,
            commands,
            spotlight: true,
        }
    }
}

/// In display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AppState {
    Broken,
    Unused,
    Used,
    OfApple,
}

impl AppState {
    pub fn title(self) -> &'static str {
        match self {
            AppState::Broken => "Broken apps",
            AppState::Unused => "Not used for half a year",
            AppState::Used => "Other apps",
            AppState::OfApple => "Apps by Apple",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            AppState::Broken => "Parts are missing, so they cannot start",
            AppState::Unused => "Nobody opened them for a long time",
            AppState::Used => "Opened lately, or macOS does not know when",
            AppState::OfApple => "Remove these in the Finder if you do not need them",
        }
    }
}

#[derive(Debug, Clone)]
pub struct App {
    pub path: PathBuf,
    pub name: String,
    /// Such as `com.vendor.app`; empty if the app does not say.
    pub id: String,
    pub state: AppState,
    /// Why it has this state.
    pub reason: String,
    pub size: Size,
    pub(super) identity: Identity,
}

/// What an app goes by, to find its files. All in lower case.
#[derive(Debug, Clone, Default)]
pub struct Identity {
    /// Its own identifier and those of its helpers and extensions.
    pub ids: HashSet<String>,
    /// Without spaces and punctuation.
    pub names: HashSet<String>,
}

/// Every app in the usual folders, broken and unused ones first.
pub fn find(places: &Places) -> Vec<App> {
    let paths = bundles(places);
    let last_used = if places.spotlight { last_used(&paths) } else { Vec::new() };
    let mut apps: Vec<App> = paths
        .into_par_iter()
        .enumerate()
        .map(|(index, path)| app(path, last_used.get(index).copied().flatten()))
        .collect();
    apps.sort_by_cached_key(|app| (app.state, app.name.to_lowercase(), app.path.clone()));
    apps
}

/// The apps in the usual folders and one or two levels below.
fn bundles(places: &Places) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in &places.apps {
        collect(folder, 1, &is_bundle, &mut found);
    }
    found
}

/// Finds packages in a folder and up to so many levels below.
fn collect(
    folder: &Path,
    levels: usize,
    is_wanted: &impl Fn(&Path) -> bool,
    found: &mut Vec<PathBuf>,
) {
    for item in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = item.path();
        // Not links: Safari is one, for example.
        if !item.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        if is_wanted(&path) {
            found.push(path);
        } else if levels > 0 {
            collect(&path, levels - 1, is_wanted, found);
        }
    }
}

fn is_bundle(path: &Path) -> bool {
    path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("app"))
}

fn app(path: PathBuf, last_used: Option<u64>) -> App {
    let info = info(&path);
    let id = info.as_ref().and_then(|info| text(info, "CFBundleIdentifier")).unwrap_or_default();
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let (state, reason) = if is_of_apple(&id) {
        (AppState::OfApple, String::new())
    } else if let Some(why) = why_broken(&path, info.as_ref()) {
        (AppState::Broken, why)
    } else {
        match last_used {
            None => (AppState::Used, "last use unknown".to_owned()),
            Some(time) => {
                let is_long_ago = time < api::now().saturating_sub(UNUSED_DAYS * DAY);
                let state = if is_long_ago { AppState::Unused } else { AppState::Used };
                (state, format!("last used {}", api::date(time)))
            }
        }
    };
    App {
        name: one_line(&stem),
        identity: identity(&path, info.as_ref()),
        size: Size::of(&path),
        id,
        state,
        reason,
        path,
    }
}

/// The folder with `Info.plist`. Apps for the iPhone are wrapped in another one.
fn contents(app: &Path) -> PathBuf {
    let wrapped = app.join("WrappedBundle");
    if wrapped.exists() {
        wrapped
    } else {
        app.join("Contents")
    }
}

fn info(app: &Path) -> Option<Dictionary> {
    Value::from_file(contents(app).join("Info.plist")).ok()?.into_dictionary()
}

fn text(info: &Dictionary, key: &str) -> Option<String> {
    Some(info.get(key)?.as_string()?.to_owned()).filter(|text| !text.is_empty())
}

/// Only what is certain: a folder that cannot be read is no proof.
fn why_broken(app: &Path, info: Option<&Dictionary>) -> Option<String> {
    let is_missing =
        |path: &Path| fs::metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let contents = contents(app);
    let Some(info) = info else {
        return is_missing(&contents.join("Info.plist"))
            .then(|| "its description (Info.plist) is missing".to_owned());
    };
    let program = text(info, "CFBundleExecutable")?;
    let is_gone =
        is_missing(&contents.join("MacOS").join(&program)) && is_missing(&contents.join(&program));
    is_gone.then(|| format!("its program {} is missing", one_line(&program)))
}

fn identity(app: &Path, info: Option<&Dictionary>) -> Identity {
    let mut identity = Identity::default();
    let mut add_name = |name: &str| {
        let name = plain_name(name);
        // Shorter ones would fit too many folders.
        if name.chars().count() >= 3 {
            identity.names.insert(name);
        }
    };
    add_name(&app.file_stem().unwrap_or_default().to_string_lossy());
    for key in ["CFBundleName", "CFBundleDisplayName"] {
        if let Some(name) = info.and_then(|info| text(info, key)) {
            add_name(&name);
        }
    }
    let own = info.and_then(|info| text(info, "CFBundleIdentifier"));
    // ChatGPT is `com.openai.codex`, and its folder is called Codex.
    if let Some(last) = own.as_ref().and_then(|id| id.rsplit('.').next()) {
        const COMMON: &[&str] = &[
            "app",
            "application",
            "client",
            "core",
            "desktop",
            "helper",
            "launcher",
            "mac",
            "macos",
            "main",
            "product",
        ];
        if !COMMON.contains(&plain_name(last).as_str()) {
            add_name(last);
        }
    }
    identity.ids.extend(own.map(|id| id.to_lowercase()));
    // Helpers and extensions have data of their own.
    for folder in ["PlugIns", "XPCServices", "Extensions", "Helpers", "Frameworks", "MacOS"]
        .into_iter()
        .chain(["Library/LoginItems", "Library/SystemExtensions", "Resources"])
    {
        let folder = app.join("Contents").join(folder);
        for item in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = item.path();
            let is_helper = path.extension().is_some_and(|kind| {
                ["app", "appex", "xpc", "systemextension"].iter().any(|known| kind == *known)
            });
            if is_helper {
                let id = self::info(&path).and_then(|info| text(&info, "CFBundleIdentifier"));
                identity.ids.extend(id.map(|id| id.to_lowercase()));
            }
        }
    }
    identity
}

/// `Visual Studio Code` as `visualstudiocode`, since apps write their names in many ways.
pub fn plain_name(name: &str) -> String {
    name.chars().filter(|char| char.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// When Spotlight last saw each app being opened.
fn last_used(apps: &[PathBuf]) -> Vec<Option<u64>> {
    if apps.is_empty() {
        return Vec::new();
    }
    let output = Command::new("/usr/bin/mdls")
        .args(["-raw", "-name", "kMDItemLastUsedDate"])
        .args(apps)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else { return Vec::new() };
    let text = String::from_utf8_lossy(&output.stdout);
    let times: Vec<_> = text.split('\0').map(|time| api::parse_utc(time.trim())).collect();
    // Without one answer for each app nobody can tell which is which.
    if times.len() == apps.len() {
        times
    } else {
        Vec::new()
    }
}

/// Everything that still belongs to something on this Mac.
#[derive(Debug, Default)]
pub struct Known {
    pub ids: HashSet<String>,
    /// First two parts of each identifier, like `com.vendor`.
    pub vendors: HashSet<String>,
    pub names: HashSet<String>,
    /// Apps that are not in the usual folders, by name.
    pub elsewhere: Vec<(String, Identity)>,
    /// Whether Spotlight gave no answer, so that there may be more apps.
    pub is_partial: bool,
}

impl Known {
    pub fn new(places: &Places, apps: &[App]) -> Known {
        let mut known = Known::default();
        for app in apps {
            known.ids.extend(app.identity.ids.iter().cloned());
            known.names.extend(app.identity.names.iter().cloned());
        }
        let mut others = Vec::new();
        if places.spotlight {
            match elsewhere(places, apps) {
                Some(paths) => others = paths,
                None => known.is_partial = true,
            }
        }
        for folder in GAMES {
            collect(&places.library.join(folder), 3, &is_bundle, &mut others);
        }
        for app in others {
            let identity = identity(&app, info(&app).as_ref());
            known.ids.extend(identity.ids.iter().cloned());
            known.names.extend(identity.names.iter().cloned());
            let name = app.file_stem().unwrap_or_default().to_string_lossy();
            known.elsewhere.push((one_line(&name), identity));
        }
        let mut plugins = Vec::new();
        for folder in &places.plugins {
            let is_plugin = |path: &Path| path.join("Contents/Info.plist").exists();
            collect(folder, 2, &is_plugin, &mut plugins);
        }
        for plugin in plugins {
            let identity = identity(&plugin, info(&plugin).as_ref());
            known.ids.extend(identity.ids);
            known.names.extend(identity.names);
        }
        for item in places.agents.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten() {
            let Ok(item) = item else { continue };
            let name = item.file_name().to_string_lossy().to_lowercase();
            // A job whose program is gone is a leftover itself.
            if !is_dead_job(&item.path()) {
                known.ids.insert(name.strip_suffix(".plist").unwrap_or(&name).to_owned());
            }
        }
        for item in places.commands.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten()
        {
            known
                .names
                .extend(item.ok().map(|item| plain_name(&item.file_name().to_string_lossy())));
        }
        known.vendors = known.ids.iter().filter_map(|id| vendor(id)).collect();
        known
    }

    /// Whether something with this identifier may be needed by what is on this Mac: it
    /// is there, comes from the same vendor, or is named like a command.
    pub fn may_need(&self, id: &str) -> bool {
        self.ids.contains(id)
            || vendor(id).is_some_and(|vendor| self.vendors.contains(&vendor))
            || id.split('.').skip(1).any(|part| self.names.contains(&plain_name(part)))
    }
}

pub fn vendor(id: &str) -> Option<String> {
    let mut parts = id.split('.');
    Some(format!("{}.{}", parts.next()?, parts.next()?))
}

/// Whether a file describes a background job of a program that no longer exists.
pub fn is_dead_job(file: &Path) -> bool {
    job_program(file).is_some_and(|program| {
        program.is_absolute()
            && fs::metadata(&program).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    })
}

/// The program that a background job starts.
pub fn job_program(file: &Path) -> Option<PathBuf> {
    if file.extension()? != "plist" {
        return None;
    }
    let job = Value::from_file(file).ok()?.into_dictionary()?;
    let program = text(&job, "Program")
        .or_else(|| Some(job.get("ProgramArguments")?.as_array()?.first()?.as_string()?.into()))?;
    Some(program.into())
}

/// Apps that are not in the usual folders, or `None` if Spotlight does not work. Those
/// among the data of apps do not count: they are helpers, and may be left over themselves.
fn elsewhere(places: &Places, apps: &[App]) -> Option<Vec<PathBuf>> {
    let output = Command::new("/usr/bin/mdfind")
        .arg("kMDItemContentType == 'com.apple.application-bundle'")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let paths: Vec<PathBuf> = text.lines().map(PathBuf::from).collect();
    // It reports no error if it is turned off, but it always finds what comes with macOS.
    if !paths.iter().any(|path| path.starts_with("/System")) {
        return None;
    }
    let is_other = |path: &PathBuf| {
        !path.starts_with("/System")
            && !path.starts_with(&places.library)
            && !apps.iter().any(|app| path.starts_with(&app.path))
    };
    Some(paths.into_iter().filter(is_other).collect())
}

/// What a file or folder takes on the disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Size {
    pub bytes: u64,
    pub files: u64,
    /// When anything in it was last changed.
    pub newest: u64,
    /// Whether something in it could not be looked at.
    pub is_partial: bool,
}

impl Size {
    pub fn of(path: &Path) -> Size {
        let mut size = Size::default();
        size.add(path, &mut HashSet::new());
        size
    }

    fn add(&mut self, path: &Path, links: &mut HashSet<(u64, u64)>) {
        use std::os::unix::fs::MetadataExt;
        let Ok(metadata) = fs::symlink_metadata(path) else {
            self.is_partial = true;
            return;
        };
        let stamp = Stamp::of(&metadata);
        self.newest = self.newest.max(stamp.modified);
        if metadata.is_dir() {
            match disk::list(path) {
                Ok(listing) => {
                    for item in listing.all() {
                        self.add(&path.join(&item.name), links);
                    }
                }
                Err(_) => self.is_partial = true,
            }
        } else {
            self.files += 1;
            // Several names can share one file.
            if metadata.nlink() == 1 || links.insert((metadata.dev(), metadata.ino())) {
                self.bytes += stamp.size;
            }
        }
    }

    pub fn date(&self) -> String {
        api::date(self.newest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_compared_without_spaces() {
        assert_eq!(plain_name("Visual Studio Code"), "visualstudiocode");
        assert_eq!(plain_name("com.app-1"), "comapp1");
        assert_eq!(vendor("com.vendor.app").as_deref(), Some("com.vendor"));
        assert_eq!(vendor("app"), None);
    }

    #[test]
    fn apps_that_nobody_opened_for_half_a_year_come_before_others() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Tool.app");
        fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        fs::write(path.join("Contents/MacOS/Tool"), "").unwrap();
        let info = r#"<plist version="1.0"><dict><key>CFBundleExecutable</key><string>Tool</string></dict></plist>"#;
        fs::write(path.join("Contents/Info.plist"), info).unwrap();
        for (days, state) in [(200, AppState::Unused), (100, AppState::Used)] {
            let app = app(path.clone(), Some(api::now() - days * DAY));
            assert_eq!(app.state, state, "{days}: {}", app.reason);
        }
        assert!(AppState::Broken < AppState::Unused && AppState::Unused < AppState::Used);
    }

    #[test]
    fn vendors_and_commands_keep_their_files() {
        let set = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let known = Known {
            ids: set(&["com.vendor.app"]),
            vendors: set(&["com.vendor"]),
            names: set(&["stellarcli"]),
            ..Known::default()
        };
        assert!(known.may_need("com.vendor.other"));
        assert!(known.may_need("org.stellar.stellar-cli"));
        assert!(!known.may_need("com.gone.app"));
    }
}
