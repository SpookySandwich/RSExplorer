# RSExplorer and Windows 11 File Explorer benchmark

## December 24 measurements

An ordinary release build of 0.1.0 and File Explorer 10.0.26100.10068 on Windows 11 build 26300 took
turns in every round. The PC is a laptop with a Core Ultra 9 185H, 32 GB of memory and an NVMe drive,
on mains power, with its display at 200%. Before each request the test waited until the PC used less
than 30% of its processors. Windows file caches were warm, and both programs had the Details pane open.

| Median, with the range in brackets | RSExplorer | File Explorer |
| --- | ---: | ---: |
| New window by Ctrl+N, 200 files (ms, 6 runs) | 86 (82–106) | 404 (389–527) |
| New tab by Ctrl+T, Home (ms, 5 runs) | 226 (207–238) | 1,615 (1,520–1,675) |
| New process, 200 files (ms, 6 runs) | 329 (303–353) | 1,181 (1,084–1,425) |
| New process, 20,000 files (ms, 6 runs) | 325 (303–366) | 1,245 (1,223–1,314) |
| New process, Home (ms, 6 runs) | 378 (366–411) | 2,342 (2,167–2,456) |
| New window, 200 files, private RAM (MiB, 4 runs) | 53.4 (52.6–53.9) | 107.2 (106.7–108.4) |
| New window, 20,000 files, private RAM (MiB, 4 runs) | 58.6 (58.3–59.6) | 113.3 (112.9–113.6) |
| Search of a drive with 5.0 million files and folders (s, 3 runs) | 0.49 (0.48–0.51) | 76.3 (76.2–80.2) |

