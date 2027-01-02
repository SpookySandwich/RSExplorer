# Notes for AI working on RSExplorer

RSExplorer is Windows 11 File Explorer rewritten in Rust: the same look and behavior, faster and with less memory. Where the two differ, File Explorer is right. Don't add what File Explorer doesn't have unless the user asks for it.

- **Documents.** Those for people are `README.md`, `docs/CONTRIBUTING.md` and `docs/install.md`, each with a Chinese version (`name.zh-CN.md`). Keep the two in step, and write only what is important and not obvious. Whatever only an AI needs belongs in this file, in English. There is no changelog: the notes of a version are written on its GitHub release.
- **Commits.** One for each feature or fix, with a short title and no description.
- **Checks.** There are no automated tests, and none are wanted. Read the code, run the program, click through what you changed and look at the result. Before you finish: `cargo fmt --check` and `cargo clippy --locked --release -- -D warnings`, and the same with `--manifest-path rsexplorer-index/Cargo.toml`, as the search service is its own crate.
- **The user's PC.** It is in use. Try things on a hidden desktop with a profile of its own (`LOCALAPPDATA`), never with the user's windows, files, clipboard, registry or search service. Leave no window or process behind.

## Comparing with File Explorer

Compare in whatever way shows the difference: look, measure, record frames, read UI Automation. No fixed tool finds everything. What is known:

- `tools/compare/isolated.ps1` runs RSExplorer on a hidden desktop, sends it input and takes pictures. It blocks real file operations.
- `tools/compare/capture.ps1` and `crop.ps1` put both programs side by side with a pixel difference (`difftool.rs`).
- With `isolated.ps1`, `RSEXPLORER_TEST_THEME` (`light`, `dark`, `contrast-light`, `contrast-dark`), `RSEXPLORER_TEST_SCROLLBARS`, `RSEXPLORER_TEST_REDUCE_MOTION` and `RSEXPLORER_TEST_WORK_AREA=client` stand for the settings of Windows.
- File Explorer's command bar, tabs and address bar ignore posted mouse messages. Use UI Automation there. Its hover and pressed states need the real pointer.
- `PrintWindow` leaves out popups, which are windows of their own.
- A posted click is not a real one: Windows sends `WM_MOUSEACTIVATE` first and can move the focus. A bug with the mouse can hide there.
- Pictures can show private names. Keep them out of the repository.

## Speed and memory

An optimization must not change what people see or can do. Measure before and after: same PC, folder, display scale and window size, taking turns, several rounds, medians. `tools/perf/opening.ps1` times windows, folders and tabs, `run.ps1` lists, scrolling and memory. Compare the private working set and the private commit. `tools/perf/memory/inspect.cs` says what a process's memory is used for.

## The interface

Build it as a WinUI control library that an app happens to use.

| Layer | Holds | Knows about |
| --- | --- | --- |
| tokens (`src/fluent`) | colors, type, radii, durations, sampled from File Explorer | nothing |
| `src/ui/primitives` | text, icons, focus ring, fills, motion, hit testing | tokens |
| `src/ui/controls` | buttons, menus, tabs, lists, trees, text boxes, scroll bars | tokens, primitives, its own data and callbacks |
| `src/app`, `src/page` and the other screens | which controls to show, and with what | controls, and the Shell through `shell` |
| `src/shell` | everything that asks Windows | Windows |

- A control takes data and callbacks. It opens no folder, calls no Shell and doesn't name RSExplorer.
- Every state (rest, hover, pressed, focus, disabled, selected, checked), size and animation belongs to the control. If a screen needs more, extend the control. Never copy its look.
- Never draw a guess and correct it a frame later.

## Words on screen

Never write visible text in the source. Add a key to `locales/en.toml` and show it with `tr(Text::Key)` or `trf(Text::Key, &[&value])`.

- Say only what File Explorer says. If it has the same label, put where Windows keeps it into `locales/windows.toml`, chosen by meaning. Otherwise translate it in every file there. The build stops until you do.
- Write whole sentences, never joined pieces.
- Don't word errors. Pass on Windows' own, or use `shell::windows_error(ERROR_…, "detail")`. The detail goes to the log, without file names.
- Widths measured from File Explorer fit its English words. Add `text_mode::growth` for the others.

## The search service

`rsexplorer-index` is a Windows service that keeps the file names of the PC's NTFS drives for Fast search. It is cut down from [glint](https://github.com/shadijhade/glint) at commit `09df865d1fb461eaa92c6a96377af5a3600f9af3`: the readers of the file table and change journal, the snapshot, the pipe and the installer are kept, everything else is left out.

- It runs with system rights. It must never open a file, use the network, or answer an account it was not approved for. Any request can be hostile.
- An answer is complete or says that it is not. The index only rules files out: RSExplorer reads the folders it names and decides itself. So what Windows might treat as the same name is never ruled out.
- A folder can tell another size or date of a file than the file itself, while it is open or after it was written through a hard link. The index can't always know that.
- Raise its version in `rsexplorer-index/Cargo.toml` with every change to it, and only then. Accounts that use Fast search are asked for an administrator's approval again.

## Packages and releases

- A build to give to others: `Build-Release.ps1`, `New-RSExplorerPackage.ps1`, `Test-RSExplorerPackage.ps1`, `New-RSExplorerSetup.ps1` in `tools/package`, in this order. An ordinary build contains the name of the user's folder.
- The setup knows nothing about RSExplorer. It runs `RSExplorer.exe` with the steps in `src/setup.rs` and reads the exit code. `Test-SetupOnRunner.ps1` installs for real and runs on GitHub only.
- Pushing the tag `v` + the version in `Cargo.toml` makes a draft release with the setup, its signature, the ZIP and the checksums. A person writes the notes and publishes it. Running it again keeps the notes of the draft.
- Installed copies accept only a setup signed with the key whose public half is `KEY` in `src/update.rs`. The secret half is the Actions secret `UPDATE_KEY`, made with `minisign -G -E -W` (version 2; older ones have no `-E`). To replace it, sign one more release with the old key that already contains the new public half.

## Code of others

`gpui-fast/` and `vendor/` are other projects with changes of ours. Change them only if there is no other way, and keep our changes when you update them. Two are in `gpui_windows/src`. In `events.rs`, a window that is never to be activated answers `MA_NOACTIVATE`, or a click in a menu outside the main window is lost. In `fast/depth.rs`, the depth pre-pass is off without a graphics card too, or text is often missing there.
