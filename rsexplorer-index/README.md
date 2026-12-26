# The search index

Finds files by name on whole NTFS drives. A small Windows service reads each drive's file table once, keeps the names with
their rough sizes and dates in memory, follows the drive's change journal, and answers RSExplorer over a pipe.
RSExplorer then looks into the folders the service names and applies File Explorer's own rules to what is there. So a
result is always something that is there and that the user may see, and the index only saves looking everywhere else.

The program takes this crate without the feature `service`, and gets the client alone. The service never loads the
interface.

## Where it comes from

Cut down from the index of [glint](https://github.com/shadijhade/glint) at commit
`09df865d1fb461eaa92c6a96377af5a3600f9af3`, Copyright (c) 2025-2026 Shadi Sadi, MIT (`LICENSE-glint.txt`). The first commit
of this folder is glint's code byte for byte, so `git diff` shows every change.

Kept from glint: the readers of the file table and the change journal, the index in memory, the snapshot with its checks,
the pipe with its access list and limits, the installer, and the tests and fuzz targets of all of these.

Left out: the history of moved and deleted files, folder sizes and their growth, labels, tags and comments with the file
streams that hold them, shadow copies, ReFS, close matches, ranking, the search syntax, self-update, everything for the
Microsoft Store, a console mode, and the helper that changes access to folders. The names in the change journal are not
read either.

Changed or new:

| What | Why |
| --- | --- |
| An answer is complete or it says that it is not | RSExplorer shows "nothing found" without looking further. Before each answer the index takes in the journal up to that moment. A lost, damaged or unreadable record means no answer until the drive is known again. |
| Names are folded as Windows compares them (`fold.rs`) | Windows takes `café` for `cafe` and, in Danish, `Århus` for `aarhus`. What it may take as the same is never ruled out. The tests hold this against Windows in every language it has. |
| A search names a folder by its file reference and its volume's serial number | A path can lead through a link or a `subst` drive, and a drive letter can change hands. |
| 12 bytes for each file record in place of 40, and every name stored once while the drive is read | Less than half the memory, and a lower peak. The program reads the exact size, date and attributes in the folder anyway, so the index only keeps what it takes to rule files out. |
| Large answers are sent in parts | A client that reads slowly holds neither the index nor the memory for a whole answer. |
| Only drives that stay in the PC | An open drive can't be unplugged safely. |
| One conditions type (`Test`) in place of a query language | The program has Windows' own parser. Requests are bounded in size, depth and number of conditions. |
| Libraries come from System32 alone | The installer runs elevated from the program's folder, which others may be able to write to. |

## What the service reads and keeps

It reads the NTFS file table and change journal of the fixed drives. From these it keeps the names, the class of each
size (four to every doubling) and the day of the last change, in memory and in a snapshot that only SYSTEM and administrators
can open. It never opens a file, and never
connects to a network. Small files have their contents inside the file table itself: those bytes pass through its memory
and are not looked at or kept.

Whoever may ask the service can learn the names and the rough sizes and dates of all files on those drives, also of those
in folders that are closed to them. Only SYSTEM, administrators and the users it was installed for may ask. RSExplorer
itself shows only what it finds in the folders with the user's own rights.

If a drive has its change journal switched off, the service switches it on, and it stays on after the service is removed.

## Versions

RSExplorer asks for approval again when it brings a newer service than Windows has, so raise the version in `Cargo.toml`
with every change to the service, and only then.

## Limits

- NTFS drives that stay in the PC and have a letter. RSExplorer reads the folders everywhere else.
- A search of a drive that is still being read waits for it.
- A few names are never ruled out by the index, such as those with an emoji. RSExplorer looks at them itself.
- In Albanian, Hawaiian and the technical sort of Hungarian Windows compares names in ways the index does not follow. There
  it narrows by kind, size and date alone.
- An answer with more matches than one part holds is made in several steps. A file that is replaced by another of the same
  name between two of these can be missing from it.
- A folder can tell another size or date of a file than the file itself: while a program has it open, and when it was written
  through another name (hard links), even if that name is gone by now. File Explorer and RSExplorer show and search what the
  folder tells, so the index rules out none of these files by size or date. It knows them from the change journal, which
  reaches back a few hours on a busy drive. What happened before that, when the drive is first read, it can't know. Then such
  a file can be missing from a search for the wrong size or date in its folder, until a program opens it there.
- A folder's own date can be newer than the one shown for it, until something opens the folder. A search by date goes by the
  newer one.

## Building and testing

```powershell
cargo build --release                                  # rsexplorer-index.exe
cargo test --release --features rehearsal              # all tests, without an administrator's rights
cargo clippy --release --features rehearsal --all-targets
cargo test --release --features rehearsal --lib measure::made_up -- --ignored --nocapture   # memory and search times
```

`tools/Test-SearchIndex.ps1` is the only thing that installs the service outside the program: it measures it, compares its
answers with the folders, and removes it again. `Test-SearchIndex.Approved.ps1` is the part that runs behind the approval prompt.
`-Rehearse` tries both without installing anything.

The fuzz targets in `fuzz/` need a nightly compiler and `cargo-fuzz` (`cargo fuzz run mft_record`). The tests run the same
entries over the same seeds, damaged in thousands of ways, with the ordinary compiler.
