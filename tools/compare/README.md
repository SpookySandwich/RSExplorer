# Comparison tools

Scripts for comparing RSExplorer with Windows File Explorer side by side. They live outside
`target/` so `cargo clean` keeps them. Run them with `pwsh -NoProfile -File <script>` from
this folder. Output goes to `out/` (git-ignored).

The original side-by-side captures used a 3200x2000 display at 200% scaling. Their coordinates are physical pixels of the client
area (1 point = 2 pixels). Both windows are placed at 0,0, 2800x1800 (1400x900 points), and
neither is ever activated.

## Replaying the File Explorer baseline

Run from the repository root on Windows. The originals in
`tools/compare/out/reference` include the capture notes, window sizes,
actions and physical coordinates in `INDEX.md`. They came from Windows 11
Explorer on a 200% display in dark mode. Keep this directory independent of
the candidate build. An RSExplorer screenshot cannot serve as an Explorer
reference.

```powershell
cargo build --offline --release
$env:RSEXPLORER_TEST_FIXTURE = 'D:\RSExplorerRef'
cargo test --offline --release --test explorer_baseline -- --ignored --test-threads=1 --nocapture --skip cloud
```

### Home

The Home tests use disposable collections of 14 folders and 40 files.
Use the comparison feature only for these tests. The subsequent build
restores the normal release executable. Leave `RSEXPLORER_COMPARE_BINARY`
unset to run the matching binary built by Cargo.

```powershell
cargo test --offline --release --features comparison --test explorer_baseline -- home:: --ignored --test-threads=1 --nocapture
cargo build --offline --release
```

The tests check keyboard focus through Quick access, Recent and the filter
overflow. The pointer test opens More, hovers a choice and then uses the
keyboard. Only keyboard navigation should draw an outline. The paging test
checks the icon center and makes sure focus leaves the selection border
intact. Other checks cover empty views, the status count and the scroll
indicator. In the opening test, the height
of a two-column pane changes one point at a time. The recorded Windows
focus edge moves until the heading and the final row fit together. Up
returns to the top and a subsequent resize must keep that position.

