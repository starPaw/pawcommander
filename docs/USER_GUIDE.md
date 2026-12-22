# PawCommander user guide

[← Back to the README](../README.md)

## Your workspace

Choose **Settings…** from the toolbar gear menu or press `Cmd/Ctrl+,` to open the settings window. The gear menu also lets you toggle **Hidden files**, open the **Command Palette** for file actions, and access **Help…** on macOS. In Settings, press `Cmd/Ctrl+F` to find controls by section, label, or choice such as **Latte**. Edit the matching controls directly. Press `Esc` to clear the query and again to close Settings. Use **Tools** for editors and external tools. On macOS, **Advanced** lets you transfer settings and create a diagnostic report.

Use one pane for browsing or enable **Dual pane** (`F3`) to keep two locations open. The accent outline marks the active pane. Drag the divider to resize the panes or double-click it to make them equal. Drag the right edge of the sidebar to adjust its width. Each pane has its own tabs, history, filter, sort order, and list/grid view. Drag a tab to reorder it or move it to the other pane. Moving the last tab opens a home tab in its place.

On macOS, right-click a tab and choose **Tab groups…**. You can also use the command palette (`Cmd+Shift+P`) or assign a shortcut in Settings. Create a group, name it, choose a color and check the tabs to include. **Save** applies all changes in that pane. Reopen the editor to rename a group, change its color or move tabs between groups. **Ungroup** keeps every tab open. Empty groups disappear when you save. Group names, colors, membership and collapsed state are restored with the session.

Click a colored group header to collapse or expand it. The active tab stays visible. Pinned tabs remain first, so a group with both pinned and ordinary tabs has a header in each section. Both headers control the same group. Drop a tab on a group header or between two members to join the group. Drag a tab outside its group to leave it, or use **Remove tab from group**. Groups belong to one pane. When moving a tab to the other pane, drop it on a group there to join it.

On macOS, choose **Save workspace…** under **Workspaces** to save both sets of tabs, groups and colors, collapsed groups, pinned tabs, active tabs and pane, filters, views, scroll positions, the pane layout and preview visibility. The dialog also lets you include the last confirmed local zsh folder. Workspace names share a list with folder pairs. Use **Save folder pair…** when you only want the current two folders.

Select a saved workspace and confirm **Restore workspace** to replace the open tabs. Only visible tabs start reading their folders. Other tabs load when you select them. A missing folder shows its normal read error. The saved views apply separately to each tab until you navigate away. Opening an older folder pair still navigates the two current tabs and keeps the others.

Restoring a workspace leaves an existing terminal open and turns off its link to the pane. No shell is started and no commands are replayed. Choose **Show terminal folder** from a saved workspace’s **…** menu to open its saved path in a file pane. Snapshots include the filter text and paths you see. They omit shell input, account credentials and navigation history.

On macOS, open two local or SFTP folders, then select the chain button beside **Dual pane** or run **Link pane navigation** from the command palette. Those folders become the two starting points. Open a subfolder on either side to follow the same relative path on the other side. Back, Forward and Parent work in both panes. If the matching folder is missing, its pane shows the read error. Go back or up to return to a matching pair. Linking only changes what you browse and never creates folders or synchronizes files.

Use the same button or command to unlink. Leaving either starting folder, opening an archive, switching to another tab or workspace, or hiding the second pane also ends the link. Links last only for the current session.

On macOS, type the first letters of a file or folder name in the active file pane to select it and scroll it into view. Continue typing to narrow the match, or pause for a second to start a new prefix. Matching ignores case and follows the displayed order. Press `Enter` to open the selected item.

In **Settings → Panes**, choose **Side by side** or **Top and bottom** under **Pane layout**. Drag the divider to resize the panes. The **Sidebar** button on the toolbar hides or shows the sidebar. PawCommander remembers the layout, the divider position for each orientation, and sidebar visibility.

PawCommander remembers view changes for each folder. Use the pane controls to choose List or Grid and change sorting. Open **Settings → Panes** to adjust density, sorting and hidden file visibility for the active folder. Returning to a folder restores its saved choices, even from the other pane.

Open **Settings → Panes → List columns** to show or hide columns, set widths, and reorder optional columns. Name stays first. The list scrolls horizontally when the configured columns exceed the pane width. Permissions and numeric owner IDs are available for Unix and SFTP entries that supply them. Windows local entries show a dash for those fields. SFTP creation dates also appear as a dash.

In **List**, click a folder's triangle to see its contents below it. Expand several folders or follow a branch deeper without changing the tab's path or history. Double-click the name or press Enter to open the folder. Each group of siblings uses the current sort order. A filter keeps the parents of matching rows visible. Group selection skips parents shown only for context.

With the file list focused, press Right to expand a folder or go to its first visible child. Left collapses a folder or moves to its parent row. Custom shortcuts take precedence. Up, Down and Shift ranges follow the visible rows. Collapsing a branch clears selections inside it and returns focus to the folder if needed. When a folder and its descendants are selected together, file operations process the folder once.

Expansion is local to the tab and resets on navigation or switching to Grid or Column view. It works in local folders and connected SFTP sessions. Archive members, symbolic links and macOS apps have no disclosure triangle. **Refresh** rereads open branches. If a folder cannot be read, use its retry icon after restoring access.

Open **Folder tree** in the sidebar to browse the active pane's filesystem or connected SFTP server. The tree highlights the current folder and reads subfolders as branches expand. Select a folder name to open it in the active pane. Use **Refresh** on the toolbar to reload expanded branches.

Choose **Column view** in the pane controls to browse the current folder alongside up to two of its ancestors. Use Up and Down to select a row, Right to enter a selected folder, and Left to go to its parent. Select a sibling folder in an ancestor column to jump to it. Scroll horizontally when the columns exceed the pane width.

On macOS, `.app` bundles show their system icons in List, Grid, and Column view. Double-click an app, press Enter, or choose **Open** to launch it. To browse the files inside the app, right-click it and choose **Show Package Contents**.

Click a breadcrumb to navigate, or press `Cmd/Ctrl+L` to enter a path. The address editor offers folder completion. `Enter` opens the entered path; `Esc` returns to breadcrumbs. Use the sidebar for common folders and bookmarks.

Choose a language under **Settings → General → Language**. PawCommander defaults to English and saves your selection. On macOS you can choose **English**, **Русский**, or **Čeština**. File lists and properties use the selected language for dates, numbers, and sizes. Enter search filter dates as `YYYY-MM-DD`.

Choose Latte, Frappé, Macchiato, or Mocha under **Settings → Appearance**. System appearance switches between Latte and Frappé.

Opening a local or SFTP folder shows entries progressively while **Reading folder…** remains visible. File metadata is read in the background. Navigating away, refreshing, or closing the tab cancels the previous read between filesystem or SSH calls; an already blocked call must finish or time out first. If a read fails after showing entries, the partial listing stays visible with an error. Refreshing a previously complete listing replaces it as a whole. Large folders reuse the current filtered and sorted view between updates. The loaded listing stays in memory, so usage grows with the number of entries and the length of their names.

Visible folders refresh in the background after the previous read finishes: approximately every two seconds locally and every ten seconds for SFTP. Selection is retained by path; filters, sorting, and scroll offsets are preserved. Hidden panes and inactive tabs are not polled. SFTP polling uses an existing authenticated session and skips a busy refresh or unavailable session without clearing the listing or prompting for credentials. Automatic refresh pauses during file operations and dragging. Large or slow folders may take longer. Use `F5` to refresh manually. The selected local file's preview reloads when observed metadata changes; this is not a content watcher.

## Launch from Terminal on macOS

Run the `pawcommander` executable from the app bundle at `/Applications/PawCommander.app/Contents/MacOS/pawcommander` or from your source build. Use the examples below if the executable is on your `PATH`.

```sh
pawcommander --help
pawcommander open "$PWD"
pawcommander workspace "My project"
pawcommander search '*.rs' "$PWD"
```

`workspace` takes the saved name of a folder pair or a full workspace and opens it directly. `search` opens a file name or mask search in the given folder or, by default, the shell's current directory. Quote names and paths containing spaces, and put `--` before operands that start with a dash. A lone folder path is also accepted, and a launch with zero arguments restores the saved session.

The `open`, `workspace` and `search` commands create a window with a temporary copy of saved settings. Changes to its settings and saved workspaces last for that window. The terminal process waits until the window closes.

Exit status `0` means help displayed or the window closed normally. `1` reports settings or startup errors, `2` reports invalid arguments, and `3` reports an unavailable folder or workspace.

## Apple Shortcuts on macOS

Bundles built with the App Intents tools in Xcode include two read-only actions for macOS 13 or later. Open the app once, then search for PawCommander in the Shortcuts action library.

- **Calculate SHA-256 with PawCommander** accepts one file and returns its lowercase hexadecimal checksum as text.
- **Compare Files with PawCommander** accepts two files and returns a Boolean indicating whether the SHA-256 digests match. Use the result as a condition in your shortcut.

Choose regular files up to 2 GiB each. A missing, changed or unreadable file can stop the action. The extension cannot use saved SFTP connections and does not change sources. It reads the content passed by Shortcuts, which may be a temporary copy provided by another app. Names, file permissions and tags are outside the comparison.

## Local Git branches on macOS

In a local working tree, click the **Git · branch** label beside the folder path. Review the repository root, current branch and commit. To make a local branch at that commit, enter its name, choose **Create branch…** and confirm. The current branch stays active. Choose **Switch…** beside a local branch, verify its name and commit, then confirm to update tracked files throughout the working tree. If your current folder disappears on the target branch, PawCommander opens the repository root.

The working tree must be clean. Save staged, modified and untracked files in Git, resolve conflicts and finish ongoing Git operations before choosing **Refresh**. A branch in use by another worktree is unavailable. The app checks repository identity and branch tips again at confirmation and refuses collisions with ignored files. Keep other editors from saving during checkout. If a filesystem failure interrupts an update, inspect your files and Git status before continuing.

Branch management uses the local Git library. It does not fetch, push, run external hooks, stash changes or force checkout. Repositories without a first commit, submodules, sparse or assume-unchanged index entries and ambiguous branch names are unsupported.

## Search archives on macOS

Select one or more local archives and choose **Search archives** in the sidebar, the context menu or the **Search files** window. Choose **Selected archives** to scan the selected archive files or **Archives in this folder** for the files directly in the current folder. Inside a ZIP or TAR, **Search files** opens archive search in the current archive folder and its descendants.

Opening **Search archives** from **Search files** uses the folder shown in the search form. When it differs from the active pane, the search ignores the pane selection.

- **Name or path** finds part of a name regardless of case. Use `*` and `?` for masks. A slash searches the full path inside the archive, as in `docs/*.txt`.
- **File text** looks for a case-sensitive phrase. **Regular expression** matches individual lines. Choose **Find in archives** or press Enter. Text results give the archive, internal path and line number. Select one to read its excerpt.
- Use **Show archive in pane** to locate the containing file. **Show inside archive** selects a member in a browsable ZIP or uncompressed TAR. If an archive changes, repeat the search. Use **Stop** or Escape to cancel.

Search reads ZIP, TAR, 7z, RAR and gzip, xz or bzip2 compressed TAR files using the codecs available on this Mac. A separate process reads each archive in memory. It never writes members to disk or searches inside nested archives. Encrypted entries can have visible names. Search skips their contents, links, special files, binary data and non-UTF-8 text. Warnings identify incomplete searches, damaged archives, unsupported methods and skipped items. Use **Check archive…** for integrity checks.

Each search scans at most 32 archives, 32 MiB each and 128 MiB of input in total. Folder discovery inspects up to 5,000 directory entries. The search budgets up to 20,000 members and 64 MiB of declared uncompressed sizes, including skipped members. Text files over 1 MiB and regular expression lines over 64 KiB are skipped. Search shows up to 250 results. Long paths, large metadata and time or resource limits can stop it earlier. The reader allows up to eight seconds per archive within a 30-second search budget.

## Convert images on macOS

Select up to 16 still images from one local folder. Choose **Convert images** from the context menu or Command Palette. PNG, JPEG, TIFF, HEIC, HEIF, BMP, GIF and WebP input depend on the codecs available on this Mac. Animated and multipage images are excluded.

1. Choose PNG, JPEG or TIFF. **Longest side** limits width or height while preserving proportions. Use a preset, enter a pixel limit, or use zero for the original size. Small pictures are never enlarged. ImageIO applies the stored orientation. Copies use 8-bit sRGB channels. PNG and TIFF keep transparency. JPEG uses adjustable lossy compression and a white background.
2. Choose **Beside originals** or **To the other pane** for a different local folder. **Estimate size** encodes in memory. Review names, dimensions, transparency, individual sizes and the estimated total. Changing a setting clears that estimate.
3. Choose **Create copies** to submit the batch to the file queue. Approve the destination separately if it is protected. A file such as `photo.jpg` becomes `photo.jpg.export.png` when exporting to PNG. No existing item is replaced. The source and encoded data are checked again before each new file is published. **Stop** keeps earlier completed copies. Check **Result history** for partial work. New copies appear in the activity feed when recording is enabled.

Each original can use up to 32 MiB, 8,192 pixels per side and 16,777,216 pixels overall. Each copy can use up to 64 MiB. The batch allows 128 MiB of originals and 128 MiB of copies. Links, unavailable locations, damaged images and conflicting names stop the batch. Conversion renders new pixels. Source metadata, color profiles and precision are not guaranteed to carry over.

## Make copies without metadata on macOS

Select local still images and choose **Copies without metadata** in the context menu or Command Palette. Select an output folder and use **Estimate size** to review names, sizes and detected categories of source metadata. The preview shows categories without exposing values. It cannot identify every source field.

**Create copies** writes a fresh PNG such as `photo.jpg.clean.png`. The process applies orientation, keeps dimensions and transparency and renders 8-bit sRGB pixels. It drops embedded metadata such as GPS, camera and EXIF fields, IPTC, XMP, comments, alternate images and source color profiles. The original, including its metadata, stays in place. The normal image export limits, protected-destination approval and refusal to overwrite apply.

The image reader reopens the encoded PNG. Before publication the queue rereads the staged file, checks its bytes and PNG checksums, allows only the header, image data and end marker, and rejects extended attributes except the system’s own `com.apple.provenance` mark, which macOS can attach to a new file. A failed check blocks that copy. Stop retains copies that have already passed verification.

The filename and visible details such as faces, addresses, captions, QR codes or watermarks may still identify people and places. Check the picture and rename the new file before sharing. The filesystem maintains normal file information such as owner and creation date. Other apps can add attributes after creation.

## Compare images on macOS

Select two local still images in one pane, or select one in each pane. Choose **Compare images** in the context menu or Command Palette. The labels A and B identify the paths and oriented dimensions. Comparison takes a read-only snapshot of the rendered 8-bit sRGB pixels. Use **Refresh** to reread both files.

- **Split view** places A to the left of the divider and B to its right. Drag the divider or change its position using the slider or percentage buttons.
- **Overlay** places B over A. Adjust the opacity of B to inspect alignment.
- **Pixel differences** highlights changed color in pink and changed opacity in purple. Blue and yellow show areas that belong only to A or B. The counter includes unequal extents and ignores hidden colors in fully transparent pixels.

The images share a top-left origin without stretching. The checkerboard shows transparency. Use **Fit**, choose **100%** for one display pixel per image pixel or zoom in to 800% and scroll. Hover for coordinates. Comparison accepts the same local still-image inputs as conversion, up to 4,096 pixels per side and the graphics device limit. **Stop** cancels reading.

## Find similar photos on macOS

Select one local photo and choose **Similar photos** in the context menu or Command Palette. Select **Reference folder** or **Other pane**, optionally include hidden files, then choose **Find similar photos**. The search reads images directly in the chosen folder and leaves originals untouched.

The results compare the reference on the left with a candidate on the right. A percentage estimates visual similarity from small, oriented previews. **Possible crop** indicates a stronger match against a portion of one image. Adjust **Minimum similarity** to filter the results. **Compare images** opens the pixel viewer and returns to the list when closed. **Reveal matched photo** selects the file in the active pane. The app rechecks both files before opening them. The viewer keeps the versions found by the search. If either file changes, repeat the search to compare the new versions. There is no automatic deletion.

The search checks whole frames and rectangular crops covering at least a quarter of the picture. Compression, resizing and modest crops can match. Rotation, filters, large edits, narrow crops and repeated backgrounds can produce misses or false positives. Even a score of 100% does not prove equal file contents. Review each match before acting.

The scan checks up to 4,096 folder entries, 64 candidate images and 256 MiB of candidate data. It observes a one-minute budget between images. The individual reader has its own timeout. The image converter’s format and size limits apply. Previews fit within 180 pixels per side and need at least 16 pixels on both sides. Symbolic links, folders and other names for the reference file are excluded from the 64 candidates. Skips and partial results are reported. **Stop** cancels decoding or scoring.

## ZIP and TAR archives

