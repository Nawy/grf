# grf

[![Release](https://github.com/Nawy/grf/actions/workflows/release.yml/badge.svg)](https://github.com/Nawy/grf/actions/workflows/release.yml) [![Latest version](https://img.shields.io/github/v/release/Nawy/grf)](https://github.com/Nawy/grf/releases/latest)

Get rid of it: a fast disk cleaner for macOS and Windows that runs in the terminal. It shows you what it found and how big it is, and you pick what goes.

| | macOS | Windows |
| --- | --- | --- |
| Garbage | Caches of apps and browsers, logs, temporary files, Xcode data, old iPhone backups | Temporary files, Windows Update downloads, browser caches, crash dumps, `Windows.old` |
| Developer leftovers | Idle `node_modules` and Rust `target` folders, package caches | The same |
| Old files | Everything you have not changed since a date you pick | The same |
| Apps | Finds broken and unused apps, and moves an app to the Trash with its data | Finds apps with missing files, which Windows itself cannot remove from its list |
| Leftovers of removed apps | In `~/Library` | In `AppData`, `ProgramData` and the like |
| Docker | Unused images, containers, volumes and build cache | The same |
| Registry | macOS has none | Entries that point to programs that are gone |

```text
  All 552.42 GB   L1 Safe 0 B   L2 Caution 242.67 GB   L3 Review 309.76 GB
 ────────────────────────────────────────────────────────────────────────────
 ▾ [-] Unused node_modules                        1,527,403 files    16.77 GB
   ▾ [-] D:\Development                           1,527,403 files    16.77 GB
     ▸ [ ] projects                                 706,705 files     9.05 GB
     ▸ [x] archive                                  451,114 files     3.26 GB
 ▸ [ ] Unused Rust build output                     407,757 files   225.90 GB
 ▸ [ ] Large files                                       83 files   309.75 GB
```

## Install

### macOS

For Apple silicon and Intel, macOS 11 or later. Paste this into the terminal:

```sh
curl -fsSL https://github.com/Nawy/grf/releases/latest/download/install.sh | sh
```

The script picks the right build, checks its checksum and puts `grf` in `~/.local/bin`. If that folder is not on your `PATH`, it adds a line to your shell profile. Run it again to update. To uninstall, delete `~/.local/bin/grf`.

### Windows

For 64-bit Windows 10 and 11, x64 or ARM. Paste this into PowerShell:

```powershell
irm https://github.com/Nawy/grf/releases/latest/download/install.ps1 | iex
```

This checks the download, puts `grf.exe` in `%LOCALAPPDATA%\Programs\grf` and adds the folder to your `Path`. Run it again to update.

### By hand or from source

Every [release](https://github.com/Nawy/grf/releases/latest) has these packages:

| File | For |
| --- | --- |
| `grf-macos-arm64.tar.gz` | Macs with Apple silicon (M1 and later) |
| `grf-macos-x64.tar.gz` | Macs with an Intel processor |
| `grf-windows-x64.zip` | Most Windows PCs |
| `grf-windows-arm64.zip` | Windows on ARM |

The packages are not signed with a paid certificate, so Windows may warn about an unknown publisher, and macOS blocks the program if you downloaded it with a browser. On a Mac, `xattr -d com.apple.quarantine grf` lifts that block. To check that a package was built from this repository, run `gh attestation verify <file> --repo Nawy/grf`.

With [Rust](https://rustup.rs) 1.88 or later you can also build it: `cargo install --git https://github.com/Nawy/grf`

## Use

```sh
grf                    # choose what to look for, review, clean
grf ~/Projects         # look only in this folder; on Windows also a drive: grf D
grf --dry-run          # go through all steps, remove nothing

grf apps               # installed apps, broken ones first
grf leftovers          # files of apps that are gone
grf docker             # what Docker keeps and does not use
grf registry           # Windows only
grf apps --list        # just print the list; works for the other three too

grf scan ~             # report only; add --json for scripts
grf clean ~ --dry-run  # preview without the interactive screen
grf clean ~ --yes      # remove the safe level without asking
grf clean ~ --level caution
grf drives
```

Without a folder, `scan` and `clean` take the whole startup disk.

| Key | Does |
| --- | --- |
| `↑` `↓` `PgUp` `PgDn` `Home` `End` | Move |
| `→` `←` `Enter` | Unfold, fold |
| `Space` | Select a file or a folder |
| `a` | Select or clear everything shown |
| `Tab` | Garbage: switch between all levels and one |
| `d` | Remove the selection, after a question |
| `i` | Apps: show everything the app keeps on the disk |
| `u` | Windows, files of apps: start the app's uninstaller |
| `r` | Windows, except garbage and Docker: restart as administrator |

## What it finds

### Garbage

Garbage comes in three levels. Only the first is selected when you start. The third needs a typed `CONFIRM`, and `grf clean` never touches it.

| Level | macOS | Windows |
| --- | --- | --- |
| 1 Safe | App and browser caches, logs and crash reports older than a week, temporary files older than three days | Temporary files, Windows Update downloads, browser caches, crash dumps |
| 2 Caution | Caches of Homebrew, npm, pip, Cargo, Gradle and other tools, idle `node_modules` and `target`, Xcode DerivedData and device support, IDE indexes | Package caches, idle `node_modules` and `target`, error reports, Delivery Optimization, shader caches |
| 3 Review | Xcode archives, iPhone and iPad backups, installers in Downloads, files over 1 GB | `Windows.old`, installer patch cache, installers in Downloads, other `.dmp` files, files over 1 GB |

A project is idle if nothing in it has changed for 30 days. Its `node_modules` or `target` shows up only if there is a lockfile to restore it from.

### Old files

You pick a year with `←` `→`, and `grf` lists everything untouched since it began, oldest first. Nothing is selected for you, and removing takes a typed `CONFIRM`.

Apps, their data and system folders are left out. A project, Git repository, database or virtual machine is listed only if all of it is old. Files that are only in the cloud count as new.

On Windows, a file you copied here this year counts as new. On a Mac it may not, because a copy keeps its old date there.

### Docker

`grf docker` lists what nothing uses.

| Kind | Level |
| --- | --- |
| Untagged images, left over when a newer build took the name | 1 Safe, selected at start |
| Build cache. The next builds take longer without it | 2 Caution |
| Unused images. They have to be downloaded or built again | 2 Caution |
| Stopped containers. What they wrote outside of volumes is lost | 3 Review, needs `CONFIRM` |
| Unused volumes. One may hold your only copy of a database | 3 Review, needs `CONFIRM` |

An image is in use if any container has it, even a stopped one, or if another image is built on it. `grf` never forces anything, and right before removing it asks Docker again and keeps what changed. There is no undo.

It talks only to the Docker on this computer and refuses `ssh://` and `tcp://` addresses, even `localhost`, because they may lead to a server. If a container mounts an image as a folder, no images are listed, since Docker does not say which one it is. Podman is not supported.

Docker Desktop keeps everything in one disk file. On a Mac it shrinks by itself a little later. On Windows it does not, so drive `C:` gets nothing back until you compact it. Quit Docker Desktop and run this as administrator (`Optimize-VHD` comes with the Hyper-V tools):

```powershell
wsl --shutdown
Optimize-VHD -Path "$env:LOCALAPPDATA\Docker\wsl\disk\docker_data.vhdx" -Mode Full
```

Do not delete the file. All your images and volumes are in it.

## On a Mac

Give your terminal Full Disk Access in System Settings > Privacy & Security if you want `grf` to see everything. Without it, `grf` skips what it may not open and tells you. It does not need `sudo`.

### Apps

Dragging an app to the Trash leaves its data behind. `grf apps` shows each app with its size and when you last opened it: broken ones first, then those unused for half a year. Press `i` to see what an app keeps in `~/Library`, select what should go, and `d` moves it to the Trash.

Running apps and apps by Apple stay. So does a folder that another app may share.

### Leftovers

`grf leftovers` lists what removed apps left in `~/Library`, in two parts. In the first, the name is an identifier such as `com.vendor.app`, and nothing on this Mac belongs to that vendor. The second is for folders where `grf` is less sure. Check each of those before you remove it.

A folder stays if an app, plug-in, Steam game or background job of the same vendor is installed, if a command has the same name, or if something in it changed within two weeks. Connect your external disks first: `grf` cannot see apps on a disk that is not there. If Spotlight is off, everything goes to the second part.

### Good to know

- A running program keeps its whole cache. Quit your browser first to get that space too. An open terminal in a project keeps its `node_modules`.
- Some things in cache folders are not caches, such as the local history of JetBrains IDEs or files rclone has not uploaded yet. The ones `grf` knows stay, and so does anything it does not recognize in `~/.cache`.
- Photo libraries, virtual machines and many documents are really folders. `grf` knows the common kinds and leaves them whole. For rare ones, look twice at old and large files.

## On Windows

Start the terminal as administrator to clean Windows' own folders too. Without that, `grf` keeps what it may not remove and tells you.

### Apps

If you delete the files of an app by hand, Windows keeps its entry and can no longer uninstall it. `grf apps` finds these and removes the entry together with what is left of the app. If the uninstaller is still there, try that first. Working apps cannot be selected; press `i` and then `u` to start their uninstaller, and `grf` offers what it leaves behind.

Apps from the Microsoft Store are not listed. If a later installation complains about an older version, Microsoft's [troubleshooter](https://support.microsoft.com/kb/17588) helps.

### Leftovers

`grf leftovers` lists folders of apps that are gone or broken, and separately folders that fit no app it knows. The second kind may belong to a portable program, a game or your own work, so check every one. Everything goes to the Recycle Bin. If something is too big for it, Windows asks before deleting it for good, and that window may be behind the terminal.

### Registry

Dead entries do not slow Windows down, and Microsoft [advises against registry cleaners](https://support.microsoft.com/kb/2563254) because many of them guess. `grf registry` lists an entry only if it names a full path on a connected local drive and nothing is there. It looks at startup entries, the Run dialog, "Open with", file types and links, default apps, compatibility settings and the history of started programs. COM classes, services, drivers, shared DLLs, firewall rules and Windows Installer data are never searched.

External hard disks look like built-in ones, so connect yours before you remove entries that point to it.

Everything is saved to `%LOCALAPPDATA%\grf\backups` before it is removed. To undo a run, open its `.reg` file, or run this as administrator:

```powershell
reg import "$env:LOCALAPPDATA\grf\backups\registry_2026-12-27_21-50-50.reg"
```

## What keeps your files safe

Garbage, old files and Docker items are deleted for good. Apps and their files go to the Trash or Recycle Bin. These rules hold either way:

- System folders, installed programs, keychains and SSH keys can never be deleted for good. The list is in the code and has no setting. On a Mac it also covers iCloud Drive and `~/Library`, except for a short list of folders such as caches and logs.
- A file that changed after the scan stays.
- Links are never followed, even if a folder is swapped for one during the cleanup.
- Open files stay. On a Mac, `grf` checks this before each kind of garbage, so it misses a file that is opened later or by another user.
- Files that are only in iCloud, OneDrive or a similar service are skipped. If a synced file is also on this disk, removing it removes the online copy too.
- Every run writes a log to `~/Library/Logs/grf` or `%LOCALAPPDATA%\grf\logs`. If the log cannot be written, the run stops.

## Limits

- Files with several names (hard links) are counted once per name, so a Rust `target` folder can free less than shown. The number after cleaning is exact.
- On a Mac, copies made in the Finder share their space, and Time Machine snapshots hold on to deleted files. Both can make you gain less than shown.
- A search on a Mac stays on the disk it started on. On Windows, only local drives are searched.
- `grf` does not empty the Trash or Recycle Bin.
- On Windows, apps that only another user installed are not seen. If you share the PC, check folders in `ProgramData` before you remove them. If you become administrator with another account's password, you see that account's entries.
- Parts of `Windows.old` may stay even for administrators. Windows' own Disk Cleanup removes it completely.

## Develop

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

`src` has what both systems share. `src/macos` and `src/windows` are each built on their own system only, and the shared code reaches them through `crate::platform`. `crates/docker` talks to Docker and knows nothing about the system.

To check the Windows part on a Mac, run `rustup target add x86_64-pc-windows-msvc` once, then `cargo clippy --target x86_64-pc-windows-msvc --all-targets`.

Tests only delete fixtures under `target/tmp` and never talk to the real Docker. On a Mac, one test mounts a small disk image there. On Windows, one test imports a backup into `HKCU\Software\grf-test-*` and removes it again.

To release, change `version` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and push both to `main`. When all checks pass, GitHub publishes the packages for both systems. A push without a new version publishes nothing.
