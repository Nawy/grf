//! Judging app records, in a registry that only exists for the test.
mod common;

use common::{key, Fixture};
use grf::{
    apps,
    records::{Registry, Section},
    win::registry::Value,
};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
const PRODUCT: &str = "{7C3DDC52-B63F-463D-B41E-9D619EF93823}";
const PRODUCT_DATA: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData\S-1-5-18\Products\25CDD3C7F36BD3644BE1D916E99F8332\InstallProperties";

/// Name, expected section, values of the record.
type Case<'a> = (&'a str, Section, &'a [(&'a str, &'a str)]);

fn app(registry: &Registry, name: &str, values: &[(&str, &str)]) {
    let app = key(&registry.machine, &format!(r"{UNINSTALL}\{name}"), values);
    app.set(&Value::text("DisplayName", name)).unwrap();
}

fn section_of(registry: &Registry, name: &str) -> Section {
    let records = apps::find(registry).unwrap();
    records.iter().find(|record| record.name == name).unwrap_or_else(|| panic!("{name}")).section
}

#[test]
fn apps_are_judged_by_files_and_uninstaller() {
    let fixture = Fixture::new();
    fixture.file(r"App\app.exe", 1, 0);
    fixture.file(r"App\unins000.exe", 1, 0);
    fixture.file(r"Tools\unins000.exe", 1, 0);
    std::fs::create_dir(fixture.root.join("Empty")).unwrap();
    let registry = fixture.registry();
    let [folder, program, uninstaller, gone, no_uninstaller, no_folder, empty, elsewhere] = [
        "App",
        r"App\app.exe",
        r"App\unins000.exe",
        r"Gone\sub",
        r"App\gone.exe",
        r"Gone\sub\unins000.exe",
        "Empty",
        r"Tools\unins000.exe",
    ]
    .map(|path| fixture.text(path));
    let quoted = |path: &str| format!("\"{path}\" /S");
    let icon = format!("{program},0");
    let cached = r"C:\ProgramData\Package Cache\{no-such}\setup.exe";
    let shield = r"C:\Program Files (x86)\InstallShield Installation Information\{no}\setup.exe";
    let windows_tool = r"C:\Windows\no-such-uninstaller.exe";

    use Section::*;
    let cases: [Case; 18] = [
        (
            "fine",
            AppWorks,
            &[("InstallLocation", &folder), ("UninstallString", &quoted(&uninstaller))],
        ),
        ("fine without folder", AppWorks, &[("UninstallString", &uninstaller)]),
        ("fine without uninstaller", AppWorks, &[("InstallLocation", &folder)]),
        ("all gone", AppGone, &[("InstallLocation", &gone), ("UninstallString", &no_folder)]),
        ("gone, no uninstaller named", AppGone, &[("InstallLocation", &gone)]),
        ("gone, no folder named", AppGone, &[("UninstallString", &quoted(&no_folder))]),
        ("empty folder", AppGone, &[("InstallLocation", &empty), ("UninstallString", &no_folder)]),
        (
            "shared uninstaller",
            AppFilesGone,
            &[("InstallLocation", &gone), ("UninstallString", &elsewhere)],
        ),
        (
            "lost uninstaller",
            AppUninstallerGone,
            &[("InstallLocation", &folder), ("UninstallString", &no_uninstaller)],
        ),
        ("lost, no folder named", AppUninstallerGone, &[("UninstallString", &no_uninstaller)]),
        (
            "moved",
            AppUninstallerGone,
            &[("InstallLocation", &gone), ("UninstallString", &no_folder), ("DisplayIcon", &icon)],
        ),
        (
            "own icon",
            AppGone,
            &[
                ("InstallLocation", &gone),
                ("UninstallString", &no_folder),
                ("DisplayIcon", &no_folder),
            ],
        ),
        ("cached installer", AppUninstallerGone, &[("UninstallString", cached)]),
        ("InstallShield", AppUninstallerGone, &[("UninstallString", shield)]),
        ("nothing known", AppUnclear, &[]),
        (
            "in Windows",
            AppUnclear,
            &[("InstallLocation", &gone), ("UninstallString", windows_tool)],
        ),
        (
            "network",
            AppUnclear,
            &[("InstallLocation", r"\\server\app"), ("UninstallString", &no_folder)],
        ),
        (
            "odd command",
            AppUnclear,
            &[("InstallLocation", &gone), ("UninstallString", "msiexec /x")],
        ),
    ];
    for (name, _, values) in cases {
        app(&registry, name, values);
    }
    for (name, expected, _) in cases {
        assert_eq!(section_of(&registry, name), expected, "{name}");
    }
    let records = apps::find(&registry).unwrap();
    assert!(records.is_sorted_by_key(|record| record.section));
    let gone = records.iter().find(|record| record.name == "all gone").unwrap();
    assert_eq!(gone.reason, format!("{} is missing", fixture.text(r"Gone\sub")));
}