Double-click a local `.zip` or uncompressed `.tar` file, or select it and press `Enter`. PawCommander opens the archive in the current pane and reads its directory structure and metadata. **Open** in the search results pane also opens the archive in the active pane. Browse nested folders from the file list. From the archive root, use **Parent folder** to return to the folder containing the archive. Use **Back** and **Forward** to revisit locations, and **Refresh** to reread an archive after it changes.

Entries stay inside the archive while you browse. PawCommander reports unreadable archives and invalid member paths in the pane. The browser indexes up to 50,000 items, including implied folders, and supports up to 64 path levels.

Select files or folders and choose **Create archive…** from the context menu or **Create archive** from the command palette. Choose ZIP (Deflate) or TAR (uncompressed) and enter a name. The queue displays progress and lets you **Stop** the operation. The completed archive appears in the current folder, including on SFTP. Choose an unused name to keep existing files. PawCommander archives regular files and folders, including empty folders. Symbolic links and special files require a different selection.

Enter an optional password when creating a ZIP to encrypt file contents with AES-256. Entry names remain visible when browsing. Leave the password field empty to create a plain ZIP.

Inside an archive, select the entries you need and choose **Extract…** from the context menu or **Extract selected entries** from the command palette. Enter a destination or use the folder in the other pane, including an SFTP connection. For name conflicts, choose **Skip**, **Keep both**, or **Replace** for two different regular files. Folders publish as a whole after their files have been written, and existing folders can be kept under separate names. **Stop** removes the active partial output and keeps entries that already finished.

Extraction supports ZIP (Stored or Deflate) and uncompressed TAR with regular files and directories. For protected ZIP files, enter the password in the extract dialog. PawCommander reads WinZip AES and legacy ZipCrypto entries. It checks recorded sizes and authenticates AES entries before publishing them. An incorrect password leaves the affected output unpublished. Select up to 32 GiB of uncompressed data per operation. Links and special entries need a different selection. The application keeps the password in memory for the operation.

Choose **Check archive…** on a single local archive or **Check archive** from the command palette while browsing one. The queue checks the whole archive without extracting any files and lets you **Stop**. Open **Result history** for the names and reasons behind damaged or unverified entries. ZIP checks include recorded sizes, CRCs and supported encryption when you supply the password. TAR checks include header checksums and whether the entry data can be read. The TAR format has no per-file data checksum.

To edit a local ZIP or TAR, open it in a pane. Select local or SFTP files or folders in the other pane, then activate the archive pane and choose **Add from other pane…** or **Add to archive** in the command palette. The files are added to the archive folder shown in the pane. Use **Rename…** or **F2** on a single entry, or select entries and confirm **Remove from archive…**. Renaming or removing a folder includes its contents. Choosing an occupied name leaves the archive unchanged.

Edits rebuild and check a temporary archive before replacing the original. **Stop** discards unfinished work. Retained ZIP entries keep their compressed and encrypted data. When adding files to a protected ZIP, enter a password for the new files. Archives with ambiguous duplicate paths, unsupported retained ZIP methods, or sparse TAR records cannot be rebuilt safely by this editor.

## Selection, clipboard, and drag and drop

Click a row or tile to select it, use `Cmd/Ctrl` for individual additions and `Shift` for a range, or use the selection checkboxes. File commands apply to the active pane.

To hide the checkboxes in List view, turn off **Show selection checkboxes** under **Settings → Panes → List columns**.

Use the command palette to select by mask or extension, invert the selection, or restore the previous selection. A mask matches the whole name and supports `*` for any number of characters and `?` for one character. Extension matching uses the final extension. Matching ignores case. These commands work on visible entries in the active tab. You can restore the previous selection once after applying a rule, inverting, selecting all, or clearing with Esc. Restore uses available metadata to keep matching entries in the current folder. On macOS it also checks the filesystem identifier of regular local files.

Copy and cut local files to the system clipboard with `Cmd/Ctrl+C` / `X`; paste with `Cmd/Ctrl+V`. If the OS clipboard is unavailable, PawCommander reports it and falls back to its internal clipboard. SFTP sources use the internal clipboard.

- **macOS:** copy with `Cmd+C` and move at the destination with `Option+Cmd+V`, including between Finder and PawCommander. A cut inside PawCommander can also be moved by ordinary paste inside PawCommander.
- **Windows:** Explorer and PawCommander exchange local file paths and copy/move intent. Virtual items without local paths are not supported.
- **Linux:** Nautilus and Dolphin clipboard formats are supported. X11/XWayland needs an accessible clipboard; Wayland requires `ext-data-control` or `wlr-data-control`. Keep PawCommander open until the receiving app has pasted.

On macOS, file paste starts when `V` is pressed; you can release `Cmd` and `Option` in any order. Text fields keep the usual `Cmd+C`, `Cmd+X`, and `Cmd+V` behavior.

Drag a selection onto a folder, pane, tab, or breadcrumb. Internal drops copy by default; holding `Shift` moves local items or items within the same SFTP connection. Cross-connection and local/remote drops copy only. `Esc` cancels an internal drag.

Incoming drops from a system file manager always copy. To drag local files into another application, drag the selection across the window edge. Outgoing native drags offer copy on macOS, Windows, Linux X11 and Wayland; the receiving app may copy, open or attach the files. Shift does not authorize an external move. Press Esc to cancel. Returning an outgoing Windows/Linux drag to PawCommander cancels that handoff; start a new internal drag to transfer between panes. The receiving app handles its own conflicts and copy progress for local items.

On macOS, drag SFTP files and folders to Finder or another app that accepts file promises. PawCommander starts downloading when the destination accepts the drop and requests the item. Use the operation panel to pause or stop the download and check **Result history** for errors. PawCommander leaves existing files in the destination in place and publishes each new item when its download is complete. Recoverable downloads appear in **Settings → Transfers → Crash recovery**.

Wayland outgoing drag uses the window's active pointer press and requires `wl_data_device_manager` version 3. It does not require the clipboard's data-control extension. Wayland clipboard copy/cut/paste separately needs `ext-data-control` or `wlr-data-control` as described above.

## Paste as file on macOS

Choose **Paste as file** from the command palette to capture one clipboard item in the active local or SFTP folder. Save plain text up to 4 MiB as a UTF-8 TXT or Markdown file. PNG, TIFF and JPEG clipboard images become PNG files. Image limits are 128 MiB of input, 16,384 pixels per side, 32 megapixels and 32 MiB for the resulting PNG.

Check the destination and file name, then select **Create**. An occupied name keeps the draft for another attempt. The dialog keeps its original snapshot if the clipboard changes later. Use regular Paste for files copied in Finder.

## Menu bar access on macOS

In **Settings → General**, enable **PawCommander in the menu bar**, or run **Toggle menu bar icon** from the Command Palette. A paw icon appears while PawCommander is running. The number beside it counts active and queued transfers. **Show PawCommander window** brings the main window back even if it is minimized or hidden.

- **Favorites** opens a saved folder. **Show all favorites** reveals the full section in the sidebar.
- **Recent files** shows successful local file opens recorded while the Activity feed is enabled. Choose a file to select it in its folder. This never launches the file. Turning recording off hides this list. Older activity entries that did not distinguish file opens from folder visits remain available in the Activity feed.
- **File shelf** opens the current shelf or selects an item in its folder. The first three lists show up to twelve entries each.
- **Transfers** counts all active and waiting transfers. It shows up to twelve rows, with active and paused jobs first, including transfer and verification progress. Choose a row or **Show queue in window** to see the full queue in the main window. Use **Result history** to review finished jobs.

The menu reads existing application state. It creates no history of its own. While you are choosing an item the menu keeps the list steady. Reopen it for the latest progress. Navigation respects open dialogs and rechecks the selected entry before switching folders. **Hide menu bar icon** removes it and saves that preference. With **Keep running in the menu bar when the window closes** enabled, the close button hides the window and transfers continue. Use **Show PawCommander window** to return, or **Quit PawCommander** to exit.

## Updates and usage statistics on macOS

Builds distributed with Sparkle check for updates in the background. You can also choose **PawCommander → Check for Updates…**. Sparkle asks before installing. After you accept, PawCommander waits for file operations and queued transfers before allowing the installer to restart it. A paused transfer or a conflict can keep the update waiting until you resolve it.

The update server counts successful Sparkle checks even when usage statistics are off. It converts the source IP to a keyed label and keeps daily counts by label and app version for 30 days. These counts contain no raw IP addresses or installation IDs.

When available, **Settings → General → Share usage statistics** is off by default. With your consent, PawCommander sends a random installation ID and the app version at most once per day of use. The count represents participating installations. Turning the option off stops reports and removes the local ID. Update checks are independent of this preference.

## Activity feed on macOS

Open **Activity feed** in the command palette with ⌘⇧P. Recording is off by default. Choose **Start recording** to keep a local timeline. Type part of a path or action to filter the list. **Show in pane** opens the containing folder and selects the recorded path. It never launches a file or repeats an operation. A path may have changed since it was recorded.

To collect work across subfolders, open the project folder in the active pane. Choose **Activity feed → By project → Use current folder as project**. You can mark up to 16 folders. A path belongs to its closest marked ancestor. Other paths are grouped by containing folder. Removing a project changes the grouping and keeps the events.

The feed shows folder visits after reading the folder, successful file handoffs to macOS or Zed, file and folder creation, archive creation and edits, renames, copies, replacements, moves, restored local versions, new copies from Time Machine and confirmed undo operations. Transfers use the actual destination after conflict resolution. Successful items in a partly completed operation remain visible. Background refreshes, system-wide activity, shell commands, changes made in other applications and SFTP paths are excluded.

The local app profile holds up to 200 events with timestamps, action types and file paths, including original paths for moves and renames. Names and folder paths may be sensitive. **Stop recording** keeps the existing events. **Clear activity** asks for confirmation, then removes all events and project labels. It preserves the recording setting. These controls affect only the feed. Operation results, recovery records and folder history are separate.

## File shelf on macOS

Select local or SFTP files and folders and choose **Add to shelf** from the context menu or command palette. Repeat in other folders. Choose **File shelf** in the command palette to hide or show the list for this session. Removing a reference or clearing the shelf leaves the originals in place. If names overlap or the list contains a folder and its descendants, remove conflicting entries first.

Navigate to the destination and choose **Copy here**, **Move here…** followed by **Confirm move**, or **Create archive…**. The shelf stores paths and reads the files when the job runs. Existing transfer rules apply. Successfully moved items leave the shelf. Skipped and failed items stay on it. Copying or archiving retains the references.

## Project templates on macOS

In a local folder, choose **Project templates** in the Command Palette. Enter the project name. The starter tree includes a source folder, a README and a dated note. Select a folder and choose **Add folder** or **Add text file**. Selecting a file adds a sibling. Edit a folder name to rename its entire branch. **Remove from tree** asks before removing a branch from the draft.

Use `{name}` for the project name and `{date}` for the displayed local date in YYYY-MM-DD format. Both work in the root name, every child name and UTF-8 file contents. Write `{{name}}` or `{{date}}` to keep a literal placeholder. Use a single component per name. Paths, dot components and names that collide after expansion, case folding or Unicode normalization are rejected.

**Save template** stores the title and unexpanded tree locally in plain text. Leave out credentials. The current project name is separate. **Open template** restores a saved tree. Replacement and deletion require confirmation. Up to 16 templates can share 1 MiB. A tree can have 128 items including its root, 16 levels below it, 64 KiB per file and 256 KiB overall.

**Preview project** checks the destination and displays the actual names and contents. **Create project** queues the reviewed tree. PawCommander writes and verifies the tree privately, then publishes the new root without replacing an existing entry. Stop before publication cancels the whole project. After publication the complete folder remains. If the destination changed or another item took the name, resolve that conflict and preview again.

After you queue a project with an unsaved template, reopening **Project templates** brings back the draft and project name in the current folder. This also works if you stop the job. Check the destination and preview again. Save the template explicitly to keep it after quitting.

## Share or AirDrop on macOS

Select local files or folders in the active pane. Choose **Share or AirDrop…** from the selection’s context menu or **Share or AirDrop** from the command palette. PawCommander checks all visible selected items together. After preparing the file URLs it rechecks the identity, metadata and access of each selected item. If either check finds a missing or unreadable item, a symbolic link, a special file or a change to an item, the whole request stops. This check covers the selected entries only. It does not scan the contents of selected folders. Archive members and SFTP items must be copied to a local folder first.

The native menu shows the selected count. On macOS 13 or later, choose the system **Share** item to browse providers. Older versions list the available system services directly. Choose **AirDrop…** explicitly to bring up Apple’s recipient chooser. If AirDrop cannot handle the selection its menu entry is disabled. A service may have no reachable recipients even when it is available. You can dismiss the menu with Escape or **Cancel**. Use the system’s cancel control after entering a service.

The provider receives file URLs for the originals. Files can still change after each item’s final check. The macOS sharing extension controls when it reads the originals and sends them. PawCommander cannot prevent later changes or verify which version the extension reads. Keep the files and folders unchanged while choosing a service and until sharing finishes. The provider controls network access, recipients and any final confirmation. Finishing the service does not confirm delivery. PawCommander does not select recipients, retry a failed operation, upload items on its own or record a sharing history.

## Suggest names from PDF contents on macOS

Review the suggested names for private information. OCR, local summaries and name suggestions refuse pages with pending PDF redactions. Other annotations can cover text that remains readable in the underlying document.

Select several files in a local folder, press F2, switch to **Name table** and choose **Suggest PDF names…**. Only PDFs are considered. PawCommander reads up to the first three pages of each document on your Mac. It prefers embedded text and uses Apple Vision on pages that have no usable text layer. No document, search phrase or suggested name is sent to a remote service.

The proposed format is `Invoice - 2025-03-21 - North Bay.pdf`. The app looks for a recognized document heading and explicitly labelled dates and organizations in English, Russian or Czech. Dates must use a supported, unambiguous calendar format. The app skips missing or conflicting fields. It does not derive dates from file timestamps or guess organizations from the existing filename. OCR language support depends on this Mac. Review the original text, especially before relying on numbers or company names.

Hover over a field to see its source line. **Select complete suggestions** picks fully read results with all three fields and no prior manual edit in the table. Select other proposals individually with **Use name**. **Stop** or **Back to table** leaves the existing names unchanged. **Use selected names** puts the chosen suggestions in the editable table. Nothing is renamed until you choose **Preview names**, resolve conflicts and confirm the batch. If a PDF changes, generate fresh suggestions or reset the names. The normal batch rename safeguards and Undo apply.

## Memory card import on macOS

Open the card or its `DCIM` folder in the active pane. Open the root of your photo library in the other pane. Choose **Import from memory card…** in the Command Palette, enter an event name, then click **Review import**. Both folders must be local and neither can contain the other.

The preview groups RAW, JPEG and XMP files by photo set and shows **event / shooting date / camera / original name**. For example, `Camp/2024-06-18/Nikon Z 6/DSC_0312.NEF`. The app reads up to 8 MiB from the JPEG header and then the RAW header if needed. Missing EXIF fields use the original file's local modification day and the folder `Unknown camera`. The preview identifies these fallbacks.

A SHA-256 comparison checks images against regular files of matching sizes in the library and other sets in this plan. The scan skips PawCommander temporary transfer directories so an interrupted copy cannot count as a completed import. A renamed file can be found even under a different event or extension. Keep using the same library root to find previous imports. No persistent index is created. When the same JPEG appears twice on the card, a RAW + JPEG pair takes priority over a single JPEG with extra XMP files. A partial match skips the whole set to avoid separating companions. Review skipped sets and keep the card until you have checked all unique originals and sidecars. Changes to XMP alone do not trigger another import. Ambiguous sets, empty images, occupied names and links are skipped. The scan stays on each selected volume, skips hidden card folders, and stops on inaccessible directories. Limits are 4,096 sets, 100,000 entries per tree and 24 folder levels.

**Import new sets** confirms only the new sets. The queue checks both trees again, requests separate approval for protected destinations and verifies every staged copy with SHA-256. It checks for new companions again before and after publishing each set. It never replaces existing files or deletes originals. If stopped, completed sets and newly created folders can remain. Review the same library again to skip finished sets safely.

## Photo sets on macOS

Open a local folder and choose **Photo sets…** in the Command Palette. Files in the current folder with the same base name appear together. For example, `DSC_0312.NEF`, `DSC_0312.JPG`, `DSC_0312.xmp` and `DSC_0312.NEF.xmp` form one set. Selecting any member in the pane preselects the whole available set for review. A standalone RAW or JPEG is allowed. Links, orphan sidecars, hidden files and ambiguous matches are excluded.

Choose **Copy to other pane** for a different local folder, or **Rename in place** for the originals. Edit one shared name per set. Original extensions, including double sidecar suffixes, retain their spelling. **Review photo sets** shows each old and new filename. Resolve all conflicts before confirming. An existing set with the same base name blocks a merge even when its extensions differ. Names cannot be swapped or changed only in case. A single plan accepts up to 4,096 sets from a folder with at most 100,000 entries.

