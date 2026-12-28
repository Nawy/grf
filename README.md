# grf

[![Release](https://github.com/Nawy/grf/actions/workflows/release.yml/badge.svg)](https://github.com/Nawy/grf/actions/workflows/release.yml) [![Latest version](https://img.shields.io/github/v/release/Nawy/grf)](https://github.com/Nawy/grf/releases/latest)

Get rid of it: a fast disk cleaner for macOS and Windows. It finds garbage, idle `node_modules` and Rust `target` folders, files you forgot about, apps you no longer use, what removed apps left behind and what Docker keeps without need, and shows what it will remove before it removes anything.

**[On a Mac](#on-a-mac)** and **[on Windows](#on-windows)** it looks in different places, because garbage and apps are different there. [Docker](#docker) and [what keeps your files safe](#what-keeps-your-files-safe) are the same.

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

In the terminal, on macOS 11 or later (Apple silicon or Intel):

```sh
curl -fsSL https://github.com/Nawy/grf/releases/latest/download/install.sh | sh
```

This checks the download and puts `grf` in `~/.local/bin`. Run it again to update.

### Windows

In PowerShell, on 64-bit Windows 10 or 11 (x64 or ARM):

```powershell
irm https://github.com/Nawy/grf/releases/latest/download/install.ps1 | iex
```

This checks the download, puts `grf.exe` in `%LOCALAPPDATA%\Programs\grf` and adds that folder to your `Path`. Run it again to update.

**By hand:** download the `.zip` from the [latest release](https://github.com/Nawy/grf/releases/latest) and unpack it; `grf.exe` needs nothing else. It is not signed with a paid certificate, so Windows may warn about an unknown publisher. To check that a download was built from this repository, run `gh attestation verify grf-windows-x64.zip --repo Nawy/grf`.

### From source

With [Rust](https://rustup.rs) 1.88 or later: `cargo install --git https://github.com/Nawy/grf`

## Use

```sh
grf                    # choose what to look for, pick a disk, review, clean
grf ~/Projects         # start with a folder; on Windows also a drive: grf D
grf --dry-run          # go through all steps, remove nothing

grf apps               # installed apps, broken ones first
grf leftovers          # files of apps that are gone, grouped by app
grf registry           # Windows only: registry entries of programs that are gone
grf docker             # images, build cache and more that Docker does not use
grf apps --list        # only print the list; also for leftovers, registry and docker

grf scan ~             # report only; --json for scripts
grf clean ~ --dry-run  # preview without the interactive screen
grf clean ~ --yes      # remove level 1 without asking
grf clean ~ --level caution
grf drives
```

Without a folder, `scan` and `clean` take the whole startup disk: `/` on a Mac, `C:` on Windows.

| Key | Does |
| --- | --- |
| `↑` `↓` `PgUp` `PgDn` `Home` `End` | Move |
| `→` `←` `Enter` | Unfold, fold |
| `Space` | Select a file or a whole folder |
| `a` | Select or clear everything shown |
| `Tab` | Garbage only: switch between all items and one level |
| `d` | Remove the selection, after a confirmation |
| `i` | Installed apps: show everything the app keeps on the disk |
| `u` | Windows, files of apps: start the uninstaller of the app |

## Garbage and old files

`grf` first asks what to look for. Two of the choices search a drive:

- **Garbage files:** caches, temporary files, unused build output and more, sorted by risk level (below).
- **Old files:** everything nobody touched since a year you pick with `←` `→`. At first that is this year, so files from this year are fine and older ones are listed.

```text
 Not touched since 2026-01-01, oldest first   11,878 files in active projects and programs left out
 ──────────────────────────────────────────────────────────────────────────────────────────────────
 ▾ [ ] Old files                                              820,281 files   280.50 GB
   ▸ [ ] D:\Video\Tutorials                                         31 files     5.93 GB  2023-09-10
     [ ] D:\Video\Untitled.mov                                                55.28 MB  2024-03-18
   ▸ [ ] D:\Games                                             300,757 files   125.06 GB  2024-12-24
```

The oldest items are at the top in red and fade to gray towards the date you picked. A folder in which everything is old is one row with the date of its newest file. Searching changes nothing, nothing is selected for you, and removing takes a typed `CONFIRM`.

A project is idle when nothing in it has changed for 30 days. Its `node_modules` or `target` is offered only if a lockfile is there to restore it from.

## On a Mac

macOS asks once whether your terminal may see your documents and the data of other apps. To search everything, turn on your terminal in System Settings > Privacy & Security > **Full Disk Access**. The top right corner shows whether it has that. Without it `grf` skips what it may not open and says how much that was. It never needs `sudo`.

### Levels of garbage

| Level | Contains | Selected at start |
| --- | --- | --- |
| 1 Safe | Caches of apps and browsers, logs and crash reports older than a week, temporary files and folders in which nothing changed for three days | Yes |
| 2 Caution | Caches of Homebrew, npm, pip, Cargo, Gradle and others, tool caches in `~/.cache`, `node_modules` and Rust `target` of idle projects, Xcode DerivedData and device support, indexes of JetBrains IDEs | No |
| 3 Review | Xcode archives, iPhone and iPad backups, installers in Downloads, files over 1 GB | No. You have to type `CONFIRM`, and `grf clean` never touches them |

- **Not everything in a cache folder is a cache.** The local history of JetBrains IDEs and Android Studio, environments of Poetry, browser profiles of Playwright, the login of Hugging Face and files that rclone has yet to upload are in there too. They stay, and so does what `grf` does not know in `~/.cache`.
- **Running apps keep their caches.** If a program uses anything in its cache, all of it stays. Quit your browser before you clean to get that space as well. `node_modules` and `target` stay while anything runs in the project, even a terminal.
- **Packages stay whole.** Photo libraries, virtual machines, apps and many kinds of documents are folders that the Finder shows as one file. `grf` knows the common kinds and does not take them apart; look out for others among old and large files.
- **Left alone:** caches of macOS itself and everything outside of your home folder, except temporary files.

### Old files

- **What counts as old:** not changed since the date. When a file came to this Mac does not count, because macOS does not keep that apart: a file you copied or unpacked today can show up with its old date.
- **Left out:** macOS, apps, `~/Library`, photo and film libraries, dot-folders and Time Machine backups.
- **All or nothing:** a project, Git repository, database or virtual machine is listed only if all of it is old. Files that are only in iCloud count as new.

### Installed apps

`grf apps` lists what is in the Applications folders with its size: first apps that cannot start because parts are missing, then those that nobody opened for half a year. macOS has no uninstallers. Moving an app to the Trash leaves its data behind, so `i` or `d` opens a page with everything the app keeps in `~/Library`:

```text
 Mine  1.26 GB on disk
 ─────────────────────────────────────────────────────────────────────────────────────
 ▾ [-] Mine (4)
     [x] The app itself     /Applications/Mine.app                 284.76 MB  2026-12-20
     [ ] Data               ~/Library/Application Support/Mine     1007.61 MB  2026-12-27
     [ ] Settings           ~/Library/Preferences/com.vendor.mine.plist  4.00 KB  2026-12-27
     [ ] Cache              ~/Library/Caches/com.vendor.mine        93.27 MB  2026-12-27
```

The app itself is selected, and the rest is your choice. Running apps, apps by Apple and folders that another app of the same vendor may use stay.

### File leftovers

`grf leftovers` shows what removed apps left behind, grouped by app, in two parts:

- **Apps that are gone:** the name is an identifier such as `com.vendor.app`, and nothing on this Mac has it.
- **Maybe of apps that are gone:** data folders with a plain name. This part is folded; check every one of them.

Only names connect a folder to an app, so `grf` is careful. A folder stays if

- it belongs to Apple,
- any app on this Mac, a helper inside of one or a background job comes from the same vendor,
- a game from Steam or a plug-in, such as one for audio, comes from the same vendor,
- a command in your search path has the same name,
- or anything of the app was changed within two weeks or is in use.

`grf` asks Spotlight for apps outside of the Applications folders. If Spotlight is off, everything is in the second part. It does not see apps on disks that are not connected or not indexed, so connect those first.

Right before moving, everything is searched and checked again. Apps and their files go to the Trash; the space is free once you empty it. What macOS does not let `grf` move, the Finder can, because it asks for your password.

## On Windows

In the lists of apps, files of apps and registry entries, `r` restarts `grf` as administrator.

Start the terminal as administrator to clean Windows' own folders as well. Without that, `grf` keeps what it may not remove and tells you.

### Levels of garbage

| Level | Contains | Selected at start |
| --- | --- | --- |
| 1 Safe | Temporary files, Windows Update downloads, browser caches, crash dumps | Yes |
| 2 Caution | Package caches, `node_modules` and Rust `target` of idle projects, error reports, Delivery Optimization, shader caches | No |
| 3 Review | `Windows.old`, installer patch cache, disk images and old installers in Downloads, other `.dmp` files, files over 1 GB | No. You have to type `CONFIRM`, and `grf clean` never touches them |

### Old files

- **What counts as old:** neither changed nor created on this disk since that date. A file you copied here this year is not old, even if it shows an older modified date.
- **Left out:** Windows, installed programs, `ProgramData`, `AppData`, dot-folders of users and drives, Windows backups, and single shortcuts.
- **All or nothing:** a project, Git repository, database, virtual machine or program is listed only if all of it is old. `grf` recognizes these by typical files such as `.git`, `package.json`, an `.exe` or a `.dll`; check anything it cannot know about. Files that are only online count as new.

### Installed apps

Windows keeps a record of every app. If the files are deleted by hand, the record stays, and Windows can neither uninstall the app nor take it off the list. `grf apps` shows all of them with a mark:

| State | Means | Can be removed |
| --- | --- | --- |
| ✗ The app is gone | Its folder and its uninstaller are missing | Yes |
| ✗ Files are gone, the uninstaller is there | Try to uninstall it in Windows first | Yes |
| ✗ Cannot be uninstalled | The uninstaller is missing. For Windows Installer apps: the copy of the package that it needs | Yes |
| ? Cannot tell | For example on a drive that is not connected | No |
| ✓ Working | Uninstall it in Windows | No |

`d` opens a page with the selected apps. Their records and app folders are selected, and you can add their data. The record is saved to a file first (see [Undo](#undo)), and files go to the Recycle Bin.

Windows Installer keeps data of its own about its apps; if a later installation complains about an older version, use Microsoft's [Program Install and Uninstall troubleshooter](https://support.microsoft.com/kb/17588). Apps from the Microsoft Store are not listed.

### Files of apps

`i` on an app shows its folder, settings, logs, caches, shortcuts, crash reports and your own files, such as saved games:

```text
 Zed  1.26 GB on disk
 ─────────────────────────────────────────────────────────────────────────────────────
  ▾     ✓ Zed                                                                  1.26 GB
            Entry in the list of installed apps
            App folder                  C:\Users\…\Programs\Zed    284.76 MB  2026-12-20
            Settings and…ache 93.27 MB  C:\Users\…\Local\Zed      1007.61 MB  2026-12-27
```

Nothing of a working app can be selected. Press `u` to start its uninstaller; when that is done, press `Enter`, and the page offers what was left behind.

**File leftovers** (`grf leftovers`) shows the same for all apps that are gone, grouped by app, in two parts:

- **Apps that are gone or broken:** the app has a broken record, or Windows remembers a program of it that is missing now.
- **No app found:** folders that fit no app `grf` knows. They may belong to a portable program, a game or your own work, so this part is folded. Check every one of them.

Only names connect a folder to an app, so `grf` is careful:

- The name has to be the same, apart from version, spaces and punctuation. If anything installed has a similar name, the folder stays. The same goes for programs on the search path, Store apps and folders with a program that the Start menu starts.
- Folders that a publisher or Windows shares between programs, such as `Adobe` or `Microsoft`, stay if `grf` finds another app in there or another installed app of that publisher.
- If something in the folder is named like another installed app, it moves to the second part.
- An app that was used within a month, or whose program is still in there, moves to the second part, because it may be installed elsewhere.
- Right before removing, everything is searched again. What changed, is a link or is used by a running program stays.

Everything goes to the Recycle Bin. If something is too big for it, Windows asks before deleting it for good; that window may be behind the terminal. Space is free only after you empty the Recycle Bin.

### Registry

Dead entries do not slow Windows down, and Microsoft [advises against registry cleaners](https://support.microsoft.com/kb/2563254), because many remove things by guessing. `grf registry` therefore looks only at places where an entry is of no use without its program:

startup entries · program names for the Run dialog · "Open with" · file types and links · default apps · compatibility settings · the history of programs that once ran

- **Proof, not guesses.** An entry is listed only if it names a full path on a connected local drive and nothing is there. Paths inside Windows, on the network, on USB sticks or without access are never listed. External hard disks look like built-in ones: connect the usual one before you remove entries that point to it. A file type is listed only if every way to open it leads to a missing program.
- **Never searched:** COM classes, services, drivers, shared DLLs, firewall rules and the data of Windows Installer.

#### Undo

Before anything is removed from the registry, it is saved to `%LOCALAPPDATA%\grf\backups`. Without that file nothing is removed. To bring everything from one run back, open its `.reg` file, or as administrator:

```powershell
reg import "$env:LOCALAPPDATA\grf\backups\registry_2026-12-27_21-50-50.reg"
```

Nothing is selected at the start. Right before removing, `grf` searches again and keeps what has changed.

## Docker

`grf docker` asks the Docker on this computer what it keeps, and lists what nothing uses. If Docker is not running, it tells you.

| Kind | Level | Selected at start |
| --- | --- | --- |
| Untagged images: left over when a newer build took the name | 1 Safe | Yes |
| Build cache: the next builds take longer without it | 2 Caution | No |
| Unused images: no container has them, so they must be downloaded or built again | 2 Caution | No |
| Stopped containers: files that they wrote outside of volumes are lost | 3 Review | No. You have to type `CONFIRM` |
| Unused volumes: may hold the only copy of data, such as a database | 3 Review | No. You have to type `CONFIRM` |

- **In use stays.** An image counts as used if any container has it, running or stopped, or if another image is built on it. Nothing is ever stopped or removed by force, so Docker itself refuses what came into use in the meantime.
- **Only what you saw.** Right before removing, `grf` asks again and keeps what has changed: a container that ran again, a volume with another size, an image with other names. The build cache is one item: all that is unused by then goes.
- **Only this computer.** `grf` uses the same Docker as the `docker` command, but refuses addresses such as `ssh://` and `tcp://`, even `localhost`, because they may lead to a server.
- **No undo.** Docker removes for good. Every run is logged.
- **Mounted images.** If a container mounts an image as a folder (`--mount type=image`), no images are listed, because Docker does not tell which one it is.
- **Podman** is not supported, because it describes its images differently.
- **Networks** are not listed, because they take no space.

Sizes are what an image does not share with others, so removing several can free more than shown.

**Docker Desktop keeps everything in one disk file.** On a Mac it shrinks by itself a little after something was removed. On Windows it does not. Docker can use the freed space again, but drive `C:` does not get it back until you compact the file. Quit Docker Desktop, then run this as administrator; `Optimize-VHD` comes with the Hyper-V tools of Windows:

```powershell
wsl --shutdown
Optimize-VHD -Path "$env:LOCALAPPDATA\Docker\wsl\disk\docker_data.vhdx" -Mode Full
```

Do not delete the file: all images and volumes are in it.

## What keeps your files safe

- **Protected places.** They are blocked in the code, on every disk. On a Mac: the system, all of `/Library`, `/usr` and `/opt`, installed apps, keychains, `.ssh`, iCloud Drive and everything in `~/Library` outside of a short list of folders. On Windows, for everything that is deleted for good: Windows, Program Files, boot and recovery folders, page files and registry hives. Only a short list of cache folders inside Windows is exempt.
- **Only what you saw.** A file that was changed, replaced or created after the scan stays. Folders go only once they are empty.
- **No detours.** Links are never followed. Each file is checked and deleted through what is already open, the file itself on Windows and its folder on a Mac, so nobody can redirect the delete in between.
- **Nothing in use.** Open files stay. On a Mac, `grf` looks which files your programs have open before each kind of garbage, so it does not notice one that is opened only during the run or by another user. If a program is using anything in its folder in Temp, or in an old folder with a program in it, the whole folder stays.
- **Other disks stay.** On a Mac, a search does not leave the disk it started on.
- **Online-only files stay.** Files whose content is only in iCloud, OneDrive or a similar service are skipped. A synced file that is also on this disk can be offered at level 3; removing it removes the online copy too.
- **A log of everything.** Each run writes to `~/Library/Logs/grf` or `%LOCALAPPDATA%\grf\logs`. Without a log nothing is removed, and if writing it fails later, the run stops.

Garbage, old files and Docker items are removed permanently. Apps and their files go to the Trash or Recycle Bin, and registry entries are saved first.

## Limits

- Sizes count every hard link, so freeing a Rust `target` folder can yield less than shown. The result after cleaning is exact.
- On a Mac, copies made by the Finder share their space until one is changed. Removing one of them then frees less than shown, and so does removing what a Time Machine snapshot still has.
- On a Mac, `grf` does not empty the Trash, and other users' files are not searched for leftovers.

On Windows:

- If you enter the password of another account to become administrator, `grf` shows the user entries of that account.
- Apps that only another user of this PC installed are not seen. If you share the PC, check folders in `ProgramData` before you remove them.
- Local drives only. `grf` does not empty the Recycle Bin or shrink WinSxS.
- `Windows.old` belongs to a system account, so parts of it may stay even for administrators. Windows' own Disk Cleanup can remove it completely.

## Develop

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

The code has three parts, and a build has two of them:

| Folder | Contains |
| --- | --- |
| `src` | What works the same everywhere: the search, the selection, the cleanup, the screens, Docker |
| `src/macos` | Built on macOS only: rules, protected places, deletion, apps |
| `src/windows` | Built on Windows only: the same, and the registry |

The shared part reaches the other through `crate::platform`, so both have the same modules `api`, `cli`, `delete`, `disk`, `gate`, `in_use`, `rules`, `text` and `tui`. To check the Windows part from a Mac, run `rustup target add x86_64-pc-windows-msvc` once, then `cargo clippy --target x86_64-pc-windows-msvc --all-targets`.

Tests that delete only touch fixtures under `target/tmp`, and use a stand-in for the Trash. On a Mac one test mounts a small disk image there. On Windows the tests have a registry file of their own; one imports a backup into `HKCU\Software\grf-test-*` and removes it again. Tests for Docker talk to a stand-in, never to the real one.

Everything that talks to Docker is in `crates/docker`, which knows nothing about the system it runs on.

### Release

GitHub checks every pull request and every push to `main`. To publish a new version, change `version` in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and push both to `main`. When all checks pass, the release with its packages appears by itself. A push without a new version publishes nothing.