#[test]
fn hidden_records_are_left_out_and_all_lists_are_read() {
    let fixture = Fixture::new();
    let registry = fixture.registry();
    app(&registry, "part", &[("ParentKeyName", "other")]);
    app(&registry, "patch", &[("ReleaseType", "Security Update")]);
    app(&registry, "component", &[]);
    let number = Value { name: "SystemComponent".into(), kind: 4, data: vec![1, 0, 0, 0] };
    registry.machine.create(&format!(r"{UNINSTALL}\component")).unwrap().set(&number).unwrap();
    key(&registry.machine, &format!(r"{UNINSTALL}\nameless"), &[]);
    key(&registry.machine, &format!(r"{UNINSTALL_32}\a"), &[("DisplayName", "32-bit")]);
    key(&registry.user, &format!(r"{UNINSTALL}\a"), &[("DisplayName", "for\r\nme")]);
    let names: Vec<_> = apps::find(&registry).unwrap().into_iter().map(|app| app.name).collect();
    assert_eq!(names, ["32-bit", "for  me"]);
}

#[test]
fn windows_installer_needs_its_package() {
    let fixture = Fixture::new();
    fixture.file(r"App\app.exe", 1, 0);
    let package = fixture.file("package.msi", 1, 0);
    let registry = fixture.registry();
    let uninstall = format!("MsiExec.exe /I{PRODUCT}");
    let (folder, gone) = (fixture.text("App"), fixture.text("Gone"));
    app(&registry, "app", &[("InstallLocation", &folder), ("UninstallString", &uninstall)]);
    app(&registry, "ghost", &[("InstallLocation", &gone), ("UninstallString", &uninstall)]);
    let sections = || ["app", "ghost"].map(|name| section_of(&registry, name));

    assert_eq!(sections(), [Section::AppUnclear; 2], "no data at all proves nothing");
    key(&registry.machine, PRODUCT_DATA.rsplit_once(r"\Products").unwrap().0, &[]);
    assert_eq!(sections(), [Section::AppUninstallerGone, Section::AppGone], "unknown product");
    let data =
        key(&registry.machine, PRODUCT_DATA, &[("LocalPackage", &fixture.text("package.msi"))]);
    assert_eq!(sections(), [Section::AppWorks, Section::AppFilesGone]);
    std::fs::remove_file(package).unwrap();
    assert_eq!(sections(), [Section::AppUninstallerGone, Section::AppGone]);
    data.set(&Value::text("InstallSource", &folder)).unwrap();
    assert_eq!(sections(), [Section::AppUnclear; 2], "the original installer may be there");
    let sources =
        r"SOFTWARE\Classes\Installer\Products\25CDD3C7F36BD3644BE1D916E99F8332\SourceList";
    let sources = key(&registry.machine, sources, &[("PackageName", "app.exe")]);
    assert_eq!(sections(), [Section::AppUnclear; 2], "it is there");
    sources.set(&Value::text("PackageName", "gone.msi")).unwrap();
    assert_eq!(sections(), [Section::AppUninstallerGone, Section::AppGone]);
}
