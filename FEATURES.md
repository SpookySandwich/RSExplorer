# RSExplorer

RSExplorer is a file manager for Windows 11 written in Rust with GPUI Fast.
The Windows 11 File Explorer captures under `tools/compare/out/reference`
are the source for visual and interaction tests. See the
[comparison guide](tools/compare/README.md) for the fixtures, commands
and known sources of variation.

## First launch

The first ordinary launch shows **Welcome to RSExplorer**. Opening a specific folder or using Win+E goes directly to the requested location. Existing tabs and preferences are preserved. Select **Start browsing**, press Enter with the page focused, or press Escape to finish. To make RSExplorer the default file manager later, open **More options (…) → RSExplorer Settings**. Closing the welcome window also counts as a visit.

Unless the setup has installed it, Windows then asks for approval to install the [search service](README.md#the-search-service). If you refuse, searches read the folders, and you are asked again the next time you start RSExplorer itself rather than a folder through it. When the setup has just asked, the RSExplorer that it starts does not ask a second time. A copy without `rsexplorer-index.exe` beside it never asks. Uninstalling RSExplorer removes the service and its index, for the portable version with `RSExplorer.exe --uninstall`.

## Choosing a default file manager

Open **More options (…) → RSExplorer Settings** and turn on **Default file manager**. Read
the confirmation and keep the executable at the location it shows. This is
optional and affects only the current Windows account.

* RSExplorer records the existing handlers and registers folder, drive and
  Explorer launch commands in one transaction. Windows still owns the
  desktop and taskbar. Opening a folder through a registered verb can use
  RSExplorer. Programs that run `explorer.exe` directly or use Windows' own
  reveal-and-select service can still open Explorer.
* As the default file manager, RSExplorer starts at sign-in and opens Win+E
  at the location chosen in Explorer settings. File requests and Win+E use
  the same instance. RSExplorer tries Windows hotkey registration first and
  handles only Win+E with a keyboard hook if Windows reserves that shortcut.
  It saves no keystrokes. The setting applies only to the signed-in user.
* Before moving or deleting RSExplorer, turn off **Default file manager** in
  **RSExplorer Settings** or launch `rsexplorer.exe --restore-defaults` and
  confirm. Restoring releases Win+E, removes RSExplorer's sign-in entry,
  restores saved values and leaves unrelated changes by other apps in place.

## Current behavior

| Area | Implemented | Relevant limits |
| --- | --- | --- |
| Windows and tabs | Tabs carried within the strip, into another window or out into one of their own, tab overflow, keyboard navigation, middle-click actions and F11 | Test mixed-DPI window moves and snap controls on physical displays. |
| Navigation | Editable breadcrumbs that follow the way a folder was reached, Windows' own list of completions, history, tree expansion, type-to-select, splitter dragging and per-tab state. Files dropped on the tabs or bars go to the folder in view, and folders dropped between two pins are pinned there. The address bar also opens programs, web addresses, `file:` and `shell:` names, Control Panel links and places by name. | Third-party namespace extensions and portable devices have partial coverage. |
| Folders | Eight layouts, compact view, item check boxes, selection, grouping, column filters, native heading menu, per-folder state and typed media columns. New and renamed items stay where they land until the list is sorted again or refreshed. | Folder templates and available columns depend on the local Shell. |
| Side panes | Details for single and multiple selections, previews through the handlers Windows has registered (text, web pages, PDF, Office, fonts and others), pictures and film frames, keyboard switching | What can be previewed depends on the handlers installed. They run in a separate process, usually with fewer rights, which is ended if it stops answering. Most ask with **Preview anyway** before they show a file from the Internet. Files that are only in the cloud are not downloaded for a preview. |
| Menus | Quick actions, the commands Windows has registered for the type of the item, app extensions, Share with, AI actions, cascading menus, command overflow, keyboard navigation and native Show more options | A menu can extend past the main window within the monitor work area. If the commands exceed that space, the wheel and keyboard reach the rest. The scroll indicator appears only for overflow during interaction or when Windows requests visible scrollbars. |
| Files | Shell-backed copy, move, rename, recycle, delete, shortcuts, archive commands, Undo and Redo where available, clipboard and OLE drag support. Programs, scripts and shortcuts take files dropped on them, and a right-button drag asks with Windows' own menu. How many files open at once is up to the command that opens them. | Shell history and available actions depend on the active provider. A few programs add their rows only inside Windows' own Explorer, and Pin to taskbar is there alone. Test file mutations only on disposable data. |
| Search | Windows' word rules and query syntax, any file property, file contents through the text filters Windows has, incremental results in the layout Windows gives them, match highlighting, and a view kept for each folder. On the NTFS drives in the PC, names, wildcards, kinds, dates and sizes are answered from RSExplorer's own index of file names. In folders Windows has indexed, its index adds the files whose text or properties match, and Home and Gallery ask it alone. This PC looks through every drive. | A file type without a Windows text filter has no contents to search. Files that are only in the cloud are not downloaded to be read. Contents are searched inside ZIP files but not other archives. Archives inside archives are not searched, as in File Explorer. In folders Windows has indexed, RSExplorer also finds files by name that the Windows index has missed, which File Explorer does not. Network drives, FAT and exFAT drives, drives that can be unplugged and file contents outside indexed folders are read folder by folder. |
| Home | Quick access tiles, Recent, Favorites, Shared, file-type filters, keyboard navigation and compact layouts | Windows supplies local and online documents. The list and available commands depend on the signed-in account and sync provider. |
| Special locations | Desktop with personal and public items, This PC, Gallery, Network, Linux, Recycle Bin, Libraries, and compressed folders, each with its own columns, groups, commands and menus. Files can be dragged out of archives and pasted into ZIPs. | Control Panel opens in Windows. Only ZIPs can be changed from inside. Availability of connected services, network resources and virtual items varies. |
| Accessibility | Keyboard focus, names and roles, rows, cells and headings as a table, shortcuts and access keys of menus, UI Automation selection support, contrast and motion settings | Captures cannot verify screen reader output or physical keyboard behavior. |

## Resource behavior

When RSExplorer is the default file manager, closing the last window clears
its window caches. After half a second without a window, it also releases
the graphics device. A quick reopen can reuse the device. A later one
creates it again on the same dispatcher while a local folder starts loading.
Restoring the previous default lets RSExplorer exit on last close, once a running copy or an open Properties sheet is done.

After a single item menu is dismissed without invoking an action, its
tab can reuse the last completed command list for up to three seconds.
The item must still have the same directory entry. Opening another menu
discards the saved list. Both Shell queries run again on every opening.
RSExplorer keeps no live extension handles between popups.

On startup the navigation pane uses the last set of places matching the
hidden-item setting and refreshes it from Windows. RSExplorer reads the
local folder that a new window opens with, or Home, while it creates the
window, and requests small Shell icons at the same time. Additional pins
can appear as Windows returns them.

The listing carries standard folder and document icons. Worker threads
prepare file associations and saved previews for the first rows. Identical
decoded images can share one allocation. RSExplorer displays the images
already available when the listing arrives and accepts input while
missing thumbnails, shortcut icons and custom folder icons finish.

Windows can draw different versions of a file icon at the same physical
size. For example, a Medium icon at 200% and a Large icon at 100% both
occupy 96 pixels. The cache keeps those Windows drawings separate. Photo
previews with the same dimensions, file revision and framing can share
the decoded image and disk entry across both displays.

For small local 8-bit RGBA PNGs, RSExplorer decodes into a Windows bitmap
and fits it to the Shell thumbnail sizes. This path is limited to static
files up to 1 MiB and 1,048,576 pixels without embedded ICC or EXIF data.
Other images use the Windows provider. The initial group of visible
previews can appear together. If one file stalls, completed previews
are released after a short wait. Writing the cache and reading ahead
can wait until after the first grid draws.

Home and the navigation pane can use one live Quick access read for five
seconds. When that list is already available, Home begins preparing tile
icons while Windows resolves the provider names. The workers also serve
directory previews. The Recycle Bin icon is never saved to disk.
The first tiles can wait up to 24 ms for artwork while Windows
continues returning documents. A slow icon can arrive later. Switching
back to Home reuses the feed, while each tab keeps its own keyboard focus,
filters and scroll position. Home lays out only the visible document rows.

In dark mode, the file list draws selection borders with the Windows
ItemsView artwork. Rows of equal height share a narrow strip. Resizing
a column preserves the end caps. Text cells keep their own clipping
boundaries so letters can extend past a line's nominal height.
Leaving the window dismisses pending and visible tips. A wheel message
can scroll an inactive pane without giving it a hover highlight.

Ordinary directory tabs can reuse unchanged listings and one directory
monitor. Selection and scroll positions stay with their tabs. Large views
only measure the visible rows and nearby items. Icon, thumbnail and label
caches use explicit bounds. The preview releases document state when the
pane closes or its tab becomes inactive. Preview handlers run in a separate process.

The [performance guide](tools/perf/README.md) covers launch, navigation,
thumbnail, scrolling and memory measurements. A visual comparison checks
only the recorded states and regions. Performance varies with hardware,
folder contents, display scale, caches and installed Shell extensions.
