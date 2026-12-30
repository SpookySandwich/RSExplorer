# Contributing

RSExplorer follows File Explorer. If the two differ, that is a bug here. A feature that File Explorer doesn't have usually doesn't belong here either, so please open an issue before you write one.

## Report a difference from File Explorer

This is the most useful thing you can send.

1. Open the same folder in File Explorer and in RSExplorer, in windows of the same size.
2. Take a picture of each. Check both for private file names. The navigation pane shows your own pinned folders.
3. Open an issue with the form **Differs from File Explorer** and add both pictures.

## Build and test

You need Windows 11 on an x64 PC, [rustup](https://rustup.rs), the MSVC C++ build tools and the Windows SDK. [rust-toolchain.toml](rust-toolchain.toml) pins the Rust version. For clippy and formatting, add `rustup component add clippy rustfmt`.

```powershell
cargo build --locked --release
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
cargo fmt --check
```

The search service is a separate program with its own lock file:

```powershell
cargo test --locked --release --features rehearsal --manifest-path rsexplorer-index/Cargo.toml
cargo clippy --locked --release --features rehearsal --all-targets --manifest-path rsexplorer-index/Cargo.toml -- -D warnings
cargo fmt --check --manifest-path rsexplorer-index/Cargo.toml
```

GitHub runs all of these for every pull request, on Windows Server. It also makes both downloads, and installs, updates and uninstalls RSExplorer with the setup. A few tests need something only Windows 11 has. There they print `Skipped:` and the reason, so run them on your own PC too.

Some tests are marked `ignored`. They need a desktop, a special folder or pictures of File Explorer that are not in this repository. The [comparison guide](tools/compare/README.md) describes them, and the [performance guide](tools/perf/README.md) the measurements. For something to give to others, see [packaging](tools/package/README.md).

## Translations

1. Find the string in [locales/en.toml](locales/en.toml). Its key is the same in every file.
2. Look in [locales/windows.toml](locales/windows.toml). If the key is there, the words come from Windows itself and need no translation.
3. If not, change or add the key in your language's file, such as `locales/ja.toml`. Keep `{0}` and `{1}`, in the order your language needs.
4. Build. The build stops if a translation is missing, unknown or drops a placeholder.
5. Set `RSEXPLORER_LANGUAGE` to your language's tag, such as `ja`, start RSExplorer and look at it. Labels from Windows appear in that language only if it is installed.

The setup has a few words of its own in [tools/package/Setup.iss](tools/package/Setup.iss), in the same five languages. The rest of its text comes with Inno Setup.

For a new language, copy `locales/ja.toml` to a file with the language's tag, add it to `LANGUAGES` in [tools/locales/build.rs](tools/locales/build.rs) and to `Language` in [src/locale.rs](src/locale.rs).

## Code

- [AGENTS.md](AGENTS.md) has the rules for the code: how controls, screens and Windows calls are kept apart, and where words come from. They hold for people too.
- Measure File Explorer before you change how something looks or works, and compare again after.
- Add a test for logic you add. Keep a pull request to one thing.
- Raise the version in `rsexplorer-index/Cargo.toml` with every change to the search service, and only then.
- `gpui-fast/` and `vendor/` hold other projects' code with our changes. Change them only when there is no other way.

By contributing you agree that your work is under the [GNU GPL, version 3 or any later version](LICENSE). Please report security problems [in private](SECURITY.md).
