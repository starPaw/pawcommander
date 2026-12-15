<div align="center">

<img src="assets/logo.svg" alt="PawCommander cat logo" width="180">

# PawCommander

### Two panes. Your files. A little more flow.

A desktop file manager for people who like their workspace organized.<br>
Built with Rust, with local files and SFTP side by side.

[![Checks](https://github.com/starPaw/pawcommander/actions/workflows/ci.yml/badge.svg)](https://github.com/starPaw/pawcommander/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-a6d189?labelColor=303446)](LICENSE)
[![Rust](https://img.shields.io/badge/built_with-Rust-e78284?labelColor=303446)](https://www.rust-lang.org/)
[![Catppuccin](https://img.shields.io/badge/theme-Catppuccin-ca9ee6?labelColor=303446)](https://github.com/catppuccin/catppuccin)

**[Download for Mac](https://github.com/starPaw/pawcommander/releases/download/v0.5.0/PawCommander-0.5.0-macOS-arm64.zip)** · Apple Silicon · macOS 11+ · Preview

[Website](https://pawcommander.capture402.xyz/) · [Installation](docs/MACOS_INSTALL.md) · [User guide](docs/USER_GUIDE.md) · [Report a bug](https://github.com/starPaw/pawcommander/issues/new/choose) · [Contribute](CONTRIBUTING.md)

</div>

---

PawCommander brings a familiar two-pane workflow to a calm, colorful desktop app. Keep a project on one side and its destination on the other. Browse with tabs, preview a file, connect to a server, and get on with your work.

![PawCommander 0.5.0 on macOS showing an illustration grid, a second pane in list view, and an image preview](docs/images/workspace.png)

<p align="center"><sub>Catppuccin Frappé · Grid and list views · Image preview · Demonstration files</sub></p>

## Make room for your files

| A comfortable workspace | Useful tools, close at hand |
| --- | --- |
| **One pane or two.** Independent tabs, list and grid views, breadcrumbs, bookmarks, and folder history. | **Local files + SFTP.** Browse servers in either pane and copy files and folders between locations. |
| **See before you open.** Use Quick Look from either pane, a search result or the flat file view on macOS. | **Find your way.** Filter a folder, [search names](docs/USER_GUIDE.md#search-and-zed) across local or SFTP subfolders, or search file contents locally. |
| **Move naturally.** Multiple selection, file clipboard, drag and drop, and keyboard shortcuts. | **Keep track of transfers.** Background operations, copy progress, conflict choices, and free-space checks. |
| **Choose your mood.** All four Catppuccin palettes, system appearance, and English and Russian UI, with Czech on macOS. | **Open in Zed.** Send local files or remote text files to your editor over SSH. |

Visible local and connected SFTP folders refresh automatically. On macOS, drag local and SFTP files and folders to Finder or another app that accepts them.

On macOS, open a local shell or SSH session in the active pane's folder with the [embedded terminal](docs/USER_GUIDE.md#embedded-terminal). Connect to [SMB shares](docs/USER_GUIDE.md#smb-connections-on-macos) or [browse and download files over WebDAV](docs/USER_GUIDE.md#browse-and-download-webdav-files-on-macos).

On macOS, open **Devices → Mounted volumes…** or search for **Mounted volumes** in the command palette. The list shows available space, capacity, filesystem and connection type. Select **Open** to browse a mount, or **Eject…** to confirm removal of an external disk or disk image. Wait for running and queued PawCommander file operations to finish before ejecting. Use **Refresh** to update the list after connecting a disk.

On macOS, **Settings → Advanced → Transfer settings…** lets you save appearance, keyboard shortcuts, and general copy preferences to a versioned JSON file. Pick an existing settings file to see the proposed changes, then select **Apply settings**. Connection profiles, private keys, passwords, bookmarks, history, and local commands stay on the original Mac.

On macOS, right-click a local file and choose **Preview with an extension…** to run a compatible read-only viewer. The built-in line counter works on text, Markdown, logs and CSV. Install compatible WebAssembly viewers under **Settings → Tools → Viewer extensions…**. [Build a viewer extension](docs/viewer-extensions.md)

On macOS, **Settings → Advanced → Diagnostic report…** prepares a local text report with the app version, macOS version, architecture and an error summary. Select **Add error details** to include recent messages. Review and edit the text before you save it to a file.

On macOS, **Settings → Transfers → Crash recovery** lists interrupted copies and copy-based moves of local and SFTP files and folders. PawCommander checks the source, destination and partial copy before continuing. For folders it keeps verified children and writes the remainder of incomplete files. **Check and resume move** verifies the full copy before removing the original. If an interruption leaves the intact original in a temporary folder, PawCommander checks it and finishes the move using the published copy. If verification fails, the files remain available for inspection.

On macOS, a local Git working tree shows its branch beside the folder path. The current folder marks modified (`M`), untracked (`?`) and ignored (`!`) entries. Git status refreshes in the background without writing to the repository.

On macOS, **Settings → Tools → External editors** sets separate commands for local files and SFTP working copies. Choose **Open in external editor** from a file's context menu. For SFTP, save the working copy in your editor, then choose **Save to server** in PawCommander. If the server file changed, PawCommander keeps both versions. **Show in Finder** reveals the copy under `~/Library/Application Support/PawCommander/Editor Copies`, where it stays after the edit session ends.

Use the arrow beside the breadcrumbs to type a path. Folder suggestions work for local paths and connected SFTP servers. Use Up or Down to select a suggestion, Tab to complete the path, Enter to open it, or Esc to return to the breadcrumbs.

Open **Go to Folder** from the sidebar or command palette, or press `Ctrl+Shift+J` (`Cmd+Shift+J` on macOS). Type part of a folder name or path to search your last 128 distinct visited folders. Results rank by match quality, recency, and visit frequency. Select a folder to open it in the active pane.

Right-click a tab to pin, unpin, or duplicate it. Drag tabs to rearrange them or move them between panes. Pinned tabs stay at the start of each pane and must be unpinned before closing. Press `Ctrl+Shift+T` (`Cmd+Shift+T` on macOS) to reopen the most recently closed tab in the active pane during the current session.

On startup, PawCommander restores both panes, the active tabs, sorting, navigation history, and scroll positions. An unavailable folder stays in its tab so you can retry or navigate elsewhere while using the other pane.

In the sidebar, use **Save folder pair…** to give the two current folders a workspace name. Select the name to open the pair in both panes, or use its **…** menu to rename or remove it. SFTP workspaces remember the server and folder, including the key-file reference when used. Manage credentials through the SFTP connection dialog.

In **Favorites**, choose a bookmark’s **…** menu to change its name or group, reorder it within its group, or assign an available `Alt+1` through `Alt+9` shortcut. The shortcut opens the bookmark in the active pane.

## Get started

**PawCommander is an early release.** macOS is the primary development platform. Linux and Windows have platform-specific implementations and CI checks; desktop integration on those systems still needs broader testing. Feedback and reproducible bug reports are welcome.

### Download for Mac — no build tools needed

**[Download PawCommander 0.5.0 Preview for Apple Silicon](https://github.com/starPaw/pawcommander/releases/download/v0.5.0/PawCommander-0.5.0-macOS-arm64.zip)**

1. Download the ZIP and both checksum files from the [release page](https://github.com/starPaw/pawcommander/releases/tag/v0.5.0). [Verify the signature](docs/MACOS_INSTALL.md#verify-the-download), then unzip the archive.
2. If you're upgrading from an earlier preview, finish any transfers and quit PawCommander. Drag **PawCommander.app** into **Applications** and replace the old copy if prompted.
3. Open PawCommander.

Version 0.5.0 is the first preview with Sparkle. After this manual installation, PawCommander checks for updates in the background, asks for your approval and waits for file operations to finish before restarting. You can also choose **PawCommander → Check for Updates…**. [What's new in 0.5.0](docs/releases/0.5.0.md)

In **Settings → General**, you can keep transfers running in the [menu bar](docs/USER_GUIDE.md#menu-bar-access-on-macos) after closing the window. [Usage statistics](docs/USER_GUIDE.md#updates-and-usage-statistics-on-macos) are optional and off by default.

The binary targets **Apple Silicon (M-series), macOS 11 or later**. Intel Macs, Windows, and Linux currently use the source build below.

This preview has an ad-hoc signature and is **not Apple-notarized or Developer ID signed**. If macOS blocks the first launch because the developer cannot be verified, follow [Apple's instructions](https://support.apple.com/en-us/102445): after attempting to open it, go to **System Settings → Privacy & Security → Open Anyway** if you trust the download. See the [installation guide](docs/MACOS_INSTALL.md) for checksums and details.

### Build from source

Build from source using [Rust and Cargo](https://www.rust-lang.org/tools/install). The repository pins Rust **1.100.0** with the **2024 edition** and its dependencies.

### 1. Install build prerequisites

<details>
<summary><strong>macOS</strong></summary>

Install Apple's command-line developer tools:

```sh
xcode-select --install
```

</details>

<details>
<summary><strong>Ubuntu / Debian</strong></summary>

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config perl \
  libx11-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libegl1-mesa-dev libgl1-mesa-dev libssl-dev
```

A graphical desktop with OpenGL is required. Saving SFTP keys also requires a running Secret Service session.

</details>

<details>
<summary><strong>Windows</strong></summary>

Install Rust with the MSVC toolchain, Visual Studio Build Tools with **Desktop development with C++**, and Perl available in `PATH` for the bundled OpenSSL build.

</details>

### 2. Build and run

```sh
git clone https://github.com/starPaw/pawcommander.git
cd pawcommander
cargo run --release --locked
```

Pass a folder to open it directly.

```sh
cargo run --release --locked -- "/path/to/folder"
```

On macOS, the executable also accepts `open`, `workspace` and `search` commands. See the [terminal usage guide](docs/USER_GUIDE.md#launch-from-terminal-on-macos).

### 3. Make a macOS app

```sh
bash scripts/build-macos.sh
open dist/PawCommander.app
```

Drag `dist/PawCommander.app` into Applications if you want to keep it there. The bundle is built for your Mac's architecture and uses a local ad-hoc signature. It is **not Apple-notarized or Developer ID signed**.

## A few shortcuts to settle in

On macOS, choose **Help…** from the toolbar gear menu to learn how to use both panes and search for actions with your current shortcuts. **Open Command Palette** carries your search over so you can run a command.

Open the settings window with `Cmd/Ctrl+,` or choose **Settings…** from the toolbar gear menu. Use **General → Keyboard Shortcuts** to customize them or select the Commander profile.

`Cmd/Ctrl` means Command on macOS and Control on Linux / Windows. Some Mac keyboards also require `Fn` for function keys.

| Action | Shortcut |
| --- | --- |
| Show / hide the second pane | `F3` |
| New / close tab | `Cmd/Ctrl+T` / `Cmd/Ctrl+W` |
| Enter a path | `Cmd/Ctrl+L` |
| Filter this folder | `Cmd/Ctrl+F` |
| Search names and contents | `Cmd/Ctrl+Shift+F` |
| Preview a selected search result | `Cmd/Ctrl+Y` |
| Search and run commands | `Cmd/Ctrl+Shift+P` |
| Copy / cut / paste | `Cmd/Ctrl+C` / `X` / `V` |
| Create a folder | `Cmd/Ctrl+Shift+N` |
| Rename | `F2` |
| Local file properties | `Alt+Enter` |
| Refresh | `F5` |

See the [user guide](docs/USER_GUIDE.md) for SFTP setup, clipboard behavior, drag and drop, previews, and all shortcuts.

## Know the edges

- **Transfers are not backups.** Local copying does not preserve every OS-specific attribute, ACL, Finder tag, or hard-link relationship. SFTP copying supports regular files and folders, with more limited metadata preservation.
- **Optional copy verification.** Enable **Settings → Transfers → Verify copies (SHA-256)** to read back staged regular files before publication. It is off by default and captured per queued copy. Verification failure preserves the source and existing destination. Rename moves do not use this check.
- **Remote deletion is permanent.** Local deletion uses the system trash; SFTP deletion requires a separate permanent-delete confirmation.
- **The optional `locate` mode uses a local index.** Results can be stale when the external index has not been refreshed.
- **SFTP verifies server keys before authentication.** Load connection details from SSH config. On macOS, a single `ProxyJump` host can forward the connection to the target. Transfers require server free-space reporting.

Details about transfer recovery and platform differences live in the [user guide](docs/USER_GUIDE.md).

## Help shape PawCommander

Try it on your everyday folders, tell us where the workflow feels rough, or help test a platform. Small, focused contributions are welcome: fixes, documentation, translations, and clear bug reports all help.

Read [CONTRIBUTING.md](CONTRIBUTING.md) to build and check a change. For sensitive reports, use [SECURITY.md](SECURITY.md).

## Built with good company

[Rust](https://www.rust-lang.org/) · [egui / eframe](https://github.com/emilk/egui) · [Catppuccin](https://github.com/catppuccin/catppuccin) · [ssh2-rs](https://github.com/alexcrichton/ssh2-rs)

Inspired by the two-pane workflows of classic file managers and KDE Dolphin. PawCommander is an independent project.

**[MIT licensed](LICENSE).** Free to use, modify, and share.