The queue rechecks membership, source versions and destination names after confirmation, including after any protected-folder prompt. A copy verifies each file with SHA-256 in private staging. It checks both folders for new companions before and after publishing each set. Cleanup removes only the staged copies that still match the files PawCommander created.

**Undo** restores one renamed set at a time. A changed or missing member, a new companion or an occupied original name blocks the entire set. Resolve the conflict before retrying. Stopping can interrupt staging or preflight. Once a rename begins, PawCommander finishes or rolls back that set before stopping. Earlier completed sets remain in place.

If a late conflict prevents a safe rollback, inspect both folders and Result history. A partial set cannot be restored automatically. Separate filesystem renames cannot make the full set atomic across a crash.
## Batch rename

Select at least two files or folders in one local or SFTP directory and press `F2`. Edit the template and choose **Preview names** to compare the current names with the proposed ones. **Rename** becomes available when the preview contains a change and all proposed names are valid and free.

Use `{stem}` for the base name, `{ext}` for the extension including its dot, and `{n}` for a counter in the displayed selection order. Set the starting number and minimum digits for zero padding. For example, `photo-{n}{ext}` with three digits produces `photo-001.jpg`. The optional regular expression applies to the base name before the template. Use replacement groups such as `$1`, and double braces to include literal braces. Batch rename uses UTF-8 names. For folders, `{stem}` is the entire name.

Existing names, including names held by other items in the selection, and colliding proposals block the batch before it starts. **Stop** or `Shift+Esc` stops between changes. After a stop or partial failure, **Result history** shows the confirmed renames and the remaining items. Use **Undo changes** in the same session to restore confirmed renames when their original names are still free and the renamed items can be verified.

### Name table and CSV on macOS

Select at least two items in the same folder and press `F2`. Choose **Name table** and edit the new names individually. To start from a template, choose **Preview names** in **Template**, then **Edit preview in table**. **Reset names** discards the table edits. Current names identify the selected files and stay fixed.

For a CSV import, choose a local file with **Choose CSV…** or enter its path. A relative path starts in the selected local folder. For SFTP selections use an absolute local CSV path. Enable **First row is a header** if needed, then choose **Import CSV**. A UTF-8 file may start with a BOM. Supply two comma-separated, single-line names per record, current name first. Enclose commas in double quotes and double any literal quotation mark.

```csv
"photo, 01.jpg","Praha, 01.jpg"
notes.txt,"Проект ""Лето"".txt"
```

Rows can be in any order. Matches are case-sensitive and use canonical Unicode equivalence. Blank lines are ignored and unlisted rows retain their current edits. A malformed record, unknown name, ambiguous match or repeated source rejects the entire import. Input is limited to 4 MiB and 4096 bytes per name. Names are literal, including `{n}` and `$1`. No template expansion runs on imported data.

Choose **Preview names** after the last edit. Inspect row errors, correct any collisions and preview again. **Rename** uses the normal batch operation, including protection prompts, SFTP write restrictions, Stop and session Undo. Cancelling the dialog before applying leaves the filesystem untouched.

## Copying, moving, and conflicts

The operation panel shows the current item, elapsed time, and, when available, copied bytes, speed, and an estimate for the current file. Browsing remains available. On macOS, two independent transfers can run together. Other file operations run one at a time. Further copies, moves, folder creation, renames, and deletions join a FIFO queue with room for 100 pending jobs. Expand **Queued** in the footer to inspect the order, move a pending job earlier or later, or **Remove from queue** before it starts. Removing a pending job makes no filesystem changes and creates no result-history record.

Choose **Pause** during a local or SFTP copy or move. The footer shows **Pausing transfer…** until the worker reaches a safe point, then **Transfer paused** with the current item and byte count. An in-flight I/O call or final publication can finish first. **Resume** continues from the current position within the same session. **Stop** or `Shift+Esc` also works while paused and cleans up the unfinished temporary copy. The paused transfer keeps its active slot.

Open **Settings → Transfers → Transfer speed…** or choose **Speed…** in the active operation panel. Enter a global limit and optional limits for individual SFTP connections in KiB/s. Use `0` for unlimited. **Save** updates running transfers from their next block and applies to later transfers. The worker uses the lowest applicable limit. SFTP limits apply to the server, port and user. Copying within one SFTP connection uses its budget in both directions. A remote copy verification read uses the destination's limit and the global limit.