The times run from the request to the first sample in which the files are as they stay. A sample takes
about 45 ms, so a time can be that much too long. The memory is the private working set of the
process that owns the window, four seconds after it opened. It grows with use in both programs. The
search service was not installed. It holds its index in a process of its own, which is not counted.
[Opening windows and folders](#opening-windows-and-folders) says how the times are taken.

For the search, each program showed the drive D: in a new window, and a word that is in the names of ten
files deep in one folder tree was put into its search box. The time runs from there until ten of them were in the
list. Both programs wait 0.4 seconds after the last letter before they begin. RSExplorer had its search service
installed, which held its index of both drives in 290 MB. Windows had no index of that drive, as is usual for all
but the user's own folders, so File Explorer looked through the folders.

```powershell
pwsh -NoProfile -File tools/perf/opening.ps1 -Case Resident -DetailsPane -Busy 30 -Out resident
pwsh -NoProfile -File tools/perf/opening.ps1 -Case Tabs -DetailsPane -Busy 30 -Rounds 5 -Out tabs
pwsh -NoProfile -File tools/perf/opening.ps1 -Case Cold -DetailsPane -Busy 30 -Out cold
pwsh -NoProfile -File tools/perf/run.ps1 -Scale 2 -DetailsPane -Cases Basic,Large -MemoryOnly -Rounds 4 -Out memory
```

## December 20 measurements

The standard RSExplorer release had SHA-256 `0C3F71F037C16ADDFE7E29276E380F683DC8F95EFD0725E7D52C639BBBF18006`.
File Explorer was version 10.0.26100.10068 on Windows 11 build 26300.
A fresh process opened each local fixture on a private desktop with the
Details pane visible. Windows file caches stayed warm. The first screen
contained 18 rows. Both apps had a 1,100 × 700 client area for the list test.

| Measurement at 100% scale | RSExplorer | File Explorer |
| --- | ---: | ---: |
| 200 files, private RAM (MiB) | 51.7 | 107.3 |
| 20,000 files, private RAM (MiB) | 57.2 | 114.0 |
| 20,000 files, private RAM before screenshots (MiB) | 57.3 | 113.8 |
| 20,000 files, first 18 names and icons (ms) | 310.5 | 1,104.0 |
| After 345 wheel steps, private RAM (MiB) | 58.9 | 116.0 |
| 345 steps, process CPU time (s) | 1.78 | 4.34 |
| Five tabs in the same large folder, private RAM (MiB) | 75.4 | 258.0 |

These medians cover four paired launches per directory, four paired tab
runs, two independent memory checks per directory and two long scrolling
runs. Both apps reached file 01034 in each long run. The memory figures
include only private resident pages of the process that owns the folder.
Other processes, shared pages and graphics memory are separate. Each
of the five tabs opened the same 20,000-file directory. Opening five
different folders can require more memory.

The first sample with 18 names also showed 18 icons on all eight
launches of each app. Across 144 separate wheel
steps per app, all 18 icons were present in every first changed capture
from both apps. Median time from sending a wheel message
to the first changed capture was 17 ms in RSExplorer and 28 ms in
Explorer. Capturing a window can trigger a redraw and takes time.
These measurements cannot establish the compositor's frame times.

In `steps.csv`, `first_ms` includes all work between posting the
wheel message and the first changed screenshot. The optional
`first_capture_us` and `settled_capture_us` columns time the first
capture attempt and the capture after settling, in microseconds. Read
them alongside `captures`, since the first attempt can still show the
old frame. The target can paint during a capture. Subtracting capture
duration from elapsed time would also subtract some of the work being
measured. Use `-DelayMs 16` to test sensitivity to the sampling time.

Opening Home with Ctrl+T took a median 65.5 ms to show all eight sampled
icons in RSExplorer and 786.5 ms in Explorer. In a 1,460 × 700 client area,
the 14-icon check took 78.5 ms and 934 ms respectively. Both tests
compare the sampled colors with the artwork at the end of the trial.

In three fresh photo launches, the number of correct previews out of 30 on
the first frame with labels was 30, 30, 30 in RSExplorer and 0, 8, 0 in
Explorer. All 30 took a median 382 ms and 1,531 ms respectively. The
workload used unique paths and synthetic local RGBA PNG files. Double-click
trials inside RSExplorer used an older build for comparison because Windows
was configured to route folder opens to RSExplorer.

Use a separate output directory per invocation. The first two commands
use the default Basic and Large cases. See the following sections for
fixture creation and the Home, photo and tab procedures.

```powershell
pwsh -NoProfile -File tools/perf/run.ps1 -Scale 1 -DetailsPane -Rounds 4 -Out lists100
pwsh -NoProfile -File tools/perf/run.ps1 -Scale 1 -DetailsPane -Rounds 2 -MemoryOnly -Out controls100
pwsh -NoProfile -File tools/perf/run.ps1 -Scale 1 -DetailsPane -Cases Large -ScrollSteps 345 -Rounds 2 -Out scroll100
pwsh -NoProfile -File tools/perf/run.ps1 -Scale 1 -DetailsPane -Cases Large -Tabs 5 -Rounds 4 -Out tabs100
pwsh -NoProfile -File tools/perf/run.ps1 -Scale 1 -DetailsPane -Cases Large -Response -Rounds 4 -Out steps100
```

## December 15 baseline

The December 15, 2026 study used the installed RSExplorer release (SHA-256 `2741E382930396DC381D7DAC3C5FC1358B6C80792EB23EA1B7B26D174C2BFA61`) and Explorer 10.0.26100.10068 on Windows 11 Home build 26300, Core Ultra 9 185H, 31.6 GiB usable RAM. The tested working tree had changes beyond `f542d5b`. Use the binary hash for comparisons. No change to the installed program is required for this benchmark.

In eight paired fresh-process launches, RSExplorer displayed the first 18 names and icons in a 20,000-file folder in a median 382.5 ms. Explorer took 1,224.5 ms. Median private working sets were 55.3 and 111.3 MiB at rest. After a scroll burst those figures were 69.9 and 111.4 MiB. In a separate control before any screenshot they were 54.0 and 110.7 MiB. These measurements apply to the host processes on this PC. They do not imply that total Windows memory drops by half or that using Rust caused the difference.

A specific `name:WfOrchid` query across 500 directories and 30,000 empty text files took a median 131 vs 2,189.5 ms from Enter until all ten matching rows were observed. The same synthetic tree under an ordinary directory took 179 vs 3,146.5 ms. Restrict this claim to these local filename workloads. No indexing configuration was changed. No test of full-text, cloud, network or very common queries was performed. Plain queries can have different semantics between apps.

The December 15 photo probe recorded a blank in 33 of 35 first sampled frames. That build and probe predate the current preview pipeline and 30-position check. Keep the historical counts separate. A window capture itself can trigger a redraw. A compositor trace or a high-speed recording would be needed to measure presentation timing.

## Home and Quick access

Run the Home probe with the large fixture, English UI, the standard dark
theme, a 387-point navigation pane, Details open and at least eight visible
Quick access tiles. At 100% scale use `-Scale 1`, at 200% use `-Scale 2`.
Leave both sections expanded. Each process starts at
the large folder and opens and closes Home twice with Ctrl+T and Ctrl+W.

```powershell
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Large -DetailsPane -Scale 2 -HomeOpen -Rounds 4 -Out home
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Large -DetailsPane -Scale 2 -HomeOpen -HomeColumns 2 -Rounds 4 -Out home-wide
```

The default client is 1,100 × 700 logical pixels. The second command
resizes it to 1,460 × 700 before starting the clock. This requires 14
visible Quick access tiles in two columns. Compare the first sample
with all 14 labels to the first with 14 final icons. At either display
scale, a tile contributes a 30 × 30 color sample.

In `home.csv`, each sample records elapsed milliseconds from Ctrl+T, counts
of visible names and icon slots, and an aggregate pixel count in the icon
rectangles. Sampling starts immediately after the key event, with Ctrl
held until sampling finishes. Check the first sample with eight labels.
Eight occupied slots mean no empty slots were observed. The `finalArtwork`
column also compares the sampled RGB values of each tile with the same
tile at the end of the run. Eight matches means all sampled tiles already
looked like their final images. A gap between samples can go undetected.
Keep the first open and the repeat separate. Captures of Home are processed
in memory only. The initial folder screenshot can still show personal pins
and should stay local.

## Opening windows and folders

`opening.ps1` measures what a person waits for when RSExplorer runs already, which the launch
test above does not: a new window by Ctrl+N, a folder that another program opens, going to a
folder and back inside a window, and changing tabs. It also times fresh processes, and what a
window at rest uses.

```powershell
pwsh -NoProfile -File tools/perf/opening.ps1 -Case Cold -DetailsPane -Busy 30 -Out cold
pwsh -NoProfile -File tools/perf/opening.ps1 -Case Resident -DetailsPane -Busy 30 -Out resident
pwsh -NoProfile -File tools/perf/opening.ps1 -Case Folder -DetailsPane -Busy 30 -Out folder
pwsh -NoProfile -File tools/perf/opening.ps1 -Case Tabs -DetailsPane -Busy 30 -Out tabs
pwsh -NoProfile -File tools/perf/opening.ps1 -Case Rest -DetailsPane -RestSeconds 45 -Rounds 2 -Out rest
```

* The two programs get the same request and take turns. Round 0 warms the caches and is not
  counted. `-Also name=path` adds an older build of RSExplorer to the turns, and `-NoExplorer`
  leaves Explorer out. Set `-DetailsPane` if Explorer has its Details pane open.
* A window is sampled with PrintWindow until it has not changed for 1.3 seconds, or 3.5 on Home. `items_ms` is the
  first sample from which the files stay as they are at the end, and `whole_ms` the same for the
  whole window. The rule knows nothing of either program's layout. `items_after` is when that
  sample was begun, so the picture was there at some time between the two. One sample takes about
  45 ms for a window of 2426 × 1453 pixels. `first_ms` is the first sample with anything new in it.
* Something in Explorer's frame goes on changing, so sampling also ends once the files have stood
  still for four seconds. Its `whole_ms` is then only the last change that was seen.
* Behind the tabs and the address bar Windows draws a material that is never the same twice. Only
  the text and symbols there are compared, by how many bright points a tile of 16 × 16 has.
* `cpu_ms` is the processor time of the window's process until it settled, from its reference
  cycles. `helper_ms` is how long the small process lived that only passed the folder on.
* The test makes its own two folders, `rsx-opening-200` and `rsx-opening-20000`. Before every key
  it reads which folder the window shows, and ends itself unless that is one of them.
* `-Busy 30` lets a request wait, for up to six seconds, until the PC uses less than 30% of its
  processors. `load` tells how much it used. `scale` is the scale of the display. Never compare
  runs at different scales.
* `Resident` has a window open in the same process, as real use has. For Explorer, Ctrl+N is the
  fair comparison, since both make a window in a running process. A folder handed over by another
  program starts a second Explorer process on a private desktop, which it does not on the user's
  own, where the desktop itself is an Explorer process. Win+E cannot be pressed on a private
  desktop. It takes the way of `another program opens Home` without the small process.
* `Signin`, `Reopen` and `RestSignin` measure RSExplorer without a window, as it waits after sign-in when it
  is the default file manager. They need `cargo build --release --features comparison`, which can
  wait like that without being registered with Windows.
* `Tabs` opens the folders in new tabs by the middle button. A posted click only selects in
  Explorer, so only Ctrl+T is measured there.
* `Folder` types the path into the address bar of both programs and measures from Enter. Explorer
  remembers such paths, so the script puts its list back afterwards. Let no other test type into
  Explorer meanwhile, or the two put back each other's lists. Compare the list before and after. `Enter` opens the folders from
  the list. It is for RSExplorer alone, because Explorer opens a folder with the program that the
  user has chosen for that.
* `opening-rest.csv` has the processor time and thread switches of a program at rest. On a private
  desktop Windows runs its text input monitor inside the program itself, which makes about six
  switches per second in both programs. On the user's desktop `ctfmon.exe` does that.
* Explorer remembers the view of every folder it has shown. The test adds three.

## Reproduction

Use a quiet Windows 11 test account at 100% scale with English UI, dark mode, regular Details spacing, normal three-line wheel scrolling and the same navigation width. Both file managers must open the same views. Close third-party overlays. The Visit workload requires normal folder association with Explorer. Run on a local fixed NTFS volume. Use a clean checkout or fresh `target/perf-results` subdirectories. Set no special user settings to improve a score. Review all output before publication, especially screenshots that may include personal pins. No corpus or raw uncropped screenshot belongs in a public release.

Run these separately in PowerShell 7 from the project root. Each runner starts a fresh PowerShell host to avoid collisions between generated C# types. The release and Rust sources must be present. The project build uses the pinned GPUI Fast source.

```powershell
cargo build --release
pwsh -NoProfile -File tools/perf/fixture.ps1
pwsh -NoProfile -File tools/perf/photos.ps1
pwsh -NoProfile -File tools/perf/run.ps1 -Out paired -Rounds 8
pwsh -NoProfile -Command '& tools/perf/run.ps1 -Cases Tree,Visit -Out sweep -Rounds 5'
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Large -Response -Rounds 4 -Out wheel
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Large -Response -DelayMs 16 -Rounds 3 -Out delayed
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Large -MemoryOnly -Rounds 4 -Out memory
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Tree -NameOnly -Rounds 4 -Out nameonly
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Photos -Rounds 5 -Out photos
```

The first test tree inherits `NotContentIndexed` from Cargo's `target` on this machine. For the second tree, create the same names on a supported path outside `target`. The original run used only the Tree part of the duplicate dataset. Check the attributes and exact paths locally.

```powershell
$other='tools/compare/out/indexed-compare/wf-perf'
& tools/perf/fixture.ps1 -Root $other
pwsh -NoProfile -File tools/perf/run.ps1 -Root $other -Cases Tree -NameOnly -Rounds 4 -Out alternate
& tools/perf/collect.ps1 -Output target/perf-results/summary
```

The collator rebuilds the data tables, charts and example crops. The narrative, hardware, dates, qualifications and top-line numbers in `report.template.html` describe this frozen run. Update them before using it for a different machine or build. `results/` contains the frozen CSVs, JSON and six synthetic item-pane crops. Raw trial data under `target/perf-results` are local only. Keep all files together if moving the report. `cargo clean` removes the primary synthetic tree and local raw runs.

## First frames in a picture folder

The photo test expects 180 numbered PNGs in `wf-photos` next to `wf-perf`.
Use `photos.ps1` to generate them. Match Explorer's current Details pane
setting with `-DetailsPane` or leave that flag off for a closed pane.
At 200% display scaling, run the following commands from the repository root.

```powershell
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Photos -PhotoScale 2 -DetailsPane -Rounds 3 -PhotoOpen -Out photo-open
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Photos -PhotoScale 2 -DetailsPane -Rounds 3 -PhotoOpen -FreshPhotos -Out new-images
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Photos -PhotoScale 2 -DetailsPane -Rounds 3 -PhotoOpen -FreshPhotos -MemoryOnly -Out new-images-cost
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Photos -PhotoScale 2 -DetailsPane -Rounds 3 -Out photo-frames
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Photos -PhotoScale 2 -DetailsPane -Rounds 2 -MemoryOnly -Out photo-resources
```

Use `-PhotoScale 1` on a 100% display. The test verifies the actual
window DPI. It never changes system settings. Each round starts a new
process. The first round has an empty RSExplorer profile. Later rounds reuse
that profile, including previously rendered pictures. Windows caches carry
over across all runs and both apps. For two RSExplorer builds, pass the older
binary with `-Baseline <path>`. Each build gets its own profile.

* `-PhotoOpen` measures a fresh launch. `result.csv` records when the first
  four complete rows of filenames appeared and how many of the 30 visible
  previews were correct on that frame. The last two times bracketed by
  `previous_ms` and `names_ms` are observations, including the cost of
  resizing and capturing the window. Inspect `names.png`, `complete.png`
  and the per-frame counts in `opening.csv` to verify the result.
* `-FreshPhotos` generates a separate copy of the 180 images for each
  program in every round before timing starts. This prevents the first
  program warming the same paths for the second. It does not flush Windows
  caches or guarantee physical disk reads. This option needs no existing
  fixture.
* `-PhotoVisit` starts one directory above the pictures and measures from
  the second click on the folder in an already-open window. Use
  `-FreshPhotos` or pass a `-Root` that contains only the generated
  `wf-photos` folder. The directory must open in Details view. Check
  `parent.png` for the target. The test checks the folder name, the
  owner process and the final image IDs. If RSExplorer is the default file
  manager, use `-Baseline` to compare two RSExplorer builds here. The launch
  and wheel tests can still compare against Explorer directly.
* With `-PhotoOpen` or `-PhotoVisit`, add `-MemoryOnly` to collect
  `opening-usage.csv`. It samples the window process for four seconds,
  followed by one screenshot to verify the directory. CPU time starts
  at process creation for a launch and at the second click for a visit.
  Compare private resident bytes separately from working set and commit.
* `photos.csv` records the first changed frame and the first complete
  frame after each of seven wheel messages. Check all 30 **expected IDs**
  in each six-column block, including the partly visible fifth row. Use
  `first_visible`, `min_visible` and `all_visible_ms` for that comparison.
  `first_count`, `min_count` and `all_ms` still cover the original 24 cells
  for comparison with the December 15 measurements. A stale
  preview, type icon or blank all count as missing. `firstN.png` and
  `stepN.png` show the first and settled observations. PrintWindow times
  include capture overhead.
* For wheel tests, `-MemoryOnly` skips captures during scrolling. In `photo-usage.csv`,
  step −1 is the initial view, steps 0–6 are 305 ms apart, and step 7
  follows another 1.5 s of settling. The last screenshot checks the
  expected IDs starting at 121. Compare private resident bytes and
  cumulative process CPU in this run, separately from frame timings.
  Both metrics exclude the GPU and any out-of-process thumbnail handlers.
* Use a new output directory for each pair. Compare first rounds and
  repeat rounds separately. A fresh profile does not clear the Windows
  thumbnail cache.

## Memory across tabs

Use an English Windows desktop with the generated Basic and Large folders.
For a 200% display with the Details pane enabled, run this from the project root.

```powershell
./tools/perf/run.ps1 -Cases Basic,Large -Tabs 5 -Scale 2 -DetailsPane -Rounds 3 -Out five-tabs
```

Each run starts a fresh folder process. Ctrl+T opens a new tab. Ctrl+L and the
same absolute path load the original directory in it. The test verifies the
window caption and tab count, the client size and the first 18 names and icons
at each step. Ctrl+W closes the extra tabs. Only the private desktop receives
these keystrokes. Use a fresh output name for each run.

The per-process `tabs.csv` file records memory in bytes and cumulative CPU time in
milliseconds. Compare `open` for the first tab, `settled` at the full count, and
`done` about four seconds after the last extra tab closes. Account for the Home
view visited on the way to the next folder. This scenario measures repeated
views of one folder and says little about several unrelated folders.
The elapsed time includes deliberate pauses for UI verification.

Use `-TabCycles 4` with `-Tabs 5` to measure repeated openings and closings
in the same process. The first folder stays open. The first cycle can
allocate shared controls and caches, so compare the `done` samples across
cycles as well as the first `open` sample. Each `cycle-01`, `cycle-02` and
subsequent directory has a separate `tabs.csv` and screenshots. One cycle
keeps the original directory layout. Increasing `-Rounds` still launches
fresh processes.

```powershell
./tools/perf/run.ps1 -Cases Large -Tabs 5 -TabCycles 4 -Scale 1 -DetailsPane -Rounds 1 -Out repeated-tabs
```

## Sustained scrolling

The Basic, Large and Photos workloads accept `-Scale 1` for 100% and
`-Scale 2` for 200%. Both apps must report the requested DPI. The
`-PhotoScale` spelling remains available. Visit and Tree still use a 100%
display. Scale changes the physical size of the client, row probes and
wheel target together. The Basic and Large client stays at 1100 × 700
logical pixels with or without the Details pane.

To compare the list with the same side pane open in both applications, check that Explorer already has its Details pane open. Use the following command in a fresh output directory.

```powershell
pwsh -NoProfile -File tools/perf/run.ps1 -Cases Large -Out long-scroll -Rounds 2 -DetailsPane -ScrollSteps 345
```

The standard fixture has numbered files with a long common suffix. A second run with unrelated names tests memory growth when less of each rendered row can be reused. The optional fixture creates only the Large folder in a fresh root.

```powershell
pwsh -NoProfile -File tools/perf/fixture.ps1 -Root target/varied/wf-perf -VariedNames
pwsh -NoProfile -File tools/perf/run.ps1 -Root target/varied/wf-perf -Cases Large -Out varied-scroll -Rounds 2 -DetailsPane -ScrollSteps 345
```

`-DetailsPane` sets the pane in the temporary RSExplorer profile. It launches RSExplorer normally on the private desktop so the window loads those preferences. Explorer keeps its current layout. Omit this flag when the Explorer pane is closed. Inspect `ready.png` in both folders to check pane widths and column visibility. The wheel targets the Name column even with the pane open.

`scroll.csv` records private working set, process commit, elapsed time and process CPU time before scrolling, after each wheel step and after another 1.5 seconds at rest. Each step sleeps 40 ms after posting input. Use the measured elapsed time for the actual interval. No screenshot is taken between the initial and final memory samples. Check that `last.png` reaches the same row in both applications before comparing the results. Timing the loop does not measure when the compositor displayed a frame.

## Measurement method

- A new non-input desktop for each launch, Windows shell and OS caches left running, normal scheduler priority, 1100 × 700 client. The app order alternates by round. Test frame ownership and DPI are checked. The launcher job is closed at the end and Explorer's separate window host receives a close request. That host can linger for several seconds before exiting. The pre-existing Windows shell is left running. The harness uses the shared declarations and capture job from `tools/compare/isolated.ps1`. It sends window messages only to the test windows and never switches desktops. The RSExplorer capture guard is required.
- `paired` uses 200 or 20,000 synthetic files. Launch timing includes process creation, resizing and observation. `visible_ms` records discovery of a visible frame. `names_ms` and `full_ms` record completed PrintWindow observations with text and icon pixels at 18 fixed row positions. `previous_ms` is the preceding observation, or frame discovery for the first sample. This is not a disk-cold boot, Win+E on a running desktop, or proof the whole directory is loaded. The small-file and large-file test corpora were both visited during calibration.
- Memory uses `K32GetProcessMemoryInfo` with `PROCESS_MEMORY_COUNTERS_EX2`. `private_bytes` means resident private working set, `working_bytes` includes shared pages, `commit_bytes` is private commit. Sampled two seconds after saving the first frame, and again after scrolling and idle. `memory` waits four seconds after sizing before sampling, with no prior frame capture. The Explorer owner is the folder process, excluding desktop and indexers. Other process and GPU resources are excluded from both.
- After a test wheel message and settling, `cpu_ms` measures process CPU across 30 downward wheel messages at 40 ms intervals plus 600 ms settling. No capture occurs during that interval. `idle_cpu_ms` is the following 750 ms after the endpoint screenshot. In `Basic-2-RSExplorer` the layout changed unexpectedly after the ready sample. The raw record is retained. Both members of that pair are excluded from post-scroll and CPU comparisons only. All 16 large-folder endpoints were matched. Verify the first row has advanced to the same name in both apps before publishing a new run.
- `sweep-Visit` times four visits per process into Large from a parent folder. The first is separated from three repeats. `sweep-Tree`, `nameonly` and `alternate` time from Enter after a 60 ms input pause and a query screenshot to ten highlighted matches. Row identities in the stored results were checked across apps. The query itself can start work before Enter. First match is separate. An earlier pilot that failed to focus RSExplorer was discarded before running the paired batches. Explorer uses F3 to focus, RSExplorer uses its search-field hit target. Search times exclude typing. Windows Search catalog membership was not verified.
- `wheel` and `delayed` log the time until the first changed screenshot of the top row, plus icon occupancy before and after settling. 36 separate inputs per process. `photos` uses seven wheel steps per process. It checks all 30 visible positions in a six-column grid, retaining separate counts for the first 24. The color check is independent of the filename check. The initial and final image IDs are checked. Subsequent sessions benefit from warmed Windows thumbnail caches. A displayed blank on the first changed frame is recorded separately from a missing thumbnail with fallback artwork. Steps within a process are correlated. Medians average both middle values and p95 uses nearest rank.
- Marketing review should include additional machines, 150% and 200% scale, indexed personal folders, OneDrive, normal desktop process reuse, a longer memory soak, and real presentation timing. Nothing in this run supports a general superiority claim.
