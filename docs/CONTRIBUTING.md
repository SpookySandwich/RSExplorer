# Contributing

English · [简体中文](CONTRIBUTING.zh-CN.md)

RSExplorer should be File Explorer, only faster. There are three kinds of contribution:

1. **Something differs from File Explorer.** This is the most useful kind. If RSExplorer looks or behaves differently, that is a bug. Show both programs in the same folder, with a picture of each.
2. **Speed or memory.** Welcome, as long as nothing looks or works differently afterwards. Give the numbers before and after, and say how you measured them.
3. **A new feature.** We try to avoid what File Explorer doesn't have, but consider it if it is reasonable, such as smooth scrolling. Open an issue before you write it.

Check your pictures for private file names. The navigation pane shows your pinned folders.

## Build and test

You need Windows 11 x64, [rustup](https://rustup.rs), the MSVC C++ build tools and the Windows SDK.

```powershell
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
cargo fmt --check
```

Keep a pull request to one thing. If you work with an AI, have it read [AGENTS.md](AGENTS.md) first.

## Translations

Most words come from Windows itself. The others are in [locales](../locales), one file for each language. Find the English words in `en.toml`, and change the same key in your language's file. Keep `{0}` and `{1}`. To see the result, set `RSEXPLORER_LANGUAGE` to your language, such as `ja`, and start RSExplorer.

By contributing you agree that your work is under the [GPL 3.0 or later](../LICENSE).