Jobs keep the source paths, destination, and action captured when submitted. Changing tabs or clipboard contents does not retarget them. Paths and conflicts are checked when each job starts, so a preceding job can create a destination or cause a later source to disappear. Queued work is not a snapshot or a reservation against other applications. Writes to overlapping paths wait for each other. See [parallel transfers on macOS](#parallel-transfers-on-macos) for details. Dragging files to another application remains unavailable during file operations.

The queue automatically starts its next job as soon as its resources and an active slot are available. The preceding result stays visible until another result or notice replaces it; completed file-operation results remain in **Result history**. Remove pending jobs to prevent them from starting. By default pending jobs last for the current session. On macOS, you can [save pending transfers](#saved-transfer-queue-on-macos) for review after a crash. Normal window closing waits for every job to finish. You can remove pending jobs and stop active transfers individually.

If the operating system cannot start a worker, the queue pauses with all pending jobs retained. Choose **Retry queue** after resolving the error, or remove pending jobs. A worker-start failure does not create a completed-operation history entry.

When names collide, choose **Replace**, **Skip**, or **Keep both**. Replacement is offered for two different regular files. Keep both chooses an available numbered name; folders are copied as separate trees rather than merged. A choice can apply to later conflicts in the same operation; incompatible conflicts ask again. Cancelling the conflict dialog leaves the batch unstarted.

Use **Stop** on a transfer row or press `Shift+Esc` to stop the first displayed copy or move. The button changes to **Stopping…** while the worker finishes its current filesystem or network call and cleans up unpublished data. You can keep browsing and queue more work. Stop affects only that transfer. The queue retains its resources until cleanup and the final result. Window closing remains blocked while work remains. `Shift+Esc` also works while a conflict dialog is open; ordinary `Esc` or **Cancel operation** cancels the active unstarted batch.

A stopped transfer reports completed, skipped, and remaining top-level items, with the full remaining source paths in a scrollable, selectable notice. An interrupted folder remains one pending item even if some of its children were copied privately. Cancellation during preparation lists the selected paths as unchanged without claiming an exact normalized item count. Completed items stay at the destination. Stopping is cooperative and cannot interrupt an already blocked system or SFTP call; publication, restoration and cleanup finish before the result appears. A stop request that arrives after the final item was published can still report normal completion.

Copying stages data at the destination before publishing each top-level item by rename. Free-space checks run before copying; space is estimated rather than reserved. The source is checked for observable metadata changes before publication. These checks are not a snapshot: concurrent changes can still escape detection, particularly with coarse SFTP timestamps. Stop writes to a source when you need a consistent copy.

Enable **Settings → Transfers → Verify copies (SHA-256)** for an optional content check, off by default. Each newly submitted copy captures the setting, including queued copies, clipboard paste, and incoming drops. PawCommander hashes the source bytes while copying each regular file, then independently reads back its staged copy before publication. The footer shows **SHA-256 verification** and bytes read separately from bytes written. This adds a full destination read, including SFTP traffic for remote destinations. A mismatch or verification read error fails the selected item; Stop during verification cancels it. Its source and existing destination remain intact, and unpublished staging is cleaned up or reported for recovery. Earlier items already published remain completed in result history. Local symlinks are copied as links and have no file-content hash. Verification checks the bytes read during the copy, not a filesystem snapshot or future durability.

Moves within one local filesystem or SFTP connection use rename. Moves between local volumes, between local and SFTP locations, or between different connections use a verified copy followed by source removal. SHA-256 verification is mandatory for these moves, even when the copy setting is off. After publication, the source is checked again and moved into a private folder beside its original location. Files are compared with the published copy before individual removal; directories are removed only when empty. Local symlinks are compared without following them. Special objects and SFTP symlinks are refused. Windows reparse points and volumes without usable identity may remain unsupported; a failed native rename is never treated as permission to delete. Moves between filesystems within a single SFTP connection still depend on the server's rename support.

Чтобы включить проверку копий, откройте **Настройки → Передачи → Проверять копии (SHA-256)**. По умолчанию проверка выключена. Настройка запоминается при добавлении каждого задания копирования в очередь. Для обычного файла вычисляется хеш прочитанных исходных байтов, затем временная копия независимо читается и проверяется до публикации. Чтение для проверки отображается отдельно от записанных байтов и добавляет трафик при назначении SFTP. Несовпадение или ошибка чтения означает сбой, а остановка во время проверки — отмену: источник и прежнее назначение сохраняются, временная копия удаляется либо показывается путь восстановления. Уже опубликованные объекты остаются завершёнными в журнале. Локальные символические ссылки копируются как ссылки без хеша содержимого. Это не снимок файловой системы и не гарантия будущей сохранности. Перенос внутри одной файловой системы использует переименование. Между локальными дисками, локальной папкой и SFTP либо разными соединениями проверка копии обязательна независимо от настройки. Исходник удаляется поэлементно только после публикации и повторной сверки; при ошибке остаток сохраняется, а журнал показывает «Копия создана, перенос не завершён».

If a batch fails, earlier completed items remain. PawCommander attempts to remove incomplete staging data and restore a replaced file on failure; if cleanup or restoration fails, the error identifies the remaining path. Review that path before retrying. A replacement path can briefly be absent during publication. There is no automatic resume or rollback of the whole batch. For a copy-and-delete move, an error or Stop after publication leaves the verified destination in place. The remaining source is restored to its original name when possible. If that name is occupied or restoration fails, the message names the private folder retaining the remainder. Inspect both locations before continuing; neither automatic Retry nor rename-only Undo is offered for this partial result. Only fully removed roots consume the cut selection or count as completed moves.

Local copies preserve file contents, symlink targets, ordinary permissions, and regular-file modification times. They do not preserve all extended metadata, ACLs, Finder tags, ownership, hard-link relationships, or folder dates. This is not a complete backup or a faithful macOS app-bundle migration tool. Same-filesystem moves use rename.

Local delete sends items to the OS trash after confirmation. Restore them using the system file manager. Remote delete is permanent and uses a separate explicit confirmation.

### Crash recovery

Before a job starts, PawCommander saves a small description in `PawCommander/recovery` under the local application-data directory. If this record cannot be saved, the job does not run. After a process crash or forced termination, the next launch reports jobs without confirmed completion. Open **Settings → Transfers → Crash recovery** to view that startup report again. Close the report before continuing; any dialog already open remains pending.

A report does not prove that every source is unchanged or that nothing reached the destination. Inspect both folders and **Result history** before repeating an operation. Live jobs in another running instance are omitted. Normal completion clears the marker after the result-history save is acknowledged; a caught worker panic or failed history save retains it. Corrupt or unreadable records are reported and preserved.

The report lists temporary-copy locations recorded by the interrupted job. A **planned temporary folder** was recorded before creation and may not exist or may contain someone else's data; a **registered temporary copy** was acknowledged as created. Local receipts retain the directory's identity. Remote receipts identify the recorded path, not the current remote object. Opening the report does not scan arbitrary temporary folders, restore queued jobs, retry work or remove data. Markers remain available for manual review and can appear again on later launches. Recovery after power loss is not guaranteed.

### Saved transfer queue on macOS

In **Settings → Transfers → Crash recovery**, enable **Save queued copies and moves on this Mac** before submitting transfers. The option starts off. New ordinary copies and moves create records on a background worker under `PawCommander/recovery/queue-v1`. **Saving queue…** indicates that records are still being prepared or cleared. Only a fully saved record can survive interruption. Protected folder approvals, clipboard cuts, requests from other apps, undo, retries, sync jobs, passwords and private keys are excluded.

To keep a waiting job across a normal restart, expand **Queued** and choose **Defer until restart** after the entry is saved. The job leaves the live queue. Finish or stop running jobs before quitting.

After a restart, open **Crash recovery** and choose **Review job**. Check the paths, direction and list of remaining sources, tick the acknowledgement and choose **Check and resume job**. Startup discovery reads the local records without connecting to a server. Each job requires a new decision. Closing the window or choosing **Cancel** retains the record. To forget a saved job choose **Remove queue entry…** and confirm. This removes its record only.

PawCommander matches SFTP routes against currently available profiles, including the port, account and jump host. Reconnect the original profile if prompted. Normal read-only rules, protected folder checks and conflict decisions still apply. The app checks destination identity and source and target trees again. Local checks use the device, file identity, permissions, size and timestamps. SFTP checks also read regular files to compute SHA-256, which can add significant network traffic. Records contain paths, account and server names and fingerprints. Save the queue only where this information can remain on the Mac.

A top-level item is marked as started on disk before its first possible change. After a crash the queue excludes started, skipped and completed roots. This can exclude a root that had just been marked when the process stopped. Check both locations and the interrupted transfer list for those roots. Only unstarted roots from the recorded selection are eligible for a new job. Review the order manually if you previously reordered waiting jobs.

Unavailable or changed paths, unsupported links, missing SFTP metadata, a damaged record or an ambiguous profile stop the restored job. Queue tracking supports up to 4,096 selected roots, 100,000 inspected entries and a 4 MiB manifest per job. If a new transfer cannot be recorded, check the paths or turn off queue recovery before submitting it again. Turning the option off leaves earlier records and already submitted transfers unchanged.

### Result history

Choose **Result history** in the footer to review completed copy, move, rename, create-folder, and delete operations, including earlier sessions. Expand an operation for source and destination paths, each selected item's outcome, and its failure or warning reason. Choose **Details** beside a row to open the complete paths and reason in a separate, scrollable window. Text can be selected and copied. Embedded line breaks appear as `\n` and `\r` in the list; details and the saved file retain the original text. **Completed with warning** means the item was published but a later step, such as temporary-folder cleanup, failed. Check the recorded recovery guidance before retrying. **Copy created, move incomplete** means a copy was published but source removal did not finish; descendant rows distinguish removed entries from remaining ones. **Publication unconfirmed** includes a lost SFTP publication reply; inspect both locations before repeating the operation.

Folder copies include the files, links, and directories from the source manifest, with their final destination paths. A nested item becomes **Completed** only after the whole selected folder is published. If a later child or final source check fails, previously prepared private copies show **Publication unconfirmed**; this also covers a lost SFTP publication reply. Inspect the selected folder's error and recovery paths before retrying. The failed or stopped child has its own outcome, and **Not started** distinguishes children not yet processed. A cleanup warning after acknowledged publication leaves the nested copies completed.

Permanent SFTP deletion records each file, link, or directory actually visited. A confirmed deletion stays **Completed** if a later sibling or parent fails; failed entries have their own reasons. An interrupted traversal shows **Descendants were not fully listed** on the selected root. Unvisited children are absent, so missing rows do not prove those files were checked or left unchanged.

If source-manifest validation fails or is stopped, copy history retains only the entries already visited by that validation. The failed or stopped entry has its own outcome and reason; entries checked before copying remain **Not started**. No private copy has been published at this stage. Unvisited descendants are absent and the selected folder shows **Descendants were not fully listed**.

Rename-based folder moves publish the whole folder with an atomic rename. The journal records observed descendants and checks them at the destination before marking their individual results **Completed**. If enumeration is unavailable or exceeds its bounds, the move can finish with a warning and an explicitly incomplete list. A descendant whose destination cannot be confirmed remains **Publication unconfirmed**.

System Trash preserves the selected folder as a unit. Its root is **Completed** when the operating system acknowledges the operation. Observed descendants have separate **Publication unconfirmed** rows explaining that the root reached Trash but the OS supplied no individual confirmation. Restore the folder using the system Trash.

Skipped and unstarted folders can show **Descendants were not fully listed**. When a local conflict is skipped, explicitly selected paths already grouped under that item also appear as **Skipped**, with a reason that no separate transfer started. These rows preserve the selected spelling, including parent aliases; they have no independently resolved target path. Unselected descendants are not enumerated.

History is saved in `PawCommander/operation-history.json` under the OS local application-data directory; its full path appears in the history window. It retains up to 100 recent operations and 100,000 rows within a 32 MiB storage budget, dropping older operations when needed. Collection for one operation also has a conservative 16 MiB budget; individual paths and messages are limited to 64 KiB. Records explicitly show omitted row counts and shortened text. Reaching a journal limit does not stop or change the file operation. The background worker attempts an atomic save before announcing operation completion. A save failure remains visible and preserves the previous file. This is a results log, not a crash-recovery journal: an operation interrupted by process termination or power loss may be missing.

History contains file paths, server names, usernames, and error messages. It does not record file contents or authentication secrets. Non-UTF-8 path characters use display replacements; history is not a source of exact paths for automated replay. Review the file before sharing it. Close PawCommander before manually removing history. A damaged or unsupported history file is preserved and disables saving until you fix or move it and restart. Only one running app instance can write history; another instance reports a save error. A history error does not change the file operation's outcome.

### Retry unfinished transfers

For a copy or move from the current session, expand its result and choose **Check and retry unfinished items**. The new attempt includes only failed, cancelled, skipped or unstarted selected objects for which the app retained source evidence. Completed objects, including those with cleanup warnings, and moves whose copy was published but source removal is incomplete are excluded. A selected folder is retried as a whole only if its root was not published; prepared files in its private temporary copy are not separate completed transfers.

Before doing any writes, the worker checks the original source metadata and destination location. It checks each source again after conflict decisions. A missing or replaced source or destination stops the retry with an explanation; inspect the files and start a new selection if the change was intentional. Existing destinations still use the normal conflict dialog. The copy-verification setting from the original attempt is retained, and retries use the same queue and Stop controls. A second click cannot enqueue the same attempt twice. A partly completed retry produces its own result and a new retry action for its remaining objects.

If an SFTP copy or move loses its publication reply, choose **Check interrupted SFTP transfer** in its result history entry. The check opens the connection, reads the original source and exact destination, and reports any retained staging, previous destination, or held source. A copy whose current contents match the source is reported without repeating the copy. For a move whose source has disappeared, the check can compare the destination tree with the metadata recorded before the rename. Matching metadata is evidence of the current state, and the original server reply remains unconfirmed.

If the check reports **Ready to retry**, use **Check and retry unfinished items** on the new check result. PawCommander verifies the source and destination again before writing and keeps the original destination name, including a name chosen with **Keep both**. A retained backup or a possible remaining source from a published move requires review. SFTP metadata describes the objects observed at each check.

Retry evidence stays in memory and is bounded by operation and item limits. After restarting the app, or for rename, create-folder and deletion results, review the saved history and select the intended files explicitly.

### Undo renames and moves

In **Result history**, expand a completed rename or move and choose **Undo available changes**. The count is the number of confirmed selected objects that can be checked for restoration. A folder counts as one object; its descendants are checked too. A partly completed move offers only its confirmed objects. Undo runs through the same queue, in reverse order within the selected operation, and supports **Stop**. Removing an unstarted Undo from the queue restores its action in history.

Undo uses the exact original paths and evidence kept in memory. Before each rename back, it checks the current object, descendants and both parent folders. If the old name is occupied, the object was replaced or changed, or a folder is inaccessible, it stops with an explanation and preserves existing files. It never offers Replace. Earlier successful restorations are not repeated; the original history entry retains an action only for the remaining eligible objects. A lost SFTP rename reply is marked unconfirmed and that object is excluded from another attempt: inspect both paths first.

**Undo is unavailable** for copy-and-delete moves, copies, deletion, folder creation, replacement of an existing destination, unverified results, and operations from before the current app session. It does not recreate the old version discarded by a successful Replace, restore a clipboard selection, or provide Redo. Evidence is bounded to 100 operations and 100,000 files and folders. Local checks use file identity and metadata; SFTP checks use canonical paths and server metadata, which do not provide a remote file identity, snapshot, or protection against every metadata-preserving external race. Undo supports local and same-server rename-based moves only.

## SFTP connections

1. Choose **SFTP** in PawCommander. Enter host, port, user, and starting folder. `.` means the server's home folder.
2. Supply an account password, a private-key file and optional passphrase, or leave password/key empty to use an SSH agent. An account password takes priority over the key.
3. When prompted to **Verify server key**, compare the displayed SHA-256 fingerprint with one obtained from the server administrator through a trusted channel. Select **Trust and connect** when they match. **Cancel** or `Esc` ends the attempt without recording that key.

Enter a hostname or `Host` alias in **Server** and select **Load SSH alias** to fill the SFTP form from `~/.ssh/config`. The importer reads `Host`, `HostName`, `User`, `Port`, and `IdentityFile`. Host patterns support `*`, `?`, and `!` exclusions. The first matching hostname, user, and port take precedence. When several identity files apply, use **Key files from SSH config** to choose one. You can review and edit the resolved fields before connecting. [OpenSSH client configuration](https://man.openbsd.org/ssh_config)

The form lists unsupported directives with line numbers, including `Include` and `Match`. When **Connect directly** appears, it uses the displayed fields. An existing key in `~/.ssh/known_hosts` can verify the endpoint. For ports other than 22, use the OpenSSH `[host]:port` form. [OpenSSH known hosts file](https://man.openbsd.org/sshd#SSH_KNOWN_HOSTS_FILE_FORMAT)

On macOS, load an alias with `ProxyJump` and choose **Connect via ProxyJump**. PawCommander resolves one directly reachable jump host from its own `Host` block. It uses that host's first `IdentityFile` if configured, or the SSH agent if no identity file is configured. Enter an encrypted key's phrase in **Jump host key passphrase**. Verify each server's fingerprint separately if prompted. The target server keeps its own credentials and the jump server must permit TCP forwarding to it.

Saved locations keep the resolved route. To reconnect automatically, the jump host needs an unencrypted key, an existing saved key for its own connection, or an SSH agent when no key file is configured. Use the original SSH alias for remote sessions in Terminal or Zed. [OpenSSH ProxyJump](https://man.openbsd.org/ssh_config.5#ProxyJump)

PawCommander remembers a key you approve for that host and port before sending authentication. On macOS these records are stored in `~/Library/Application Support/PawCommander/ssh-host-keys`. If the key changes, the connection stops and shows the received fingerprint and the relevant record path. For a planned rotation, verify the replacement fingerprint with the administrator, update the corresponding OpenSSH entry or remove the individual PawCommander record indicated by the error, then connect again and verify the fingerprint. When both sources contain an entry for the endpoint, both must agree.

When a verified SFTP server requests keyboard-interactive authentication, the connection dialog displays its instructions and questions. This also works when the server asks for a second factor after authenticating a key. Enter the answers in order and choose **Send answers**. The dialog hides input for questions that request hidden answers and shows how much time remains to respond. Each round allows up to 60 seconds within a three-minute interactive exchange. **Cancel** or `Esc` ends the attempt. The dialog uses answers for the current SSH exchange only. [SSH keyboard-interactive authentication](https://www.rfc-editor.org/rfc/rfc4256#section-3)

The address bar also accepts `sftp://user@example.com:22/path` with agent authentication or an existing connection. Use the SFTP form to approve a first-use key. Passwords in URLs are rejected. Remote absolute and relative paths belong to the server; use a local sidebar location to return to local files.

### SFTP environment labels on macOS

Click **SFTP** beside the breadcrumbs of a remote folder. Choose **Production** (red), **Staging** (yellow) or **Development** (green). The label and outline follow that connection across folders, tabs and both panes. Narrow panes show **PROD**, **STG** or **DEV**. Click the label to change it or choose **Remove label**.

PawCommander remembers the label in the local profile for the server, port, account and any ProxyJump host, port and account. Changing the private key keeps the label. Labels are visual reminders only and leave permissions unchanged.

### Read-only SFTP on macOS

Click **SFTP** or the environment label in the address bar and choose **Enable read-only access**. The address bar shows **Read-only** (**RO** in narrow panes). The connection form shows the current access for the target account. You can still browse, search, preview, compare, download, resume a download and copy to another writable server without extra prompts.

The rule stays in the local profile for the **username, host and port**. Changing the environment label, SSH key, remote folder or ProxyJump route leaves the rule in place. A different hostname or IP address for the same machine counts as another host. Portable settings and bookmarks do not carry the rule. Use the same profile and check the access label in each window.

PawCommander checks jobs when they start. It blocks creation, uploads, changes to permissions, moves from or to the account, deletes, renames, undo, remote editor saves and any sync plan that writes to it. Copying out is allowed. A protected-folder confirmation cannot override this rule. An existing editor working copy stays on your Mac.

Wait for the current operation to end before changing access. To enable writes, finish or remove queued jobs, then choose **Allow writing…** and **Allow writing for this account**. The server may still deny writes.

This is a client setting. PawCommander blocks new editor and terminal launches for the restricted SFTP account. Already open SSH sessions, external tools, local shell commands and other applications keep their own access. Use server-side permissions to enforce read-only access across applications.

### Saved keys and privacy

Account passwords are not saved. If you opt to save a key and passphrase after connecting, a copy is stored in the OS credential store: Keychain on macOS, Credential Manager on Windows, or Secret Service on Linux. Saving happens after server verification, authentication, and opening the starting folder succeed.

UI settings contain connection profiles and key-file paths, but not passwords or private-key contents. These profiles, tabs, and bookmarks can still reveal hostnames, usernames, and local paths; do not share settings files without reviewing them. Removing a saved secret leaves the profile, original key file, and existing sessions intact. A locked or unavailable credential store causes an error rather than a plaintext fallback.

On Linux, a Secret Service provider must be running on the desktop session bus. On Windows, each saved key and passphrase must fit within Credential Manager's [2,560-byte limit](https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentiala), including UTF-8 JSON serialization. An oversized entry is rejected without replacing the existing saved entry; connect using the key file or SSH agent without saving it.

### Transfers and recovery

Regular files and folders can be copied recursively in either direction and between connections. Moves to or from local storage and between different connections use mandatory verification before guarded source removal. A same-connection move uses server rename. SFTP copying rejects symbolic links and special files.

SFTP copies and copy-based moves preserve ordinary permissions, the directory sticky bit, and the access and modification times supported by the destination. SFTP dates use whole seconds. Destination ownership follows the destination filesystem or account. On macOS, new move recovery records keep the original access times. If an older folder move record lacks those times or the destination cannot preserve an attribute, the transfer result reports partial preservation and the affected rows list the fields in **Details**.

The server must support `fstatvfs@openssh.com` free-space reporting and provide the metadata required for source checks. Unsupported reporting stops the current item before data transfer. Destination space checks may create and remove an empty probe in a private temporary directory.

A foreground request on a lost connection opens a fresh verified SSH session when the key or SSH agent can authenticate. Use the **SFTP** dialog to reconnect when a password, passphrase or MFA response is needed. A lost connection may leave a `.pawcommander-sftp-*` staging directory. Use the result history to inspect the recorded paths before retrying. SSH operations use a 20-second timeout and TCP connection attempts use 10 seconds per address. DNS resolution is handled by the OS.

If a connection fails during replacement or restoration, the server may have completed the rename before its reply was lost. Check both the original destination and the possible backup named in the error before retrying.

Remote deletion recursively removes directories without a trash. Symlinks are removed without following them. An interrupted or failed deletion may already have removed part of the selection. Visible remote folders refresh automatically through an existing connection; use `F5` for an immediate refresh.

### Change permissions

Select files or folders in an SFTP pane and choose **Change permissions** from the context menu or command palette. Enter an octal mode such as `0644` or a symbolic rule such as `u+rw,go-w`. A symbolic clause without a class applies to all classes (`a`). Choose **Preview** to see each item's current and proposed modes before choosing **Apply**.

The change applies to the selected regular files and folders. A selected folder's children keep their current modes. An unavailable item or a symbolic link is marked in the preview. If an item changes after the preview or the server denies access, the result history shows the reason for that item. Check any unconfirmed change before trying again after a disconnect.

## Browse and download WebDAV files on macOS

Choose **Connections → WebDAV · Browse** and enter the HTTPS address of your WebDAV folder. In Nextcloud, copy the WebDAV URL from **Files settings**. Enter your username and an app password, then choose **Connect**. [Nextcloud WebDAV guide](https://docs.nextcloud.com/server/latest/user_manual/en/files/access_webdav.html)

Click a folder to see its contents. Use **Parent folder** to go back one level or **Refresh** to fetch the latest listing.

To download a file, first open the destination folder in the active local pane, then open the WebDAV browser. Check the download folder shown above the list and choose **Download** beside the file.

The server must provide a size and a strong ETag for the file. PawCommander requests the listed version and checks its ETag and byte count before saving. If the server reports a version change, choose **Refresh** to see the latest file before retrying. If the local name is occupied, choose another local folder or rename the existing item.

Use **Stop** to cancel a transfer. Closing the browser ends the session. Downloads leave the server file untouched.

## SMB connections on macOS

In the sidebar, choose **Connections → SMB · Connect** and enter a share address such as `smb://nas/Photos`. Enter the user name and password in their own fields, or select **Guest access**. If macOS requests access to network volumes, allow it to open the share in PawCommander.

Select **Save password in Keychain** to keep the password after a successful connection. Leave the password field empty when reconnecting to look up the saved password for that share and user. Connected shares appear under **Connections** and can be reopened after restarting PawCommander while macOS keeps them mounted. Use **Disconnect SMB** in the share's context menu to unmount it.

Use **Copy** to download files and folders from an SMB share. For uploads, select regular files and choose **Keep both** when an existing name matches. If a connection drops, wait for the operation to report its outcome and check the destination before retrying. An interrupted upload can leave an incomplete file with the chosen name. PawCommander preserves the source and existing destination files.

**Create archive** can save a new ZIP or TAR at an unused name on SMB. **Extract** can save individual files on SMB and offers **Keep both** for matching names. Use a local or SFTP destination for archive folders and a local folder for editing an existing archive.

## Custom actions on macOS

Choose **Settings → Tools → Custom actions…** to add a named action with an absolute path to its executable. Enter one argument per row. Use `{file}` in an argument for exactly one selected item, `{files}` on its own for one argument per selected item, or `{folder}` for the current folder. Use `{{` and `}}` to enter literal braces.

Select local files or folders and choose **Custom actions…** from the context menu or **Custom actions** from the command palette. Pick the action and review the executable, working folder and numbered arguments before choosing **Run**. PawCommander passes each value directly to the program, preserving spaces, quotes and other characters in paths.

To open selected files in an installed VLC player, use `/usr/bin/open` as the executable and enter `-b`, `org.videolan.vlc` and `{files}` in three separate rows.

## Previews and properties

Grid shows thumbnails for visible PNG, JPEG, and GIF files in local folders. Animated files show a still image. Thumbnails load in the background and update when a folder refresh detects a file change. Use `F5` to rebuild thumbnails in both panes, including after edits that preserve filesystem metadata. Images above 20 MiB, 8,192 pixels on either edge, or 16 megapixels keep their file icons. Icons also remain for links, unsupported or unreadable images, SFTP files, and archive contents.

On macOS, thumbnails on SMB shares mounted through PawCommander belong to the volume that supplied the folder listing. When a folder refresh finds a reconnected share, Grid loads thumbnails for the new volume. If the share is unavailable, the affected folder displays the connection error.

Press `Space` on a file to open **Quick Look**. The file list keeps keyboard focus. Click another file, move with the arrow keys, or switch panes or tabs to update the same viewer. With several items selected, Quick Look follows the current row. Selecting a folder or losing the current file clears the preview until you choose another file.

Drag the title bar to move the viewer. Drag an edge or corner to resize it. On macOS you can move the separate window to another display or enable **Quick Look in the main window** under **Settings → General**. Each mode remembers its own size and position. If you disconnect a display, reopening Quick Look brings it back on screen.

Click inside Quick Look to use `←` and `→`, or choose **Previous File** and **Next File**. These controls skip folders and browse in the current sort order without changing the list selection. To close Quick Look, click **Close** or press `Esc` or `Space` outside a text field. The list stays at the last row you chose.

Choose **Hex** in Quick Look to inspect local or SFTP file bytes. Each row shows a hexadecimal offset, 16 bytes, and their printable ASCII characters. Browse 4 KiB pages or enter a hexadecimal **Offset (hex)** and choose **Go to offset**. The optional `0x` prefix is accepted. In **Find bytes**, enter up to 256 byte pairs with optional spaces, for example `DE AD BE EF`. **Enter** finds the next match and **Shift+Enter** searches backward. Search wraps, highlights the whole match across page boundaries, and can be canceled. The mode persists while browsing files in the same Quick Look window. Choose **Preview** to return to the regular view.

Quick Look and the details pane preview text and PNG, JPEG, GIF, and WebP images. The details pane reads up to 32 KiB from a text file and shows up to 1,000 lines and 8 KiB per line, with a notice when truncated. Images are limited to 20 MiB with additional dimension limits. Remote symlinks and special files are not read for preview.

In Quick Look, scroll or pinch over an image to zoom around the pointer. Drag the enlarged image to pan. Double-click to switch between **Fit** and **1:1**. The `+` and `-` keys zoom around the center, `0` fits the image to the window and `1` shows it at 100%. Each file starts in Fit mode. At 100%, each source pixel spans one display pixel. The preview may use a reduced image for large files, limited to 4,096 pixels per side, the renderer’s texture limit and 8,388,608 pixels in total. Zooming preserves the original file.

In a small Quick Look window, choose **Tools** to show or hide the file-specific controls. Use **A−** and **A+** to resize text, code, formatted documents, table cells and Hex rows. Click the number between the buttons to restore the default size. The setting lasts until you close Quick Look.

On macOS, expand **Metadata** in Quick Look to see an image's original pixel dimensions and available EXIF data, including the camera, lens, date taken and exposure settings. The details pane also shows image EXIF. For audio and video, **Metadata** lists duration and available track details, including codecs, frame dimensions and rate, audio sample rate and channels. Missing values are marked **Unavailable**.

Use **Encoding** when a text file or table needs a different character encoding. **Auto** recognizes UTF-8 and uses the byte-order mark to select UTF-16 LE or BE. For files without a byte-order mark, Auto tries UTF-8. The menu also offers both UTF-16 byte orders, Windows-1250, Windows-1251, Windows-1252, KOI8-R, CP866, ISO-8859-2, and ISO-8859-5. The choice takes effect in the current preview and returns to Auto when you open another file. Changing it rereads the file and preserves the original bytes.

For text that exceeds the prefix, Quick Look opens a paged view. Use **Previous page**, **Next page**, or enter a **Line number** and select **Go to line**. Line numbers follow the original file, including when a long line continues across pages. In **Find in file**, press **Enter** to jump to the next literal, case-sensitive match or **Shift+Enter** to jump backward. Search covers the entire file, wraps at the ends, and can be canceled while running. Quick Look reads bounded sections of local and SFTP files in the background. For large Markdown and HTML files, use **Source text** for paging and whole-file search.

On macOS, the details pane shows the first page of local and SFTP PDF files. Open **Quick Look** to turn pages with the page controls or `Page Up` and `Page Down`, jump to a page by number, and choose **Fit page**, **Fit width** or a zoom percentage. **Fit width** fills the available width and lets you scroll down the page. Use **Find in PDF** or `Cmd+F` to search the document’s text. Search ignores case and highlights matches on the displayed page. The match buttons move between pages with hits. Scanned pages render as images and can be searched when the PDF includes a text layer. The preview supports PDFs up to 64 MiB and 10,000 pages. A locked, unreadable, or stalled document shows an error in the preview.

For a local image or scanned PDF, open **Quick Look** and choose **Search scans (OCR)**. Enter a phrase of up to 160 characters and choose **Find with OCR**. Apple Vision reads the visible page images on this Mac, including pages without a text layer. Search ignores case, repeated spaces and line breaks. The first matching page opens automatically. Use **Previous OCR match**, **Next OCR match** or **Open page** to revisit matching pages and review the excerpt. **Close OCR** returns to the ordinary PDF text search.

Recognition runs only on request. If your document is on a mounted network share, open a copy on a local disk first. **Stop**, closing Quick Look or changing the file cancels the worker. A partial result can omit matches. English and Russian depend on the Vision languages installed on this Mac. Review the image itself for numbers and spelling. The app does not upload documents or save an OCR index. The usual Quick Look limits apply, with a maximum of 64 MiB per document, 10,000 PDF pages and 64 KiB of recognized text per page. Only the first frame of an image is read. Locked or copy-protected PDFs are refused.

For a local PDF, Markdown or text file, choose **Local summary** in **Quick Look**. Copy documents from mounted network drives to a local disk first. The first screen checks for Apple’s on-device model. It explains if the build, Mac, system version, Apple Intelligence setting or installed model is unsuitable. Choose **Summarize on this Mac** to start. The model requires macOS 26 or later, compatible hardware and Apple Intelligence. Supported document languages depend on Apple’s model. No cloud fallback is used. **Stop**, changing the file or closing the viewer cancels the job. **Back to document** discards the temporary result.

The reader uses the selected text encoding, or the PDF text layer with local OCR on pages without text. It reads a prefix of up to 160 PDF pages or 512 KiB of source text, with at most 256 KiB of decoded UTF-8 text sent in parts to the on-device model. PDF reading also follows the OCR file and page limits. Short intermediate summaries are combined into a final summary. The result shows coverage and warns about incomplete input, unreadable pages, OCR limitations and shortened intermediate responses. The summary can omit or misstate details. Check the original before relying on it. No summaries are saved to the profile.

On macOS, open **Quick Look** on an audio or video file and choose **Play**. Use **Pause** and the position slider to control playback. When the duration is known, **−10 s** and **+10 s** skip backward or forward by ten seconds. Audio tracks have a circular progress indicator and show available codec, sample rate and channel information. The timer shows the current position and total duration when available. Switching files or closing the window stops playback and releases the player. Quick Look supports MP4, M4V and MOV video and AAC, AIFF, CAF, FLAC, M4A, M4B, MP3 and WAV audio using the codecs available on macOS. SFTP media up to 128 MiB is downloaded to a temporary file when Quick Look opens and removed when the preview ends.

Quick Look streams media from SMB shares mounted through PawCommander. If the share disconnects or is replaced at the same path, playback stops and Quick Look reports the connection error.

Open a local or SFTP CSV or TSV in **Quick Look** to see its columns. **Separator** detects commas, semicolons and tabs. Select a separator manually if needed. Quoted cells can contain separators, doubled quotes and line breaks. Turn off **First row has headers** when every row is data. Scroll horizontally for wide tables and drag column dividers to resize them. **Previous rows** and **Next rows** read pages of up to 128 rows. **Filter rows** matches literal text in any cell, ignoring case, and searches beyond the current page. Rows are read in the background. Each record can contain up to 256 columns and 256 KiB of decoded text. The details pane shows a text prefix.

On macOS, text, image, PDF, table and Hex previews use the selected SMB volume for shares connected through PawCommander. If the volume disconnects or changes, a read shows the path and cause. After reconnecting, use **Refresh preview** in the details pane or reopen **Quick Look** to start a new preview.

Text previews include line numbers and basic lexical highlighting for Rust, JavaScript/TypeScript, Python and JSON. Other text files use plain text. Highlighting recognizes strings, comments, keywords and numbers, rather than semantic types or full language grammars (for example JavaScript regular expressions and template interpolation are not parsed). Reading and tokenization run in the background. Where shown, **Find in preview** searches the displayed text for a case-sensitive literal match. **↑** / **↓** or `Shift+Enter` / `Enter` move between matches and scroll to them. Matches are highlighted; select text to copy it without line numbers. Long lines scroll horizontally. Search and selection reset when the preview reloads or changes file. While a preview text field has keyboard focus, Quick Look leaves Space, Escape and arrow keys to that field; use the window buttons to close or browse files.

Markdown (`.md`, `.markdown`, `.mdown`, `.mkd`) and HTML (`.html`, `.htm`) open in **Formatted** view in both Quick Look and the details pane; extensions are case-insensitive. The native text renderer supports headings, paragraphs, emphasis, inline/fenced code, lists, quotes, rules, and simple table rows separated by `|`. Markdown uses CommonMark with tables and strikethrough; raw HTML in Markdown is shown literally. HTML uses a limited text-formatting subset rather than browser layout: CSS, scripts, forms, embedded content and document metadata are ignored. Links are inert text and images are alt-text placeholders. No linked images, stylesheets, fonts, media or other resources are loaded, including local and remote URLs. Previewing does not modify the source file.

Choose **Source** for the existing line-numbered text view and Find controls; switching views resets search, selection and scroll. Parsing runs in the background on the same bounded text prefix. Formatting also stops at 32 nested elements, 8,192 parser events, 4,096 text runs, 1,024 blocks or 64 KiB of output, with an explicit complexity notice. Malformed or complex documents may have simplified or incomplete formatting; Source still shows the bounded input prefix. This is not a full browser, CSS renderer or implementation of every Markdown extension.

Select items and use **Properties** or `Alt+Enter` to calculate their combined logical size and counts in the background. This works for local items and, on macOS, items on the same SFTP connection. The calculation includes hidden entries and counts overlapping selected trees once. Each hard link counts per path, and symbolic links are counted separately without traversing their targets.

Properties show available dates and permissions for selected items. Unix permissions show the mode, UID, and GID. Windows shows read-only state. SFTP shows the server's modification and access times, with creation time marked unavailable. The SFTP calculation can read up to 128 nested directory levels.

On macOS, local Properties also show each selected item's file system, the hard-link count for regular files, Finder tag names, extended attribute names and ACL entries. Properties read attributes on a symbolic link itself. An empty field, a volume that lacks support and a read error have distinct messages. Large attribute lists and tag data can exceed the preview limit. See [transfer behavior](#copying-moving-and-conflicts) for which metadata copies preserve.

While counting, **Stop calculation** receives initial keyboard focus. Press `Space` or `Enter` to stop and keep the partial result. Close the window or press `Esc` to dismiss it and request cancellation. Cancellation takes effect between filesystem or SFTP requests. When an entry disappears or cannot be read, the window identifies the result as partial.

For SMB shares connected through PawCommander, **Properties** keep measurements from the verified volume. If a share disconnects or changes, its calculation stops with the path and reason. A separately mounted volume inside the share is skipped.

### Create and inspect links on macOS

Choose **Create link** from the command palette or a local file's context menu. Enter a new name in the active folder, select **Symbolic link** or **Hard link**, and set the target path. A single selection fills in the target. Relative paths start in the folder where the link will appear. The name must be unused. Hard links require a regular file on the same volume. A symbolic link may point to a folder or a path that does not exist yet.

An error mark and tooltip identify a symbolic link with a missing, unavailable or looping target. **Properties** shows the stored target path and its current status. Recursive listings and counts skip symbolic-link branches. You can open a working folder link directly.

## Merge folders on macOS

Open the two folders side by side, focus the source and choose **Merge folders** in the Command Palette. The destination is the opposite pane. Local folders and connected SFTP locations work on either side. **Reverse and rescan** exchanges their roles and resets the selection. A read-only SFTP destination can still be inspected.

1. Expand or collapse folders in **Full tree**, or choose **Conflicts only**. Files are compared by SHA-256. The short hashes and sizes read from source to destination. Hover for the full relative path and hashes.
2. Select individual **Add** or **Replace** rows. **Select all new** selects every missing file and empty folder, including those outside the current filter. It never authorizes a replacement. **Clear selection** clears both kinds of choice. Only the parents needed by selected children are created. Links and file-versus-folder conflicts, including their descendants, stay untouched.
3. **Review selection** lists the chosen relative paths even under collapsed folders. Go back to adjust them, cancel without writing, or choose **Apply merge**. Destination-only files stay in place. There is no deletion option.

Reading and hashing run in the background. Stop a scan or cancel a queued merge from the operation controls. The app checks both complete trees again before writing, so a change while reviewing or waiting in the queue requires another scan. Existing protection and version settings apply to replacements. Each new subtree or replacement is staged and verified before publication. Stopping keeps earlier completed groups. If the server cannot confirm publication, inspect the reported paths before trying again.

## Folder rules on macOS

Open a local folder in a pane. Choose **Folder rules** in the sidebar and select **Use current folder**. A rule set remains tied to that path when you change panes. Selecting a folder again loads its saved rules and discards unsaved edits. **Save rules** keeps the path, patterns, limits and destination names in local app preferences. **Forget rules** removes the saved settings for that folder. Existing files stay in place.

For Downloads, open the exact folder you want to organize and choose **Add Downloads categories**. This appends rules for pictures, documents, archives, audio, videos and installers. Other extensions stay in place unless you add a matching rule. Category names use the interface language at creation. Edit any destination to choose a different direct subfolder.

- **Add rule** accepts a case-insensitive name pattern. Use `*` for any number of characters and `?` for one character. Types are based on the last extension. Conditions on each rule must all match. First enabled match wins, including when its destination is blocked.
- Enter optional inclusive bounds in bytes and full hours since modification. For example, set the pattern to `invoice-*.pdf`, minimum age to 24 and the subfolder to `Invoices`. A minimum age can help avoid unfinished downloads.
- **Preview** reads only direct entry metadata. Folders, symlinks, multiply linked files, dot names, temporary download suffixes, names that cannot be displayed safely and future modification dates are excluded. Only local, writable folders without symlinks in their path are supported. Each set has up to 24 rules. You can save up to 32 sets. A scan exceeding 20,000 entries or 2,000 matches stops without offering a partial plan.
- **Start watching** checks the chosen folder every five seconds while the app runs. Closing the dialog leaves watching active. The sidebar shows the number ready to move. Only one folder is watched at once. **Pause** freezes proposals for selection. **Resume watching** refreshes them. **Stop watching** enables editing and folder selection. Watching never moves files automatically or starts on launch.
- In **Organizer plan**, inspect the selection and choose **Review moves…**, then **Queue moves**. The regular queue requests separate permission for protected paths. For new subfolders the protection prompt covers the entire new folder. Missing subfolders are created as needed. Files keep their names and never replace existing entries. Moves always go down one level, so another scan cannot process its own output.

If a selected file, its parent, a condition or a destination changes, the batch stops. Preview again after a conflict. If the root was replaced, stop watching and explicitly select the current folder again. A cancelled or failed batch can leave earlier moves and newly created folders in place. Check **Session log** for the last 100 events and operation history for recorded per-file paths and outcomes. Session logs, previews, approvals and watch state are discarded on exit.

## File macros on macOS

Select regular files in one local pane. Open **Macros** in the sidebar and choose **Record macro**. Give the sequence a non-sensitive name. Choose actions in order, then **Finish recording** and **Save macro**. During recording no file changes occur. A saved macro contains only its title and action identifiers. The recorder ignores keystrokes, clipboard contents, terminal commands, paths, passwords and other activity outside this window. **Edit a copy** creates an independent sequence. Removing a saved macro leaves files untouched.

- **Calculate SHA-256** records a digest in **Last run** for the session. Name actions add a three-digit number in filename order, prepend the local modification date in YYYY-MM-DD format or replace spaces with underscores.
- Copy and move actions switch the working set to the other pane. After copying, subsequent actions affect the new copies and preserve the original files. For example, record **Copy to the other pane**, **Prefix with a number**, then **Calculate SHA-256**.
- Select different files and reopen **Macros** to run a saved sequence against them. **Preview selection** computes every intermediate and final name. Review the paths, acknowledge them and choose **Run macro**. Each step runs on the whole selection before the next step begins.
- The regular queue requests separate confirmation for protected renames and moves, including those planned for a future copy. Stop through the queue or reopen **Macros** and choose **Stop macro**. **Last run** shows completed and unfinished actions. Operation history keeps a result per original file. A stop or error leaves earlier changes in place. Inspect both panes before preparing another plan.

You can save 32 macros, with up to 12 actions each and 128 files per run. Use writable local folders. Links, multiply linked files, dot names, folders, archives as destinations and remote locations are excluded. Copy uses a staged, SHA-256-verified file and preserves basic permission bits and modification time. On macOS the copy also requests ACLs and extended attributes from the system. A reported metadata error prevents publication. Moves require one volume. A target must be free and unique even if an earlier action would vacate that name. Nothing is overwritten. A changed input, folder or intermediate output stops the sequence.

## Work on SFTP files offline (macOS)

1. Connect in an SFTP pane and select up to 16 regular files. In the sidebar, open **Offline SFTP files**, check **File paths** and choose **Download for offline use**. Each file gets a separate folder. If a batch stops, completed downloads stay in the list.
2. Open **Offline SFTP files** again, even after restarting without a network connection. Select a row and choose **Show local copy** to reveal it in a pane. Use your usual local editor and save under the same name. The app never sends edits automatically.
3. Reconnect in the active pane with the same account and server host key. Open the list, select your copy and choose **Compare with server**. SHA-256 compares the contents against the original download. If only your copy changed, confirm the destination and choose **Upload to server**. PawCommander checks both files again, respects read-only access and protected folders, and saves the previous server contents if file versions are enabled.
4. If the server changed, choose **Keep both versions**. A new copy of the server version appears first in the list. The previous working copy and server file stay intact. Merge any local changes into the new copy yourself, then compare and confirm the upload. If the files already agree after an interrupted transfer, accept the matching contents as the new base.

The copies are ordinary, unencrypted files in private folders under `~/Library/Application Support/PawCommander/Offline SFTP`. For an upload, allow space for one more local copy. PawCommander verifies a private temporary snapshot before sending any bytes. The profile keeps the server account, path, host fingerprint, a folder identifier and a content hash for up to 128 copies. Offline records do not store passwords, SSH keys, key paths or jump routes. File operations can also appear in history. **Remove from list** forgets the association only. Reveal or back up your files before removing a row. To remove the data, delete local files separately. The copies remain available on disk even if the app stops before saving its profile.

When activity recording is enabled, each verified new working copy appears in the activity feed with its local path. The feed omits server addresses, remote paths and credentials.

Missing files, links, an unexpected server key or a failed check block publication. If the server disconnects during a rename, keep the local copy, inspect any recovery locations in the result and compare again before retrying.


## Compare servers on macOS

1. Open the SFTP connections you want to check. Choose **Compare servers** in the command palette. Only existing authenticated sessions appear. **Refresh list** reloads them and clears the selection.
2. Select two to six sessions. Enter an absolute path such as `/data/releases` for all servers. **Use tab paths** lets you edit one file or folder path per server, starting with the active or most visible matching tab. Remove trailing slashes except for `/`. Paths containing a parent link, dot component, backslash or control character are refused.
3. Choose **Compare paths**. Each numbered server shows its own read status. The dot row is the selected item. Other rows are relative to that root. Compare folder contents on the individual child rows. File cells show byte counts and a short checksum. Hover for the full SHA-256 digest. Links are compared by their stored targets. **Differences only** lists changed items, different types and paths missing on some servers. **Change selection** lets you adjust the paths. **Compare again** uses the same sessions.

A confirmed missing path counts as an answer. A lost session, unreadable subtree, unsupported item or detected change excludes that entire server. Two checked servers can still be compared if a third fails. Fewer than two answers leave the rows unverified. Reconnect separately and refresh the list to use a replacement session.

This read-only operation downloads the contents of regular files for hashing. It does not store a report or use saved credentials. **Stop** and closing the window request cancellation between SFTP calls. A blocked request can take until the connection timeout. Per-server limits are 10,000 entries including the root, 48 nested levels, 4 MiB of relative names and link targets, and 2 GiB of file data. Entered paths may have up to 128 components and 4096 bytes. SFTP metadata checks cannot guarantee an atomic snapshot, especially during concurrent replacements. Compare trusted trees while no one is editing them.

## Build a PDF on macOS

Select one or more local PDFs or single-frame PNG, JPEG, HEIC or TIFF images in one folder. Open **PDF builder** from the selection’s context menu or the command palette. Each row shows a thumbnail, the source file and the original page number.

- Clear the checkboxes for pages to skip. To extract one page, choose **Clear page selection** and select that page.
- Move individual rows up or down or reverse the list. For precise ordering, enter the current row numbers and choose **Select in this order**. For example, `4, 2-3, 1` places row 4 first, then rows 2, 3 and 1. Descending ranges work too. Each row can appear once. Other rows stay available but unchecked.
- Review the thumbnails, choose a new name ending in `.pdf` and click **Save separate PDF**. The output is stored alongside the originals. Existing files are never replaced. **Stop** cancels work before publication. **Show saved PDF** reveals the result in the pane.

**Text covered by annotations can become visible in the new PDF.** The builder recreates page contents and omits annotations, links, forms, bookmarks and digital signatures. It refuses documents with pending redaction annotations. Apply redactions in a PDF editor first. Check the copy before sharing.

After saving, the app verifies the output bytes and rechecks the file, folder and source identities. If it cannot confirm the result, inspect the destination manually. The app leaves the published file in place. A temporary file that no longer matches the original open file is preserved for inspection.

Images are oriented and scaled to at most 4096 pixels on the longer side. Review the result before relying on it. The builder rejects encrypted or restricted PDFs, links and network folders. Limits are 32 files, 200 pages, 64 MiB total input, 32 megapixels per image and 96 MiB of output.

## Compare folders

Open the folders in the two panes and choose **Compare folders** from the command palette. The comparison looks at exact relative names throughout both folder trees, including hidden files. Results show items present on one side, different files and type conflicts. **Show matches** includes the matching files and links. Unreadable folders appear as one error row for the affected branch.

**Size and modified time** compares file sizes and modification times. Comparisons involving SFTP use whole seconds. **By contents** compares the SHA-256 hashes of equal-length files. The comparison treats each symbolic link as a single entry and compares its target path. Comparing is read-only. Use **Stop** to end the scan. The scanner supports up to 100,000 entries across both folders, 32 MiB of path data and 128 directory levels.

On macOS, a comparison stops if a saved SMB volume disconnects or changes. The error names the affected pane and share. An individual branch or file on another volume appears as a read error while the rest of the comparison continues.

## Find duplicates on macOS

Open a local folder and choose **Find duplicates** from the command palette. Start the scan to search that folder and its subfolders. Equal file sizes select candidates for SHA-256 hashing. Equal hashes are then checked byte for byte. The search compares the data fork of regular files. It skips symbolic links and PawCommander staging folders. Hard links to one inode count as one file. The scan supports 100,000 entries, 32 MiB of path data and 128 directory levels and reports changed or unreadable entries.

Each group starts with one file marked **Keep**. Select a different one if desired. Manually mark the other files you want to move to Trash, choose **Review selected**, then confirm. PawCommander checks the versions and contents again before moving a marked file to the system Trash. If anything changed, inspect the reported path and run a fresh search. To restore a file from Trash, drag it back to its original folder shown in Result history.

In an SMB share connected through PawCommander, a disconnected or replaced volume stops the search. If the volume changes after the search, reconnect and run a fresh search before sending copies to Trash.

## Search disconnected disks on macOS

In **Devices → Mounted volumes…**, choose **Index volume…** for a local disk with a volume UUID. Confirm the selected volume before indexing it. PawCommander stores the name of the disk, its volume UUID, index date and relative file and folder names, including hidden names, unencrypted under `~/Library/Application Support/PawCommander/Volume Catalogs`. It reads metadata without opening file contents. Only index disks whose names and paths you want to keep on this Mac.

After unplugging a disk, open **Devices → Disk catalog**. Enter a file name or part of a relative path, then choose **Search**. Search ignores case, shows the first 1,000 matches with disk name, short ID and index date, and counts all matches. These results describe the last index. The disk can remain disconnected. Damaged indexes are excluded.

After reconnecting, choose **Update index…**. PawCommander identifies the volume by UUID even if the mount path changed. An unavailable or ambiguous volume prevents the update. **Stop** interrupts a scan between filesystem calls. A cancelled or failed scan keeps the previous index. **Remove index…** deletes the local index after confirmation and leaves the disk untouched.

The catalog holds 128 indexes. A scan is limited to 2,000,000 entries, 256 MiB of index data, 128 folder levels and 4,096 bytes per path. The skipped count includes protected directories, links, special files and other mounted volumes. The scan does not follow symbolic links.

## Folder snapshots on macOS

Open a local folder in the active pane. Choose **Devices → Folder snapshots → Save snapshot…** in the sidebar. Check the folder and privacy notice before confirming. Each capture has its own date and short ID. Keep multiple snapshots of a folder to compare its current state with different dates.

**Privacy:** Snapshots are unencrypted files under `~/Library/Application Support/PawCommander/Folder Snapshots`. They include the folder path, relative paths including hidden names, volume and file identifiers, permissions, logical and allocated sizes, and timestamps. File contents and link targets are never read. The app uses owner-only permissions and rejects extended access control lists on the snapshot directory or files. Save only names and metadata you want to keep on this Mac. Choose **Remove snapshot…** and confirm to remove one saved measurement. This leaves the original files untouched. You can remove a snapshot even when its source disk is offline.

In the original folder, choose **Compare with folder…** beside the desired date. The app verifies the identity of the folder and reads the current metadata without saving another snapshot. Select **Added**, **Missing**, **Modified** or **Unreadable** to inspect relative paths. Modified includes changes to type, file identity, permissions, size or timestamps. Renaming a file produces a missing and an added path. Changing children can also change the parent folder’s metadata. Matching metadata does not guarantee identical content.

Scans include hidden items and the metadata of symbolic links. Links are never followed. Special files, other mounted filesystems and inaccessible or unstable subfolders appear under **Unreadable**. Their descendants are excluded on both sides. A scan is a sequence of observations. Avoid editing the tree while it runs. If the root identity or directory listing changes, refresh and try again. **Stop** cancels work between filesystem calls. Older measurements stay available.

The store holds 128 snapshots. Each capture supports up to 250,000 objects, 128 directory levels, 4,096 bytes per relative path, 32 MiB of combined path bytes and 128 MiB of encoded data.

## Disk usage over time on macOS

In **Devices → Folder snapshots**, choose **Space trends…** beside the snapshot that should end the comparison. The app reads only saved measurements. The original disk can be offline. Save snapshots on the dates you want to compare. Live changes since the chosen snapshot are excluded.

**Day**, **Week** and **Month** use the latest matching measurement on the previous local calendar day, seven calendar days earlier, or the corresponding date in the previous month. When the previous month is shorter, its last day is used. Both dates are shown in the current local time zone. Matching requires the same path, volume UUID, folder ID and creation date. If either measurement lacks these identifiers, the app cannot compare them reliably and explains the omission. An absent measurement shows the requested date. A snapshot of a replacement folder at the same path cannot supply the missing data.

**On disk** shows allocated file blocks. **Logical size** shows file lengths. Each line gives the signed change followed by the two sizes in bytes. Top-level files and immediate subfolders are listed separately. **All levels** shows nested folders with their relative paths. Each folder includes its descendants. Within each subtree a hard-linked file counts once. Adding individual folder sizes can overstate the total. Shared APFS blocks can also overstate reclaimable space. Directory metadata and symbolic links are excluded.

An absent folder counts as zero when its absence is known. Unreadable objects make the containing folders incomplete. A ≥ sign marks the observed lower bound. If either measurement is incomplete, the app leaves the difference unknown. Fully measured sibling folders remain comparable.

## Restore a Time Machine file on macOS

Select a regular file inside an already accessible Time Machine backup and open **Devices → Time Machine…** in the sidebar. If you selected a live file, the dialog displays its path as a reference. Use **Choose backup file…** to select a corresponding file inside a backup. In the macOS picker you can use **⌘⇧G** to enter a path. You can also start without the original file.

Choose **Find versions**. PawCommander looks for the same relative path under the same computer and volume-store name on that backup disk. Check the backup timestamp and file size. The same path may have held a replacement file. Renamed files and historical volume-name changes are not tracked automatically.

Choose a writable local destination with **Choose folder…** or **Use other pane folder**. Select **Review version…** next to the desired backup date. Confirm the full source and new path with **Restore copy**. Existing files, folders and links are never overwritten. The copy preserves file contents, modification time, resource fork and quarantine. It has owner-only permissions. Other extended attributes, ownership, permissions and ACLs are omitted. Each supported extended attribute is limited to 16 MiB. The app verifies the copied bytes against the chosen version using SHA-256 before publishing. **Stop** interrupts work between file operations.

Supported sources are dated files in a local `Backups.backupdb/<computer>/<date>/<volume>/…` tree and accessible read-only APFS backup mounts under `/Volumes/.timemachine/<disk>/<date>.backup/<date>.backup/<volume>/…`. The app does not mount, unlock or reconfigure backups. It does not enumerate unmounted local snapshots. Connect the disk and make the relevant backups accessible in macOS first. If access is denied, check the permissions and privacy settings for the selected paths. Use the actual dated folder instead of the `Latest` link. The search supports up to 4,096 backup dates and 16,384 entries in a machine directory.

## Analyze disk usage on macOS

Open a local folder and choose **Analyze disk usage** from the command palette. **Start analysis** scans that folder. When volume information is available, **Analyze entire volume** starts at the containing mount and skips other volumes. On macOS, the writable Data volume may have a different root from the system volume. The header reports space available and total capacity from macOS, independently of how much of the selected folder was counted.

Switch views without rescanning or losing your place. Select any folder in the path above the chart to return to it. On a long path, **…** lists earlier folders. Right-click a visible folder in the path to copy its full path. Navigation stays within the scanned folder or volume.

- **Columns** shows up to three consecutive levels of the current path alongside a ring chart. Select a folder or an earlier column heading to change branches.
- **Map** pairs a larger ring chart with a list of sizes and percentages. Each of the five possible rings represents a level of folders and files. Hover over a sector for its path and size. Select a folder sector to enter it or a file sector to see the file in its folder. Click the center or the up arrow to return to its parent within the scan.
- **Tree** lets you expand several folders using the arrows next to their names. The bars use the current folder's total as their common scale. Select a folder name to focus on that branch.

Use **Largest files** for a ranking of regular files in the current branch. The bars and percentages show each file’s share of the current folder. Hover for the full path, exact allocated bytes and file length. Double-click a file or use the folder button on its row to show it in its containing folder within the scan. Use **Folders** to resume browsing the current branch. Expand **Hidden items** for dot-prefixed entries and **Small items** for entries below 0.5% of their parent. The chart combines sectors too narrow to select into **Other entries**. You can still inspect the individual entries in the list.

The scan counts allocated blocks reported by macOS for files and folders, skips symbolic-link targets and counts hard links once, under the first path in name order. APFS clones can share blocks, so the values are estimates of space attributed to the scanned entries. **Stop** keeps the sizes already counted. Incomplete folder sizes are marked as partial, and folders the scan could not measure show **No data**. Expand **Items with scan errors** for the full paths and causes of up to four affected items. The counter shows how many entries have been examined. The analyzer continues through the accessible tree regardless of entry count, combined path length or nesting depth. Memory use grows with the number of entries and the length of their names.

In an SMB share connected through PawCommander, the scan uses only the selected volume. If that volume disconnects or changes, the scan stops and reports the cause. The sizes already counted remain available as a partial result.

## Clean up projects on macOS

Open a local project or a folder of projects and choose **Project cleanup** from the command palette. Select **Scan projects**. The scan looks for Node.js dependencies in `node_modules`, Cargo output in `target`, Python environments in `.venv` and Xcode build output under `DerivedData`. It checks project and build markers before listing a folder. A shared Xcode cache lists matching project folders individually.

Review the paths and estimated allocated sizes. No folders are selected initially. The estimate excludes files with multiple hard links, and APFS clones may share blocks. Symbolic links inside a selected folder move with it. The scan does not follow them or cross onto another volume. It skips unverified trees, including nested repositories, and stops at 100,000 entries, 128 levels or 32 MiB of paths.

Stop active builds before proceeding. Mark the folders you intend to move, choose **Review selected** and confirm **Move to trash**. All contents move together, including any personal files you added. The queue checks the selection again and stops on a change or an error. **Stop** leaves previously completed items in the Trash. Check **Result history** for original paths and recovery messages. If needed, drag a folder back from the Trash to its original parent. PawCommander never empties the Trash.

## File versions on macOS

Open **Settings → Transfers → File versions**, turn on **Save files before replacement**, select 7, 30 or 90 days and choose **Save version settings**. This option starts off. It stores file contents, names, original paths and timestamps locally on this Mac, including contents from SFTP. Copies have no additional encryption. The store is in `~/Library/Application Support/PawCommander/recovery/versions-v1`.

PawCommander saves the previous contents before replacing a regular file during a copy, move, resumed transfer, synchronization, archive update or extraction, or an SFTP editor upload. If the private copy cannot be written and verified with SHA-256, replacement stops. Completed items in a batch stay complete. A later cancellation or error can leave a verified version in the list. With versioning enabled, a sync replacement of an existing folder or symbolic link stops because it cannot be saved as a single regular file.

Find the original path in **File versions**, choose **Restore…** and review the path, time and size. For an SFTP file, select the same account, host and port in the active pane first. Restoration requires the original parent directory. It can recreate an absent file and saves one version of an existing file before replacing it, even when automatic versioning is off. Protected-folder approval and read-only SFTP restrictions still apply.

The history preserves file contents. Restored permissions, dates, ACLs, extended attributes and resource forks may differ. Restoration to mounted SMB shares is unavailable. Deletion, plain renames, Git operations, external programs and changes made outside PawCommander do not create versions.

Expired versions are checked at launch, daily while the app is in use, and when refreshing the list or saving a new retention period. Shortening the period can remove older versions immediately. Turning off automatic versioning leaves expiration active. Locked, damaged or unrecognized records are left alone. Expiration pauses if the storage folder is covered by a protected-folder rule.

## Distribute across disks on macOS

Select files or folders and run **Distribute across disks…** from the Command Palette, or select **Distribute across disks** in **Copy to multiple folders…**. Choose 2–16 separate folders on mounted local disks. Files can come from the Mac or SFTP. Network destinations, links and special files are excluded. A plan accepts up to 4,096 selected roots and 100,000 items including descendants.

**Calculate distribution** checks sizes and free space in the background. The planner tries larger items first and chooses the tightest available fit. Each selected folder stays together. This method may leave an item out even when a different arrangement could fit it. Each folder shows an estimate with an allocation margin and the space that would remain. Folders on the same filesystem and detected sibling APFS volumes share one conservative budget. Replacement never credits space from an existing file. Free space can still change while copying.

Review the numbered destinations and assignments. **Did not fit** items appear first and stay at the source. Use **Edit folders** to adjust the plan, or tick the confirmation and choose **Copy assigned items**. Nothing is moved or split. Each used destination gets an independent, SHA-256 verified job. Standard conflict, protected path and version settings apply.

Each job checks its destination and space again, including before each root. If a folder changes, a different disk is mounted, a source tree changes or space runs short, that job stops. Already completed copies are kept. Review the results before retrying or making a new plan. Saved queue recovery retains the disk checks for unstarted items. Partial files in this mode restart from the beginning because a byte-resume receipt cannot verify this plan.

## Copy to multiple folders on macOS

Select files or folders in a local or SFTP pane. Choose **Copy to multiple folders…** from the command palette. Select from open tabs, bookmarks and SFTP profiles. **Add folder from disk…** opens the macOS picker for a folder on a local disk or mounted volume. Open a specific SFTP folder in a tab before selecting it as a destination.

Choose 2 to 16 separate folders and select **Check destinations**. This reads the selected paths, including SFTP metadata. A missing, nested, duplicate or read-only destination prevents the plan from starting. A selection change requires another check. There can be at most 100,000 selected items across all jobs. Choose **Copy and verify** to submit one job per destination. A full queue rejects the group before submission.

Each job independently checks the reviewed source and destination, resolves conflicts and reads back staged regular files using SHA-256 even when global copy verification is off. Symlinks and empty directories have no file-content hash. **Result history** records each destination separately with the number of regular files that passed readback before publication. A successful readback alone does not guarantee that publication finished.

Use **Retry unfinished items** on the failed destination after addressing its error. The retry retains the original selection, verifies the destination again and excludes completed items. If the device, source or folder changed, review a new plan. Protected folders, SFTP access and optional version saving still apply. The normal parallel transfer limits apply to these jobs, including exclusive use of an SFTP host. Jobs can complete in any order.

## Parallel transfers on macOS

Two independent copy or move jobs can run at once. Queue them with the usual copy or move commands. The footer shows both routes, file progress and separate Pause, Resume and Stop controls. Shift+Esc stops the first displayed job. When an answer is needed, its job moves to the first row. Conflict and protected folder questions appear one at a time and apply only to their own job. Results, verification, retry and undo remain separate in the result history.

Open **Transfer speed** to select **Run transfers one at a time**. This changes future starts. Jobs already running keep their slots. When there are two active transfers each gets half the global bandwidth limit, even if the other is waiting or paused. A lower connection limit still applies. Zero keeps the global rate unlimited.

The queue checks its first waiting job without skipping ahead. Concurrent reads can share local files. A write reserves the whole destination folder, including its subfolders and any names chosen during conflict resolution. A move also reserves its sources. One SFTP host is reserved across accounts, ports and jump routes. A missing path, a symbolic link as the selected source, more than 256 local roots, a cut from the clipboard or an operation without a known transfer plan runs separately. The queue checks local filesystem identities in the background.

For servers reachable under different names or mounts, select sequential transfers if they can point to the same storage. External changes to paths after the check can also invalidate the comparison. Optional queue recovery handles unstarted items separately from interrupted transfers.

## Protected folders on macOS

Open a local or SFTP folder, choose **Settings → Transfers → Protected folders** and press **Protect current folder**. The list belongs to this application profile and stays on this Mac when portable preferences are transferred. Wait for the operation queue to finish before changing the list. Removing a rule requires a separate confirmation.

PawCommander asks for a one-time approval before a built-in operation deletes, moves, renames or replaces an item in a protected folder. The same applies to moving an item into that folder and to deleting or moving its parent. Read the affected paths, mark **I reviewed the protected paths**, then select **Allow once**. Use **Cancel** or Escape to decline. An ordinary name conflict never grants this permission. A retry or an undo asks again. Archive edits affect the containing archive file. Extraction checks each approved replacement before changing it. Cancelling leaves any earlier completed entries intact.

Protection applies to paths. It checks the selected folder and the resolved path recorded when the rule was added. Review the list after intentionally moving a protected folder or reconnecting a volume. For SFTP use the same host, user and port. Add a separate rule for another hostname or mount that reaches the same files. Creating a new file without replacing an existing one is allowed. External editors, Finder, other application instances, scripts and terminal commands can still modify files. Saving a working copy back to SFTP through PawCommander is checked. Use operating system or server permissions to enforce access restrictions.

A Git branch switch can replace or remove tracked files. PawCommander checks the whole working tree when the target tree differs and checks Git metadata folders for both branch creation and switching. A protected subfolder can therefore trigger a warning even when that specific folder has no changes.

## Tags and collections on macOS

Select local files or folders and open **Tags and collections** from the command palette. Create or choose a collection, then click **Add selection**. Enter comma-separated PawCommander tags when adding several objects. Select an existing row to edit its tags, use **Filter by tag** to find tagged items, or choose **Show in pane** to select the item at its current location. Removing an item or a collection removes its saved references. The files and folders stay where they are.

To edit the system tags of one local file or folder, right-click the item and choose **Finder tags…**, or select it and use **Finder tags for selection…** in **Tags and collections**. Choose a color, enter a name and click **Add tag**. Select an existing tag to change its name or color with **Update tag**, or choose **Remove tag**. Review the before and after lists and click **Apply Finder tags**. Cancel discards the draft.

When activity recording is enabled, confirmed Finder tag changes appear with the local path. Tag names and colors stay out of the feed.

To exchange tags, select a saved, available member and choose **Finder tags and collection…**. Select Finder names and click **Copy names to collection** to add them to that member. In the other direction, choose a color and click individual collection names to add them to the Finder draft. Apply the draft to write it. Collection tags store names only. A matching Finder tag keeps its color. A member can carry up to 16 collection tags of up to 48 characters each, without commas or surrounding spaces.

PawCommander edits only the Finder user tags on the selected item. It leaves file data, other attributes, children and Finder’s global tag settings alone. Links, nonlocal volumes and malformed or oversized tag lists are unavailable. Closing the editor leaves collection tags already copied to the member in place. If the file or its tags changed after preview, reopen the editor and review the current list. Avoid editing the same item concurrently in another app. macOS does not provide an atomic compare-and-set for this attribute.

Opening a collection or clicking **Refresh** checks its references. PawCommander finds renamed or moved objects on volumes with stable file identifiers, including APFS. A missing item stays in the collection with its last known path and an explanation. To reconnect it, select the intended file or folder in the pane, open the collection, select the unavailable row, and choose **Relink to selection**.

To transfer a collection, open its common parent folder first. Under **Import and export collections**, enter a filename ending in `.pawcollection.json` and choose **Export to this folder**. The export includes paths relative to that folder and the assigned tags. Copy the exported file together with the referenced directory structure. In the destination folder, select the JSON file, open **Tags and collections** and choose **Import selected file**. All paths must resolve within that folder and have the expected file or folder type. An existing collection with the same name keeps its entries, and the imported collection receives a numbered name.

An import or export error names the collection file. If a particular entry caused the error, the message also shows its position and path. Export preserves files already using the chosen name.

Portable collections also work on SMB shares. If a PawCommander connection drops or the mounted share changes during import, the collection stays out of the catalog. An SMB export uses an unused filename. If the connection drops after creation and the export reports an unconfirmed write, check the new file before retrying.

## Document checklists on macOS

Open a local folder and choose **Document checklist…** in the Command Palette. Enter a template name and one requirement per line. A label before the vertical bar is optional. For example

    Passport | ID-?.jpg
    Invoice | bills/invoice*.pdf
    contracts/signed.pdf

Use relative paths, with literal folder names. In the filename, `*` matches any number of characters and `?` matches one character. Filename matching ignores case and normalizes Unicode. Blank lines are ignored. Checks stay within the named folders. A single file may satisfy several independent requirements.

**Save template** keeps the name and rules in your local profile. **New template** starts another list. Choose a saved template to edit or delete it. The app asks before discarding drafts or deleting a template. A profile holds up to 32 templates with 64 requirements and 8 KiB of rules each. A relative path may have up to 16 folder levels.

**Check folder** also works without saving a draft. The report lists each requirement and lets you filter by status. **Present** means one matching regular file could be opened for reading. **Missing** means there was no match or a required subfolder is absent. **Ambiguous** means multiple matching names, with up to five examples. **Unavailable** covers access failures, links, non-regular files, changes during a scan or folders over 100,000 entries. Before displaying a report, the checker revisits each folder, including those initially missing, and rechecks every single readable match. A detected change makes the affected requirements unavailable. Files can still change after a check. The checker does not inspect document contents, follow links inside the folder, modify files or store reports. Choose **Check again** after a change.

## Create files from templates on macOS

Open a local or SFTP folder and choose **New file** from the command palette. Choose blank text, Markdown, JSON, CSV or a saved template and enter the file name. Built-in templates let you edit their contents and select UTF-8, UTF-8 with BOM, UTF-16 LE or BE with BOM, Windows-1251 or Windows-1252. If the text contains characters that the chosen encoding cannot represent, the dialog asks you to change the encoding.

To reuse a file, select it in the pane before opening **New file** and choose **Selected file** as the template. **Save as template** stores a copy in PawCommander's settings for later use. You can also save an edited built-in template. File-based templates preserve the original bytes and accept files up to 4 MiB. After a name conflict, the form keeps your draft so you can enter a different name. PawCommander creates the file without replacing any existing item and selects the new file in the pane.

The library supports up to 64 templates and 16 MiB of saved template data. If saving fails, the dialog shows the source error or the limit reached. The draft remains available for correction.

## Transfer with compatible names on macOS

Open two local folders, select regular files or folders in the source pane, and choose **Transfer with compatible names** from the command palette. Select **Copy** or **Move**, then choose **Preview names**. The preview lists each proposed path and the reason for the change, including changes within selected folders. Choose **Copy with these names** or **Move with these names** to apply the reviewed plan.

The preview replaces Windows and FAT forbidden characters, prefixes reserved device names, trims trailing dots and spaces, and composes Unicode as NFC. It shortens names for the destination's length limits and uses numbered suffixes for case or Unicode collisions. Compatible names already in the selection keep priority over rewritten variants. The operation checks the source tree and the destination names again before applying the plan. [Windows file naming](https://learn.microsoft.com/en-gb/windows/win32/fileio/naming-a-file), [exFAT filename rules](https://learn.microsoft.com/en-us/windows/win32/fileio/exfat-specification), [Unicode normalization](https://www.unicode.org/reports/tr15/).

On FAT and exFAT, the preview reserves space and names for macOS `._` metadata files. It gives selected files using that prefix a distinct name on the destination. On exFAT, files appear as PawCommander copies them. After an interruption, the result identifies any unfinished output for inspection. [AppleDouble file format](https://datatracker.ietf.org/doc/html/rfc1740#section-5).

**Move** uses an exclusive rename to hold the original tree and verifies the copy before removing files. For a FAT, exFAT or read-only source, choose **Copy**. This command transfers the contents of local regular files and folders and attempts to preserve permissions and timestamps. The plan is limited to 100,000 entries and 32 MiB of paths. The destination limit counts macOS companion files when applicable.

## Sync events on macOS

Save a profile in **Folder synchronization**, then select **Sync events** in the sidebar. Choose the profile and add up to eight observations. The first matching observation shows a proposal in the sidebar. A proposal itself never starts synchronization.

- **Left disk** or **Right disk** uses a profile folder on a separate local volume connected when you add the event. The disk is checked every eight seconds. Keep the original mount point and profile folder. Recognition requires an unambiguous volume UUID. A matching name alone is insufficient. A disk already present can produce the first proposal.
- **Left SFTP** or **Right SFTP** checks the selected folder every 30 seconds in the same authenticated session and route. Connect manually first. Background checks never prompt for credentials, open new network connections or read file contents. Reopen the session if it has expired.
- Choose a local hour and minute, then **Add daily event**, or choose **Start now, repeat daily**. The first check at or after the selected minute while enabled proposes that day's run. A repeated local hour does not repeat a delivered event. Time missed before starting or on earlier days is skipped.

Choose **Preview profile…** to build the standard plan with the saved pair, direction, exclusions and delete setting locked. Review its copy, replace and delete rows. **Apply plan** is still a separate action in the regular queue, with the usual safeguards. A disk or server event is checked again for preview and at queue dispatch. Closing the preview or choosing **Dismiss event** consumes that occurrence. The next attachment, newly authenticated session or next scheduled day can produce a fresh proposal.

**Pause** clears the current proposal and stops further checks. **Remove event** forgets its settings without changing the synchronization profile. Events store a fingerprint of the profile, the condition and the last day offered for schedules. Editing or removing a profile invalidates its events. After relaunch, choose **Start watching** to resume a saved event. An already connected disk or server is a new observation after relaunch.

## One-way folder synchronization on macOS

Open the two folders and choose **Folder sync preview** from the command palette. Select the source direction and choose **Build plan**. The preview lists each planned copy, replacement and deletion by relative path. It compares regular files by SHA-256 and symbolic links by their target paths.

Enable **Remove destination-only items** to include extra files and folders from the destination. When a file replaces a folder, the preview lists the affected descendants as deletions. **Check plan** reads both folders again and identifies the changed path. Build the plan again after editing either folder. If a read fails or an entry changes during planning, the preview shows which folder was being read, the path and the cause. Overlapping folders, name collisions and unreadable entries prevent a complete plan.

On macOS, both sync directions verify saved SMB volumes when building or checking a plan. If a volume disconnects or is replaced, PawCommander reports the affected folder and stops the check. After reconnecting, build a fresh plan to review the current folders.

Choose **Apply plan** to queue the displayed changes. When the job starts, PawCommander checks both folders again. If the plan has become stale, the job ends before changing files. Copies and replacements are checked in private staging before publication. The job processes destination-only deletions after the copies and replacements. Local deletions go to the Trash, and deletions from an SFTP folder are permanent.

Use **Stop** to stop before the next change publishes. **Result history** shows completed paths and the active operation's outcome, path and cause. A failed check of a staged copy or held original identifies the item and the temporary path where it was checked. If publication or restoration cannot be confirmed, the result gives the temporary folder to inspect.

For a saved SMB destination, synchronization stages changes in a private folder on the verified share. An unconfirmed publication stops the job and preserves the staging folder for recovery. Already confirmed changes stay in **Result history**.

## Two-way folder synchronization on macOS

In **Folder sync preview**, choose **Both directions** and **Build plan**. The first comparison shows copies for items present on only one side and flags different versions of the same path. If the folders already match, choose **Save common state**. PawCommander checks both folders and saves fingerprints for that pair. The same record is used when the panes are swapped or the app is reopened.

Later plans use the saved state to distinguish new items from deletions. If both versions changed, choose which version to keep. When an item was edited on one side and deleted on the other, choose the edited version to restore the item or accept the deletion. A choice for a disputed folder applies to its contents. Review the resulting actions before choosing **Apply plan**. The queue rechecks both folders and saves the new common state once both match the planned result. Local deletions go to the Trash. SFTP deletions are permanent.

After a stop or interruption, build a fresh plan for the same two folders. Differences from an interrupted run require a choice before you can apply the new plan. If PawCommander reports a retained staging folder, use the displayed path to inspect the copies. An original held during replacement or deletion is under `previous` inside that folder. Restore it if its original name is free. Save any other needed versions outside both synchronized folders and move the retained staging folder out of the pair before building a new plan. If the folders match after recovery, **Save common state** completes the review.

If PawCommander cannot read or save the common state or run record, the message identifies the affected file and cause. **Result history** keeps file changes that already completed. Once the storage issue is resolved, build a fresh plan to check the current state of both folders.

## Sync profiles on macOS

Open the two local or SFTP folders, then open **Folder sync preview**. Choose the direction and exclusions, then use **Save profile** to name this setup. A profile keeps the two folder locations, the direction, exclusions and the one-way option to remove destination-only items. You can build a fresh preview for a saved pair while browsing elsewhere. Use **Use folders from panes** to replace a saved pair and **Update profile** to save edits or rename it.

Enter one exclusion per line. A name such as `*.tmp` or `.git` matches at any depth. Use `cache/previews` for a path from the folder root, or `./cache` to match `cache` only at the root. `*` and `?` match within a name. Matching is case-insensitive. Excluding a folder also excludes its contents. The preview counts each excluded folder once per pane. Deleting or replacing a folder that contains an excluded item stops planning and identifies the protected path.

The list supports up to 64 distinct rules within 8 KiB of text. The preview and profile editor show the line to fix when an exclusion is invalid or adds a rule beyond the count limit.

Changing the exclusion rules starts a new comparison scope for two-way sync. The next verified save or successful application establishes the shared state for that scope.

## Git file history on macOS

Select a regular local file, then choose **Git file history** from its context menu or the command palette. The list starts at the current commit (HEAD). Select a commit to see the author, date, summary, full commit ID, path and changes against its first parent. A merge that took an unchanged version follows that parent. Renames with identical content are followed when unambiguous. For small changesets the reader can also recognize an edited rename using Git similarity detection.

Choose **Extract a copy** to write the selected version beside the current file. Check the proposed name first. It includes a short commit ID and a number if needed. If another file takes that name, the original and the existing destination stay intact. Choose **Find another available name** and try again. Extraction uses the stored bytes of the Git blob. Line-ending conversions, external filters, Git LFS downloads and hooks are never run. A Git LFS pointer remains a pointer. The new copy is an ordinary untracked file.

The reader uses local Git objects. It never switches branches, stages files or overwrites the working file. Uncommitted changes are outside the comparison. A file must have a regular version at the same path in HEAD. Symlinks and submodules are excluded. History is capped at 300 changes or 6,000 visited commits. The panel warns about incomplete history, including missing parents and large or ambiguous rename searches.

Line comparisons are for UTF-8 text up to 512 KiB and 20,000 lines per side. The preview shows up to 1,500 lines, about 128 KiB of changes, with a limit on very long lines. A binary file or larger version still has size information. Copies are available for versions up to 32 MiB. Close the panel to stop browsing. A copy already submitted to the file queue continues there.

## Compare Git branches on macOS

In a local working tree, open **Compare Git branches** in the command palette or the **Git branches** window. The two read-only panes start at the repository root. The left side starts at HEAD. The right side opens a different local branch when available, otherwise the first parent or HEAD.

Choose branches or tags from either menu or type an exact branch name, tag, HEAD or unique commit SHA (7–40 hexadecimal characters). Use a full name such as `refs/remotes/origin/main` to disambiguate. **Use commit IDs** fills both inputs with the current full hashes. Choose **Compare revisions** to apply both fields. Commit IDs stay fixed while you browse, even if a branch moves. Compare again to resolve the current names. **Swap sides** exchanges the pinned versions.

Both panes follow the same relative folder. Rows align by exact name. Right-only entries follow the left list. Select a folder to descend, including a folder present only on one side. Select a file to compare its committed contents. On a file/folder conflict, choose the file side for a patch or the folder side to inspect its children. The panel displays link data without following it and shows submodule commit IDs without opening submodules. **Differences only** skips identical entries, including identical subtrees.

A page displays up to 128 entries and scans up to 4,096 tree entries. Use **Next page** to continue if a block contains only filtered names. The picker offers up to 256 revisions. Text patches use the same limits as Git file history. Binary and large files retain their object IDs, modes and sizes. Close or stop the reader at any time. Pending edits, index conflicts and files outside the selected commits stay untouched. There is no checkout, network access, extraction or staging in this view.

## Follow a log on macOS

Select a regular local or SFTP file and choose **Follow log** from its context menu or the command palette. The viewer reads the tail about once a second. It keeps up to 256 KiB and 3,000 lines in memory. The first line can be partial. Invalid UTF-8 is displayed with replacement characters.

**Pause reading** freezes the display. **Resume reading** catches up from the last displayed position within those limits. **Filter lines** narrows the view. **Errors only** shows lines containing error, fatal, panic, exception, ошиб or chyba, ignoring case. Search underlines matching rows. Previous and next jump between them and pause reading. Close the window to stop polling.

The viewer detects truncation, a change to the last 128 previously read bytes and local file identity changes. SFTP cannot distinguish a replacement that retains the same overlap and is at least as large. A temporary outage keeps the last view. SFTP polling only uses an open session. Reconnect in the file manager to resume. Closing the viewer stops further reads after any pending system call returns. The viewer never writes to the log.

## Compare files

Select one regular file in each pane and choose **Compare files** from the command palette. Local and SFTP files can be compared. The result shows both sizes and the first differing byte. For text, the dialog shows additions, removals and neighboring lines with their original line numbers. **Show matches** expands the rest of the text. Byte differences remain visible when decoded lines match across encodings or line endings.

The built-in comparison also works with files on SMB shares in macOS. If a saved volume disconnects or changes, the window reports the affected pane, file and share.

Text comparison accepts UTF-8 and auto-detects UTF-16 with a byte-order mark. It supports up to 2 MiB and 30,000 lines per file. The viewer shortens very long displayed lines and can group extensive edits into one block. Comparison by bytes also works for binary files and files beyond the text limits. Use **Stop** to end the comparison. If a file becomes unavailable or changes, the dialog shows the affected pane, path and cause. Choose **Compare again** after resolving the problem.

For two local files, **Open in external tool** hands both paths to the executable set under **Settings → Tools**. The executable accepts the left and right paths as its two arguments. An empty setting uses FileMerge when PawCommander finds it. Use **Check again** to refresh automatic detection. [Apple's FileMerge command reference](https://developer.apple.com/documentation/xcode/xcode-command-line-tool-reference)

## SHA-256 manifests

Select regular files in a local or SFTP folder and choose **Create SHA-256 manifest**. Enter a new filename to save their checksums in the same folder. The default is `SHA256SUMS`. The operation preserves existing files and publishes the manifest after reading all selected inputs. The output uses the [GNU checksum format](https://www.gnu.org/software/coreutils/manual/html_node/cksum-output-modes.html).

Select a manifest and choose **Verify SHA-256 manifest** from the command palette. The context menu also offers this action for `SHA256SUMS` and `.sha256` files. Verification reads paths relative to the manifest's folder and accepts standard untagged and tagged SHA-256 records. Paths through symlinks receive a read error. Invalid paths and duplicate entries cause a manifest error. Up to 16 MiB and 50,000 entries are supported. Use **Stop** to cancel and **Result history** to see matches, changed files, missing files and read errors.

On macOS, manifests can also be created and verified on SMB shares. Creation uses an unused name. If the saved SMB volume changes during verification, the history keeps the completed checks and shows where verification stopped.

## Flat file view on macOS

In a local or connected SFTP folder, choose **Flat file view** in the command palette. One pane lists regular files throughout that folder, including hidden files. The other pane stays available for choosing a destination. Entering this view ends linked navigation. While the flat list is active, use its own selection and actions. Switch to the ordinary pane to work with the shelf. Select **Name** or **Folder** to sort by name or full path, then select the same heading again to reverse the order. Each row shows the folder relative to the starting folder. Hover over a row to read the full path.

Click a row to add or remove a file from the selection. Move with ↑ and ↓ and hold Shift to select a range. With one file selected, press Space or choose **Quick Look**. The preview follows the current row. Inside the viewer, browse with ← and → in the current sort order. Press Escape or Space to close the viewer and keep your current selection. In narrow panes, hover over a toolbar icon to see its action and shortcut.

Press Enter, double-click a row or choose **Show in folder** to return to the original folder with that file selected. **Copy to the other pane** sends up to 1,000 files to the displayed destination through the usual copy queue. Files are copied by name into a single folder. Copy files with matching names separately. **Refresh** starts a fresh scan and clears the selection. **Stop** cancels the scan or preflight check. **Close** or Esc returns to the normal pane.

The listing skips symbolic links below the starting folder and stops at 64 directory levels, 100,000 files, 200,000 visited entries or 32 MiB of paths. SFTP scans use the current session, examine up to 20,000 entries and have a 60-second time budget. A pending filesystem or network request may take longer to return. **Partial listing** identifies skipped branches, read errors or a limit. Hover over it for details.

## Search and Zed

`Cmd/Ctrl+F` filters names in the current folder. Clear the filter with the × button. To search the same text in subfolders, click the magnifying glass beside the filter or press `Cmd/Ctrl+Shift+F` while editing it. This starts a fresh name search without previous exclusions or filters. Wildcards such as `*.rs` work in the search window.

Use the toolbar search button or `Cmd/Ctrl+Shift+F` outside the filter to open Search. **File name** searches the indicated local or SFTP folder and its subfolders. Press Enter to search. For local names, enable **As you type** to search after a short pause once you type two or more characters. With the query field focused, use Up and Down to select a result, then Enter to reveal it in the active pane. You can also double-click a result.

Choose **Quick Look** or press `Cmd/Ctrl+Y` on a selected result to preview the file without leaving Search. Space still types a space in the query. In the docked results pane, select a single file and press Space while its row has focus. Inside Quick Look, use ← and → to browse the results. Multiple matches from one file share one preview. Escape or Space closes the preview and keeps the current selection. Folders and symbolic links have no file preview.

Under **Filters**, comma-separated exclusion masks skip matching names and prune matching directories. **Reset filters** also clears exclusions. Folder search skips symlink branches and returns up to 1,000 results. It reports incomplete coverage if it cannot read a branch or reaches the traversal limit. You can cancel the search and reveal a result in its parent folder.

SFTP search matches names and uses the existing authenticated SFTP connection. Each result starts with the file or folder name. Hover over a result to see its server-resolved SFTP address. The default depth is 8, with direct children at depth 1. Change it under **Filters**. Set **SFTP search time limit** to 1–60 seconds, with 15 seconds as the default. A search examines up to 20,000 directory entries. At the time or traversal limit, PawCommander shows the results collected so far. Cancel and the time limit stop the walk between SFTP requests. An in-flight request can still take its normal SFTP timeout.

**Locate index** uses `locate` or `plocate`, with a 15-second wait limit for the query. The search window and results pane show the database paths PawCommander can determine and their file modification times as freshness estimates. The index can omit restricted folders and contain stale paths. When you try to reveal a missing result, PawCommander removes it from the current list and keeps the search open. Check **Settings → Tools** to see detected tools. On Windows, compatible command-line tools must be available in `PATH`.

In a local folder, choose **File text** for a literal query or **Regular expression** for a regex. Matching runs line by line and is case-sensitive by default. Results show the path, line number, and a text excerpt. Search skips files over 1 MiB, files containing a NUL byte, and files with invalid UTF-8. Regex search also skips lines over 64 KiB. The result list holds up to 1,000 matching lines.

Open **Filters** to combine entry type, extension, size, modification date, and depth with your query and exclusions. Size and extension apply to regular files. Size bounds are inclusive and share the selected unit. Enter dates as `YYYY-MM-DD` in local time. The **Modified through** date includes the whole day. Set a maximum depth from `1` to `64`, where `1` searches the starting folder's immediate children. You can leave the **File name** query empty when a filter is set.

Choose **Save search…** and enter a name to reuse the query, scope, exclusions, and filters after restarting PawCommander. Select the name under **Saved searches** to run it again. Folder searches scan the saved folder even when a pane is open elsewhere. A saved SFTP search also restores its time limit and requires a connection to the saved server. A saved Locate search queries the currently configured index. Use the **…** menu to rename or remove a saved search.

Choose **Show in results pane** to keep the current results visible while you browse other folders. Select a result to open it or show it in the active pane. Select one or more files and choose **Copy to the other pane** to copy to the displayed destination. Multiple matching lines from a file select it once. If a selected path has disappeared, its rows are removed. Review the remaining selection before retrying a copy.

**Open in Zed** sends a local path or an SSH URL to Zed. Normal opening of a remote file uses a bounded content check to recognize text (UTF-8 or BOM-marked UTF-16); explicitly choosing Zed bypasses that check. Other remote files must be copied locally before opening in external apps.

Zed establishes its own SSH connection using its SSH configuration and authentication. PawCommander's stored secrets are not passed to Zed. A server must allow full SSH access and execution of Zed's helper; SFTP-only access is insufficient. Zed may install its remote server under `~/.zed_server`. Edits are saved on the server; the visible folder updates automatically, or use `F5` to refresh immediately. See [Zed Remote Development](https://zed.dev/docs/remote-development).

### Search by phrase on macOS

In local folder search, choose **Search by phrase**. Type a short description in English, Russian or Czech, or click the example. Choose **Convert to filters**. This changes the search form only. Check the folder, exclusions, dates and size, edit them if necessary, then choose **Search**. Cancel before conversion to keep your current settings.

For example, “PDF over 5 MB in Downloads from the last two weeks” selects regular PDF files modified over 14 local calendar days including today, with a minimum size of 5,000,001 bytes. “PNG under 2 MiB yesterday” searches within the current search folder. Decimal MB and binary MiB are distinct. “Downloaded” refers to the Downloads folder. Dates use the modification time recorded by the filesystem.

The local parser recognizes one common extension, strict upper and lower bounds with whole units, today, yesterday, a number of days or weeks, and Downloads. Enter sizes in whole units, for example 500 KB for 0.5 MB. Fractional sizes, unrecognized terms and conflicting terms require editing. Conversion clears the name field, replaces the filter fields and preserves exclusions. The phrase is never sent to a service.

## Open a terminal in the current folder

On macOS, right-click the current folder in the pane's address bar and choose **Open Terminal Here**. The same command is available in the command palette (`Cmd+Shift+P`). Apple Terminal opens in the current local folder.

From an SFTP folder, the command opens a separate interactive OpenSSH session in Terminal. The server must allow an SSH shell and a PTY. OpenSSH uses the host, port, account and optional key-file path from the SFTP location. It handles host trust and authentication using its own configuration, agent and prompts. You can enter the password or unlock the key in Terminal if prompted. Key-file names containing OpenSSH expansion syntax use its `IdentityFile` environment expansion, available in OpenSSH 8.4 and later.

### Embedded terminal

On macOS, choose **Open Embedded Terminal** from the same folder menu or from the command palette. The bottom panel starts an interactive local shell or SSH session in the selected pane's current folder. The header shows that starting folder. Opening the action again focuses the running session. Run `cd` inside the shell to change its working folder while browsing in the file panes.

Drag the panel's top edge to resize the terminal and its PTY. Use the trackpad or wheel to scroll through output, drag to select text, and use `Cmd+C` or `Cmd+V` to copy or paste. `Ctrl+C` goes to the terminal session. **Close Terminal** ends the managed session and closes the panel. When the shell exits, its output stays available until you close the panel or open a new session.

### Link a local zsh session to a pane

On macOS, choose **Open Linked Local zsh** from the current folder's menu or the command palette. This starts the system zsh without your personal startup files. If you already have a different terminal open, finish your work and close it first. PawCommander leaves its input and running jobs alone.

**Link to active pane** starts on. Opening a local folder or switching tabs sets the requested working folder. The shell waits for an empty primary prompt and applies only the latest request. You can finish typing and run a command in its original folder. Changes made inside zsh, such as `cd`, update the active pane at the next prompt. An SFTP tab, an archive or the flat file view pauses the link. The header shows the working folder and any pending change.

Turn the checkbox off to browse independently and cancel a pending change. Turning it back on uses the active local pane. If zsh cannot enter a folder, the shell stays in its previous folder. Choose a different folder or toggle the link to retry. The saved profile remembers the last confirmed local folder. Opening the application never starts a shell or replays commands.

## Accessibility

On macOS, enable **Quick Look in the main window** under **Settings → General** to keep the preview, OCR and local summary controls in the main accessibility tree. Press Space on a file to open the viewer and Escape to close it. The setting is specific to this Mac. By default Quick Look opens a separate window.

Open **Settings → Appearance** to choose an interface scale from 90% to 150% or enable high contrast. Both choices are saved. `Cmd/Ctrl+=` and `Cmd/Ctrl+-` change the scale, and `Cmd/Ctrl+0` resets it to 100%.

Press `F10` to focus the Settings gear on the toolbar. `Tab` and `Shift+Tab` move between controls, and `Enter` or `Space` activates the focused button. In the file area, Up/Down selects and focuses files, and `Shift` with Up/Down extends the selection. `Shift+Space` toggles selection of the focused row, and `Enter` opens it. The default `Tab` binding switches panes from the file area when both panes are visible.

List rows and grid tiles expose their full names, types, and selection states to screen readers. Screen reader activation toggles a file's selection. Keyboard focus can move to a file without changing the selection.

## Keyboard shortcuts

On macOS, choose **Help…** from the gear menu for a quick orientation and a searchable command reference. Search by words in the command name to see its current binding, including changes you saved in Keyboard Shortcuts. Use **Open Command Palette** to keep your search and run an available command.

Choose **Command Palette** from the gear menu or press `Cmd/Ctrl+Shift+P`. Type words from a command name to filter the list, use `↑` or `↓` to select an available command, and press `Enter` to run it. Press `Esc` to return to the previous control. The list shows the shortcuts from your active profile, including custom bindings. You can run a command from the palette even if it has no shortcut.

Open **Settings → General → Keyboard Shortcuts** to view and change bindings. Click a binding and press the new shortcut. If it is already assigned, PawCommander shows which action uses it. Clear that action's binding first if you want to reassign the key. Press `Esc` to stop recording. Use **Save** to apply and remember your changes, or **Cancel** to discard them.

The **Commander** profile changes the function row. `F3` toggles the details panel, `F4` opens the selected file in Zed when available, `F5` copies to the other pane, `F6` moves to the other pane, `F7` creates a folder, and `F8` opens the deletion confirmation. Refresh moves to `Cmd/Ctrl+R` and the dual-pane toggle moves to `Cmd/Ctrl+Shift+D`. Copying and moving between panes require both panes to be visible.

Choosing another profile replaces custom bindings in the editor. **Reset to defaults** restores the Default profile. Save to keep either change. Clipboard shortcuts, Up/Down selection and `Esc` are fixed. Use a function key, a supported navigation key, or a key with a modifier. System and native menu shortcuts may take precedence. On macOS this includes `Cmd+H`, which can hide the app.

### Default profile

| Action | Shortcut |
| --- | --- |
| Show / hide the second pane | `F3` |
| Switch panes | `Tab` (from the file area) |
| Focus toolbar | `F10` |
| Open Settings | `Cmd/Ctrl+,` |
| New / close tab | `Cmd/Ctrl+T` / `Cmd/Ctrl+W` |
| Back / forward | `Alt+Left` / `Alt+Right` |
| Parent folder | `Alt+Up` |
| Enter a path | `Cmd/Ctrl+L` |
| Filter current folder | `Cmd/Ctrl+F` |
| Search local or SFTP folders, or indexed paths | `Cmd/Ctrl+Shift+F` |
| Open the command palette | `Cmd/Ctrl+Shift+P` |
| Show / hide hidden files | `Cmd/Ctrl+H` |
| Refresh | `F5` |
| Select all | `Cmd/Ctrl+A` |
| Copy / cut / paste | `Cmd/Ctrl+C` / `Cmd/Ctrl+X` / `Cmd/Ctrl+V` |
| Move on paste (macOS) | `Option+Cmd+V` |
| Rename | `F2` |
| Local properties | `Alt+Enter` |
| Create folder | `Cmd/Ctrl+Shift+N` |
| Delete with confirmation | `Delete` / `Cmd/Ctrl+Backspace` |
| Open focused or selected item | `Enter` |
| Quick Look | `Space` |
