<div align="center">

<img src="docs/images/icon.png" width="100" height="100" alt="">

# RSExplorer

### Windows File Explorer in Rust

It looks and works like the one you know, except it's more responsive, searches faster, and uses less memory.

[![CI](https://github.com/SpookySandwich/RSExplorer/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/SpookySandwich/RSExplorer/actions/workflows/ci.yml) [![Version 0.1.0](https://img.shields.io/badge/version-0.1.0-0067c0?style=flat&labelColor=30363d)](https://github.com/SpookySandwich/RSExplorer/releases) [![License: GPL 3.0 or later](https://img.shields.io/badge/license-GPL--3.0--or--later-0067c0?style=flat&labelColor=30363d)](LICENSE) [![Windows 11, x64](https://img.shields.io/badge/Windows_11-x64-0067c0?style=flat&labelColor=30363d)](#download)

[Why](#why-rewrite-it) · [Download](#download) · [Set as default](#make-rsexplorer-your-default-file-manager) · [Features](#features) · [How it compares](#how-it-compares) · [Build](#build) · [简体中文](README.zh-CN.md)

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/cover-dark.webp">
  <img src="docs/images/cover-light.webp" width="100%" alt="A folder of photos and documents in RSExplorer, with three tabs and the preview pane open">
</picture>
</p>

</div>

## Why rewrite it?

RSExplorer is a Rust rewrite of Windows File Explorer. It opens sooner, takes less memory, and finds a file anywhere on a drive in about half a second. The goal is to match the original UI and UX in every detail.

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/speed-dark.webp">
  <img src="docs/images/speed-light.webp" width="100%" alt="Bar chart, RSExplorer against File Explorer. Find a file among 5 million: 0.5 against 76 seconds. Open a new window: 0.09 against 0.40 seconds. Show Home in a new tab: 0.23 against 1.6 seconds. Start in a folder of 20,000 files: 0.33 against 1.2 seconds. Memory of a new window: 53 against 107 MB.">
</picture>
</p>

<sub>Medians on one Windows 11 laptop, taking turns with File Explorer. Windows had no index of the drive that was searched, as is usual outside your user folders. Memory grows with use, and the search index adds about 30 MB for each million files. <a href="tools/perf/README.md#december-24-measurements">How this was measured</a></sub>

## Which one is the original File Explorer?

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/which-dark.webp">
  <img src="docs/images/which-light.webp" width="100%" alt="Two windows, A and B, showing the same folder of photos. They look the same.">
</picture>
</p>

<details>
<summary><b>Show the answer</b></summary>
<br>

**A is File Explorer. B is RSExplorer.**

</details>

## In use

<p>
<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/in-use-still.webp">
  <img src="docs/images/in-use.webp" width="100%" alt="RSExplorer opens a folder, shows a photo in the preview pane, switches tabs and searches while a word is typed">
</picture>
</p>

## Features

<table>
<tr>
<td width="50%" valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/tabs-dark.webp"><img src="docs/images/tabs-light.webp" alt="Three tabs in one window"></picture>
<p><b>Tabs</b><br>Reorder them, move them to another window, or give them their own.</p>
</td>
<td width="50%" valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/preview-dark.webp"><img src="docs/images/preview-light.webp" alt="The preview pane beside a list of files"></picture>
<p><b>Preview and details</b><br>Pictures, text, PDF, Office files and whatever else Windows can preview.</p>
</td>
</tr>
<tr>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/layouts-dark.webp"><img src="docs/images/layouts-light.webp" alt="A folder in the Details layout, with groups"></picture>
<p><b>All eight layouts</b><br>With sorting, groups and column filters, remembered for each folder.</p>
</td>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/gallery-dark.webp"><img src="docs/images/gallery-light.webp" alt="The Gallery, with the newest photos first"></picture>
<p><b>Gallery</b><br>All your photos in one place, the newest first.</p>
</td>
</tr>
<tr>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.webp"><img src="docs/images/search-light.webp" alt="Search results with the matching words highlighted"></picture>
<p><b>Search</b><br>Any name on your drives in about half a second. Properties and contents too, with the search syntax Windows uses.</p>
</td>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/menu-dark.webp"><img src="docs/images/menu-light.webp" alt="The right-click menu of a photo"></picture>
<p><b>Right-click menus</b><br>The commands of Windows and of your apps, where you expect them.</p>
</td>
</tr>
<tr>
<td valign="top">
<img src="docs/images/themes.webp" alt="The same window, half in the light and half in the dark theme">
<p><b>Light and dark</b><br>And high contrast. RSExplorer follows Windows.</p>
</td>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/languages-dark.webp"><img src="docs/images/languages-light.webp" alt="RSExplorer in English and in Simplified Chinese"></picture>
<p><b>Your language</b><br>In languages other than English, the labels come from Windows itself.</p>
</td>
</tr>
</table>

The files in all these pictures are made up.

<details>
<summary><b>More that works</b></summary>
<br>

- **Folders:** compact view, item check boxes, type to select, and dragging files onto tabs, bars and pins.
- **Files:** copy, move, rename, delete to the Recycle Bin, undo, and drag and drop.
- **Places:** Home, This PC, Network, Libraries, Linux, the Recycle Bin and archives. You can change ZIP files from inside, but not other archives.
- **Previews in a process of their own:** the preview handlers of Windows and your apps run apart from RSExplorer, usually with fewer rights.

[Features and limitations](FEATURES.md) has the details.

</details>

## How it compares

| | File Explorer | RSExplorer |
| :-- | :-- | :-- |
| Layout, words and shortcuts | The ones you know | The same, checked picture by picture |
| Pins, folder options, recent addresses | Shared with RSExplorer | Shared with File Explorer |
| Source code | Closed | Open, one Rust project down to the buttons |
| Search by name | Uses the Windows index where there is one, else looks through the folders | Has its own index of the names on your PC's NTFS drives |
| Right-click commands of apps | All | Nearly all. A few apps add theirs only to File Explorer |
| Control Panel | Opens inside the window | Opens in Windows' own window |
| Pin to taskbar | Yes | No |
| Desktop and taskbar | Yes | No, they stay with Windows |

## Download

RSExplorer is a preview. Everyday file work is in place, but some Windows integration and accessibility features are still in development.

| | Installer | Portable |
| :-- | :-- | :-- |
| Windows 11, x64 | [RSExplorer-setup.exe](https://github.com/SpookySandwich/RSExplorer/releases/latest/download/RSExplorer-setup.exe) | [RSExplorer-portable.zip](https://github.com/SpookySandwich/RSExplorer/releases/latest/download/RSExplorer-portable.zip) |

Windows may warn you because the app isn't signed. See [Install and uninstall](docs/install.md).

## Make RSExplorer your default file manager

<img src="docs/images/default-manager.png" width="100%" alt="Open More options (…) on the toolbar, choose RSExplorer Settings, turn on Default file manager under Windows integration, then select Yes.">

## The search service

Searching by name is this fast because a small Windows service keeps the file names of your NTFS drives in memory. It never opens your files and sends nothing over a network. Windows asks you once to approve it. Without it, everything still works. Searches just take longer.

## Languages

RSExplorer follows the Windows display language. The labels it shares with File Explorer are read from Windows to avoid repetitive translation work. Only a few words are translated manually. [Fix or add a translation](CONTRIBUTING.md#translations)

## Build

Install Rust with [rustup](https://rustup.rs), the MSVC C++ build tools and the Windows SDK. Then run this in PowerShell:

```powershell
cargo build --locked --release
.\target\release\rsexplorer.exe
```

This build has no search service beside it, so its searches read the folders. An ordinary build also contains the name of your user folder. To give the program to others, build it as described in [packaging](tools/package/README.md).

[Contributing](CONTRIBUTING.md) has the tests and how to report a difference from File Explorer. For a security problem, see [Security](SECURITY.md).

## Credits and license

RSExplorer's own code is under the [GPL 3.0 or later](LICENSE).

- The interface is drawn by a modified copy of [GPUI Fast](gpui-fast/), under its [Apache 2.0 license](gpui-fast/LICENSE).
- The search service is derived from the index of [glint](https://github.com/shadijhade/glint) by Shadi Sadi, under its [MIT license](rsexplorer-index/LICENSE-glint.txt).
- The other libraries keep their own licenses. Both downloads include them all.
- The setup is made with [Inno Setup](https://jrsoftware.org/inno-setup) by Jordan Russell and Martijn Laan.

RSExplorer is an independent project, not made or endorsed by Microsoft. Windows and File Explorer are named only to say what it works with.
