# Installation notes

English · [简体中文](install.zh-CN.md)

## Remove the portable version

Run this before you delete the folder. It brings back your previous default file manager and removes Fast search:

```powershell
.\RSExplorer.exe --uninstall
```

If the folder is already gone, remove the search service in PowerShell, opened as an administrator:

```powershell
& "$env:ProgramFiles\RSExplorer search index\rsexplorer-index.exe" uninstall
```

Settings are in `%LOCALAPPDATA%\RSExplorer`, for the installed version too.

Before you move or replace the folder, turn off **Default file manager** in RSExplorer Settings. Otherwise RSExplorer keeps running in the background.

## Install silently

```powershell
.\RSExplorer-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CURRENTUSER
```

| Switch | |
| :-- | :-- |
| `/CURRENTUSER`, `/ALLUSERS` | For you, or for all users, which needs an administrator |
| `/DIR="folder"` | Where to install |
| `/TASKS="startmenuicon,desktopicon"` | Which shortcuts to make |
| `/LANG=en` | `en`, `zh_CN`, `zh_TW`, `ja` or `ko` |
| `/LOG="file"` | Write a log |

| Exit code | |
| :-- | :-- |
| 0 | Installed |
| 1 | A newer version is installed, or the setup couldn't start |
| 7 | RSExplorer was still copying files or had a dialog open |

To uninstall silently, run `unins000.exe` in the installation folder with the first three switches. Add `/DELETESETTINGS` to remove your settings too.