The [Home benchmark](../perf/README.md#home-and-quick-access) measures real
pin icons at first paint. These optional read-only checks also need a live
profile with a local pin, the Recycle Bin pinned, and both local and online
recent files. They query Windows for status and command availability.
They do not invoke commands or open any documents.

```powershell
cargo test --offline --release --bin rsexplorer -- --ignored --test-threads=1 quick_access_sync_badges_match_the_destination read_pinned_recycle_bin_actions home_open_actions
```

### Pointer entry, exit and scrolling

In `isolated.ps1`, `move,x,y` enters the window and `leave` posts
`WM_MOUSELEAVE`. A normal `wheel,x,y,steps` sends a move to the target
first. Use `wheel-only,x,y,steps` to test scrolling without a prior move.
All these events are sent directly to the test window. The user's cursor
stays on the input desktop.

```powershell
cargo test --offline --release --test explorer_baseline -- icons::leaving_the_window icons::wheel_retires --ignored --test-threads=1 --nocapture
```

The two tests check pending and visible tips, a stationary wheel, and
returning at the same coordinates. Review the frames in `exit-hover` and
`wheel-tips` when changing Windows mouse tracking or hit testing.

### First icons and capture review

To test the first icon requests before other tests populate the process image
lists, run the following command in a fresh test process. The three workers
start together and check their first six lookups against the next six.

```powershell
cargo test --offline --release --bin rsexplorer -- concurrent_first_document_icons
```

To check local preview pixels with the Windows thumbnail provider, run
the separate live test. It generates five PNGs and compares their pixels
at 12 requested sizes each.

```powershell
cargo test --offline --release --bin rsexplorer -- scaled_png_matches_the_windows_thumbnail_cache --ignored --test-threads=1
```

The local-only Explorer command filters out the cloud tests. For the full suite,
set `RSEXPLORER_TEST_CLOUD_FOLDER` and `RSEXPLORER_TEST_CLOUD_ROWS` as described below and omit `--skip cloud`.
When replaying a complete capture, omit `--skip cloud` too. Replay reads
the saved cloud images even if the synced fixture no longer exists.

Each case launches the release build on its own non-input desktop. Inspect
the numbered PNGs under `out/accept-<run>-<case>/`. The run identifier
combines process ID and start time so reused IDs are safe. The tests exit
with an error on mismatches. To repeat a comparison without re-launching
the app, set `RSEXPLORER_COMPARE_REPLAY` to an existing capture prefix, including
the trailing dash. Clear it before testing a new build.

Open the `review` subfolder in a capture directory to inspect both source
crops and the differences in one PNG. The left panel shows Explorer, the
middle shows RSExplorer and the right highlights differences. Amber means
at least one color channel differs by more than 30 levels. Purple marks
a difference of 6 through 30 levels. Pink marks pixels missing from
RSExplorer and blue marks extra pixels. The crops retain their original
scale. A per-control assertion may have stricter limits.
In `cloud` and `reopen` the left image is the same RSExplorer menu with
more room or after its first opening has settled. Those comparisons
check for movement and clipping. The `cloudHover` and `cloudKeyboard`
tests measure the full popup separately, using `popup.tsv` and the
numbered `-popup.png` frames. Use an independent Explorer capture to
judge changes in appearance.

Menu and pane comparisons save sheets on success and failure. The 32
large folder and photo sheets are created on failure or when
`RSEXPLORER_COMPARE_ALL_IMAGES=1`. Run a replay with that variable to inspect
all layouts. Reports are written only under `out/accept-*`. They may
contain private paths or command names. Keep them local.

* The folder and Photos cases exercise selection in all eight views. They
  compare the complete file pane and selection edges. Each static pane
  reports the number of pixels with a maximum channel difference above
  0, 2, 5 and 30. A single pixel above 30 fails the test, as does a
  group of 64 pixels above 5 within any 64 × 64 region. The window slides
  one pixel at a time so an edge cannot hide across a tile boundary.
  This catches clipped glyphs, faint dividers and resampled icons.
  Other controls with changing content
  use their own tolerances. Folder contents, dates, sort order and
  registered applications must agree with the fixture.
* The selection corner test compares the same four-by-four-pixel area in
  Explorer's Details capture and in RSExplorer at 100%, 125%, 150%, 175% and
  200%. Select an item, Ctrl+click the next one, then click empty space.
  This checks the current selection, the other selected item and the empty
  keyboard outline separately. The pane-wide tolerance alone can miss a
  square corner. The five scales are simulated on the RSExplorer window.
* The menu cases compare command placement, icons, keyboard focus and
  clipping against the captured menu. They measure the scrollbar, outer
  width and divider endpoints independently. A transparent scrollbar can
  still leave an unwanted gutter. The pixel detector runs its own negative
  controls with the usual unfiltered `cargo test` command.
  `RSEXPLORER_COMPARE_DPI` defaults to `100,125,150,175,200`.
  The 200% reference supplies the expected logical dimensions at other
  scales. These other scales are simulated on the test window.
* The owned popup tests open a real RSExplorer menu window beside a short
  file view at 100%, 125%, 150%, 175% and 200%. The popup and its owner
  must agree on physical scale. Check the top row, the last row, the
  absence of a scrollbar and the hover highlight over Open in new tab. The independent Explorer capture supplies the expected
  menu dimensions. These checks also exercise hit testing when the
  owner uses a different scale from the monitor.
* The navigation pane case starts at the fixture on D: and uses Shift+F6
  to reach the selected drive. The Apps key opens its menu. Escape and
  Left move to This PC. Check the first focused quick action against the
  original, then use Right, Left and Home without invoking a command.
  Both panels are aligned by their lower edge because different Quick
  access pins can shift the navigation tree within the window.
* The repeat case opens a file, closes its menu, then takes a burst on
  reopening. It repeats this on a folder, then returns to the file. The
  toolbar marks the end of the fade. From that frame on, all actions
  below the toolbar must match the settled menu, including extension
  rows. Checking only the final state would miss a jump while loading.
* Set `RSEXPLORER_TEST_CLOUD_ROWS` to the absolute path of a synced directory
  with at least 37 stable Windows status icons in the standard Details
  layout. Use a path without commas or semicolons. The test reads the
  Status column while opening, refreshing, returning to the folder and
  duplicating the tab in a tall window.
  It rejects partially populated frames and a blank column during refresh.
  The fixture is read-only. Only the badge strip is captured.
* Set `RSEXPLORER_TEST_CLOUD_FOLDER` to a disposable synced directory whose
  only item is an empty online-only subfolder. The first case checks the
  one-pixel fit boundary and an artificially short display. The other
  cases run at 96 DPI with the real monitor work area. Use a desktop with
  at least 1,200 × 800 usable pixels and the fixture's Shell commands.
  The 688 px owner should keep the pointer on Properties when late app
  commands extend the menu 37 px past its lower edge. The disabled
  Free up space command must be visible, inert on click and skipped on
  Down. The 563 px case checks Ctrl+Home, the Apps key, the status bar
  and property focus. No test requests a sync change. Missing fixtures
  or required captures fail the test.
* The 380 px window case uses the local fixture. It opens and closes a
  submenu, invokes Open in new tab in the owned popup and returns with
  Ctrl+W. A separate sequence checks the first keyboard outline and
  Ctrl+Down after deselection.
* The default file manager case opens the actual confirmation dialog,
  checks its title, declines the change and compares the original folder
  with the one shown on return. It never opts in or registers RSExplorer as default.
* The command bar and side pane cases replay clicks, F10, arrow keys,
  Escape, Alt+P, Ctrl-click and window resizing. The latter compares
  the state after closing against the last frames of the corresponding
  Explorer close sequences. Keep those source frames with the stills.
* The menu detector follows a continuous inside edge and checks the
  corners. This separates the popup from same-coloured address bars
  behind it. Its negative controls cover a visible thumb, a transparent
  gutter, a pane divider and a band touching the top border.
* The folder-opening case generates real shortcuts inside `target`. The
  first frames with names must have visible icons. The settled images
  must also show distinct application artwork. No shortcuts are run.
* The keyboard cases exercise the focus order in both directions, the
  path and search fields, navigation keys, inline rename, tab activation
  and scrolling, and closing a background tab. The resize cases reach the
  same width by several routes to check pane visibility and retained size.
* The column scroll case at 200% gives the file pane the same 606 × 478
  physical pixels as Explorer at 2200 × 800 with Details open. It checks
  each focused cell and the full horizontal thumb against measured native
  coordinates. The wide frame supplies the corresponding header and row
  crops. A one-pixel resize at the exact fit boundary must remove the bar.
  The case also exercises the line button, page area and a drag to the end.
* Set the Windows wheel to three lines for the Details wheel case. It
  follows the same icons and text across the first notch at 200%. The
  reference moves 114, 113 and 168 pixels at consecutive client heights
  of 750, 751 and 752 pixels. The fixed header must stay in place.
* The Desktop case follows Alt+Up from Home, checks history and uses
  `shell:Desktop`. Its captures can include both user and public items.

Use the same selection, focus, command set, viewport and scale on each
side. Check that a new comparison catches the original defect before
using it to approve a fix. Open the crops and investigate mismatches,
including small signals such as a single check mark. Do not replace
the reference or set a looser threshold to make a build pass.

## Isolated RSExplorer captures

Run `isolated.ps1` from the repository root after building the release executable. It
starts one test process with its own local profile on a new non-input desktop, sends messages
only to its window, and closes the process and desktop even when a step fails. A Windows job
owns the test process before its first instruction and includes children launched by shell
extensions. Windows itself starts the processes of preview handlers, outside the job and with
fewer rights. The driver labels its new desktop so that they can draw there, as they can on the
user's own. It knows them by that desktop, gives them time to finish and ends any that stay.
The driver checks for zero surviving processes before it returns. Each run needs
a unique capture name. Desktops share the user's files, settings and shell.
The runner requires RSExplorer to acknowledge capture mode before the first
input message. While in that mode the app blocks its shell operation queue
and native context verbs and signals a failed run. This protects against a
rearranged toolbar turning a test click into a real operation. The guard is
not a virtual machine. Use disposable fixtures and keep actions read-only.

```powershell
$env:RSEXPLORER_OPAQUE = '1'
pwsh -NoProfile -File tools\compare\isolated.ps1 -Name scale-review -Folder D:\RSExplorerRef `
  -Width 910 -Height 570 `
  -Steps 'dpi,125;still;click,270,24;wait,500;dpi,150;still;dpi,200;client,1387,893.5;still;client,537,490;still'
```

Frames go to `tools/compare/out/scale-review/`. Coordinates and crops in this script are
logical client points. The PNGs contain physical pixels.

| Step | Effect |
| --- | --- |
| `dpi,150` | Emulates 150% in the private RSExplorer window, then sets the logical **client** size to `-Width` and `-Height`. Accepts 100–500%. |
| `origin,100,120` | Places the isolated window's client origin at physical screen coordinates after resizing. Use with real work-area tests. |
| `client,1387,893.5` | Sets the exact logical client size at the current scale, including fractional points. At 200% this yields 2774×1787 pixels, even on a smaller monitor. |
| `size,900,650` | Resizes the **outer** window, including the native frame. This is also how the initial size works before any steps. |
| `still` or `still,1,0,0,500,135` | Captures the client or a crop at x, y, width, height. |
| `burst,12,0,0,500,135` | Captures 12 frames of that crop. |
| `active`, `wait,300` | Simulates active paint on the private desktop or waits 300 ms. |
| `click,440,180`, `double,440,180`, `middle,440,180`, `right,440,180` | Posts the indicated click within the test window. |
| `back,540,200`, `forward,540,200` | Posts navigation mouse buttons. |
| `wheel,530,250,-3`, `hwheel,530,250,2` | Scrolls three wheel detents down or two to the right. |
| `drag,820,365,432,201` | Saves one frame during a drag, then releases the button. |
| `postkey,13` | Posts a virtual key and resets the clock without waiting, so a burst can capture the first frame. |
| `key,F2`, `key,40`, `text,Example`, `enter`, `escape` | Posts a function key, virtual key or text. |
| `mods,ctrl`, `mods,shift`, `mods,plain` | Sets modifiers on the isolated input queue. Current builds acknowledge the queued keys before the next modifier change. Wait separately for layout, animation and Shell data. |
| `metrics` | Appends first visibility sample (ms), elapsed time (ms), private bytes, working set (bytes), thread count, CPU time (ms), private working set (bytes), peak working set (bytes) and handle count to `metrics.tsv`. First visibility is sampled every 100 ms. |
| `decline-default` | Captures the isolated RSExplorer default-manager confirmation and answers No. |
| `menu-ready` | After a right press or the Apps key, wait up to ten seconds for labels, file associations and extensions. Allow the next render to paint before a still. |
| `popup`, `no-popup` | Captures the visible non-activating tool window belonging to the app or asserts it has closed. The picture and the numbers are those of the menu, without the margin its window leaves for the shadow. The TSV records filename, owner-relative x and y, width, height and screen x and y, all in physical pixels. |
| `popup-move,55,110`, `popup-click,55,110` | Points or clicks at a logical offset inside the owned menu. These steps verify the target process and reject coordinates outside the popup. |
| `menu-move,540,486` | Uses the owner's logical coordinates and resolves which window contains the point during an asynchronous handoff. |

Use `-Launch Select -Folder <file>` to exercise item selection, `-Launch Shell -Folder <dir>`
for the registered folder invocation, `-Launch Home` for Home, or `-Launch WinE` for the
configured Win+E destination. None of these
changes the Windows defaults. `-Launch Session` starts without arguments using the capture's
local profile. Steps act on real files, and the registry and clipboard are shared with the
signed-in user. The capture guard rejects real shell actions even on a test folder.

The captured Explorer menu baselines use the client rectangle as the whole
display. The harness opts into this simulation with
`RSEXPLORER_TEST_WORK_AREA=client` in a guarded capture session. The live
tests in `desktop.rs` use the monitor's work area. A normal launch always
uses the monitor.

DPI emulation sends a synchronous `WM_DPICHANGED` to the maximized test window, then
restores it. This exercises GPUI layout, rendering and input scaling without changing a display
setting. Windows still reports the monitor's actual DPI to native APIs. Use real displays to
check native frame metrics, taskbar icons and physical monitor transitions. The opaque mode
keeps PrintWindow captures comparable while omitting the DWM backdrop.

## Two agents at once

The side-by-side scripts below use separate installed instances. The isolated script uses
its own desktop and needs neither variable.

- `$env:WF_INSTANCE` - `''` (default) or e.g. `-B`. Selects the installed copy
  `%LOCALAPPDATA%\Programs\RSExplorer<instance>\rsexplorer.exe`; scripts only find, place, kill and
  relaunch the RSExplorer running from that path.
- `$env:WF_FOLDER` - the test folder (default `D:\RSExplorerTest`). Explorer's window is found by
  its exact title `<leaf> - File Explorer`, so each agent needs a folder with its own leaf name.

## Scripts

| Script | What it does |
| --- | --- |
| `place.ps1 [-Relaunch] [-Folder <dir>]` | With `-Relaunch`, installs `<repo>\target\release\rsexplorer.exe` and relaunches it on the folder. Opens Explorer on the folder if needed. Places both windows. Prints handles. |
| `capture.ps1 -Name <label>` | Full-resolution client captures `out/<label>-ex.png`, `out/<label>-wf.png` (Explorer's popup windows pasted in), and the red diff `out/<label>-diff.png`. |
| `crop.ps1 -Name <label> -X -Y -W -H [-Zoom 2]` | One region of those three, side by side and enlarged: `out/<label>-crop.png`. |
| `frames.ps1 -Window ex\|wf -Name <label> [-Count 16] [-X -Y -W -H] [-Trigger click\|move\|right\|double\|leave -TriggerX -TriggerY -TriggerAt 1]` | A burst of PrintWindow frames (one every 15-80 ms) of a client region, saved as `out/<label>-<window>-NN.png` with a labelled contact sheet `out/<label>-<window>-sheet.png`. The optional trigger is sent from inside the burst, so the first frames show the resting state. |
| `mouse.ps1 -Window ex\|wf -X -Y [-Kind click\|move\|right\|double\|leave]` | One background mouse event at a client point. |
| `difftool.exe` | The pixel diff behind the above (source `difftool.rs`; modes `strict`, `row`, `col`, `profh`, `profw`, `ink`). |

## What works in the background, and what does not

- **RSExplorer** takes background mouse messages: clicks, right-clicks and moves posted by
  `mouse.ps1` or by computer-use `click` reach it like real input.
- **Explorer's command bar, tabs and address bar** (XAML) ignore posted mouse messages. Drive
  them through UI Automation instead: computer-use `find_elements` / `invoke_element` with
  `invoke`, `expand` or `toggle`. A menu opened this way appears in a `PopupHost` window,
  which `capture.ps1` and `frames.ps1` paste in. Its position can differ by a few pixels
  from a real click's.
- **Explorer's file list and navigation pane** (`DirectUIHWND`) do not show hover for posted
  moves. Hover and pressed states of Explorer cannot be captured without moving the real
  pointer.
- PrintWindow does not include Explorer's popups on its own; the scripts find each
  `PopupHost` window and paste it in, keying out the pure black of its transparent margin.
- For a quick look at either window, computer-use `get_window_state` with
  `include_screenshot: true` is fine.

## Test folders

`D:\RSExplorerTest` and `D:\RSExplorerRef` contain the folders, documents and pictures in the original
reference captures. Copy them to a new folder under `out/` before testing any file operation.
