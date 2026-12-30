# Changelog

What changed in each version of RSExplorer, the newest first. The notes of a release are taken from here.

## 0.1.0

The first version, a preview.

**What works**

- It opens windows, tabs and large folders faster than File Explorer, needs about half the memory for a new window, and finds a name anywhere on a drive in about half a second. [How this was measured](https://github.com/SpookySandwich/RSExplorer/blob/main/tools/perf/README.md)
- Tabs that can be reordered, moved to another window or given their own.
- All eight layouts, sorting, grouping, column filters, compact view, and a view remembered for each folder.
- Copy, move, rename, delete to the Recycle Bin, undo, drag and drop, and the right-click menus of Windows and your apps.
- The details pane, and previews of pictures, text, PDF, Office files and whatever else Windows has a preview for.
- Search by name, properties and file contents, with the search syntax Windows uses. An optional search service keeps an index of the file names on the PC's own NTFS drives.
- Home, Gallery, This PC, Network, Libraries, Linux, the Recycle Bin and ZIP files.
- Light, dark and high-contrast themes, and the Windows display language.
- RSExplorer can be made the default file manager for your Windows account, and the change can be undone.

**Good to know**

- You need Windows 11 on an x64 PC. `RSExplorer-setup.exe` installs RSExplorer for your account and updates it later. `RSExplorer-portable.zip` runs from a folder without being installed.
- RSExplorer is not digitally signed, so Windows SmartScreen may warn you the first time.
- Windows asks you to approve the search service. If you say no, everything still works and searches read the folders instead.
- Some Windows integration and accessibility features are still in development. See [Features and limitations](https://github.com/SpookySandwich/RSExplorer/blob/main/FEATURES.md).
