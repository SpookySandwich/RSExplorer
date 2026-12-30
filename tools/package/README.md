# RSExplorer Windows x64 packages

Run these commands from the repository root in PowerShell 7 on Windows.

```powershell
pwsh -NoProfile -File .\tools\package\Build-Release.ps1
pwsh -NoProfile -File .\tools\package\New-RSExplorerPackage.ps1
pwsh -NoProfile -File .\tools\package\Test-RSExplorerPackage.ps1
pwsh -NoProfile -File .\tools\package\New-RSExplorerSetup.ps1
```

They make two downloads from the same files: `RSExplorer-portable.zip` and `RSExplorer-setup.exe`, both in `target/package/`. None of them runs either program or installs anything.

## The build

`Build-Release.ps1` compiles RSExplorer and its [search service](../../rsexplorer-index/README.md) into `target/publish` and leaves this computer's folder names out of both. An ordinary `cargo build` writes the path of every crate into an executable, which starts in your user folder. The builder refuses an executable that names one. The script also links the C runtime into both, as Windows does not come with `VCRUNTIME140.dll`. The builder refuses an executable that needs it, and one without a version resource, which takes the Windows SDK. The first build downloads the crates in both `Cargo.lock` files from crates.io. Later ones need no network.

The script keeps to your own cargo settings, such as `CARGO_BUILD_JOBS` or a compiler cache, and builds the two programs one after the other. Where several people or agents build on one PC, give it the script that takes turns: `Build-Release.ps1 -Cargo <path to your script>`. It is called with cargo's own arguments and has to pass on the exit code and the environment.

## The portable ZIP

`New-RSExplorerPackage.ps1` reads `rsexplorer.exe` and `rsexplorer-index.exe` in `target/publish/release` on every run. For a different build, pass the same `-Build <folder>` to it and to the test.

It prints the ZIP's SHA-256 and replaces an earlier ZIP only after validation and compression succeed. A failed build can leave the earlier one in place. Check the command exit status before publishing. The test reads the ZIP back, compares both programs and the license files with the checkout, and checks the file list and checksums.

The ZIP includes the [RSExplorer license](../../LICENSE), the [GPUI Fast license](../../gpui-fast/LICENSE), the [license of glint](../../rsexplorer-index/LICENSE-glint.txt), which the search service is made from, a dependency inventory with notices, and the notices of the Rust standard library that come with `rustc`. [Portable.txt](Portable.txt) becomes its `README.txt`.

`Get-DependencyNotices.ps1` reads the locked Windows Cargo metadata offline. Build once on the packaging machine to populate the Cargo cache. Crates without top-level notices use [Extra-Notices.txt](Extra-Notices.txt), which also has the notices of code that GPUI’s Windows renderer adapts. Check the upstream revision and update this file when upgrading those crates. The ZIP verifier regenerates the notices and compares the full text.

## The setup

`New-RSExplorerSetup.ps1` compiles [Setup.iss](Setup.iss) with [Inno Setup](https://jrsoftware.org/inno-setup). Its files come out of the ZIP, all but the two that describe the ZIP. `Get-InnoSetup.ps1` pins the version and its SHA-256, takes it from the project's own releases and unpacks it into `target/inno-setup`. It installs nothing.

The script compiles twice. The first setup is not compressed, so that every file, message and path in it can be read. It must hold each file of the ZIP and no user folder. Then comes the one to publish.

Inno Setup was chosen over the two usual alternatives:

| | Inno Setup | WiX, MSI | NSIS |
| :-- | :-- | :-- | :-- |
| For one user, without an administrator's rights | Yes | Possible, but Windows Installer is made for all users, and its checks complain | Yes |
| Ending a program that runs without a window | By our own step before the files are replaced | Through a custom action | Through a plugin or a script |
| The five languages in one file, chosen by Windows' display language | Yes, translations included | A transform for each language | Yes |
| Windows' look, light and dark | Yes | An old look, or a separate program | An old look, light only |
| What it adds to the files | About 3 MB | Little, but a chain with its own program adds more | Under 0.1 MB |
| License | Free, also for commercial use, with a request to buy a license there | Open source, with a fee for businesses above a certain income | Free (zlib) |

### What it asks of RSExplorer

The setup knows nothing about RSExplorer's windows, registration or service. It runs `RSExplorer.exe` and reads the exit code. [src/setup.rs](../../src/setup.rs) has both sides of this.

| Command | What it does | Exit code |
| :-- | :-- | :-- |
| `--close <folder>` | Closes the copy in that folder, of any version, and has it give up waiting as the default file manager. It ends by itself once its copies and dialogs are done. | 0: nothing ran. 4: it waited without a window. 12: it had windows. 2 more: it is still busy after ten seconds. |
| `--install-service [window]` | Installs the search service if it is missing or older. Windows asks for approval over that window. | 0: it is there. |
| `--uninstall --quiet [window]` | `--uninstall` without RSExplorer's own dialogs. Leaves the registration of another copy alone. | 0: done. 1: the previous file manager could not be restored, nothing was removed. 2: the service is still there. |
| `--from-setup …` | Starts RSExplorer as usual, without a second question about the service. | |

### The test

[Test-SetupOnRunner.ps1](Test-SetupOnRunner.ps1) installs, updates and uninstalls RSExplorer for real. It changes the computer it runs on, so it runs on GitHub's machines only. It works silently and page by page, mostly without an administrator's rights, and keeps pictures of the pages, which are in the run's `packages` artifact. Nobody can answer Windows' question about the search service there. The test has Windows refuse by itself in one round, and works with an administrator's rights, where Windows doesn't ask, in another. The question itself has to be tried by hand: that it appears once, and in front.

### For winget, later

Nothing is submitted there yet. A manifest for the setup needs little more than this, as winget knows Inno Setup's silent switches:

```yaml
Installers:
- Architecture: x64
  InstallerType: inno
  Scope: user
  InstallerUrl: https://github.com/SpookySandwich/RSExplorer/releases/download/v0.1.0/RSExplorer-setup.exe
  InstallerSha256: # from SHA256SUMS.txt
  ProductCode: RSExplorer_is1
  ElevationRequirement: elevatesSelf
  ExpectedReturnCodes:
  - InstallerReturnCode: 1
    ReturnResponse: downgrade
  - InstallerReturnCode: 7
    ReturnResponse: packageInUseByApplication
```

## Releases

1. Raise the version in `Cargo.toml` and add a section for it to [CHANGELOG.md](../../CHANGELOG.md). `Get-ReleaseNotes.ps1` prints what will become the notes.
2. Push a tag with the version, such as `v0.1.0`. GitHub builds both downloads on a clean machine with the scripts above, installs and uninstalls the setup on another, and makes a draft release with both files and their SHA-256 sums.
3. Try both files from the draft. Then publish it by hand. The links in the READMEs lead to the newest published release, so keep the file names.

To try the workflow without a tag, start **Release** by hand under Actions. A new draft takes the place of an earlier one. A version that is published is never replaced. In a public repository GitHub also records where the files were built, which `gh attestation verify RSExplorer-setup.exe --repo SpookySandwich/RSExplorer` checks.

## The search service

`RSExplorer.exe` installs `rsexplorer-index.exe` from its own folder, so the two belong together. The setup has it do so at the end, with one question from Windows. A portable copy does it the first time someone starts it. The service then copies itself to Program Files. Uninstalling removes that copy, the service and its index again.

The service has a version of its own in `rsexplorer-index/Cargo.toml`. Raise it with every change to the service, and only then: Windows asks for approval again when RSExplorer brings a newer one than Windows has.
