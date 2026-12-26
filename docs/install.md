# Install and uninstall

English · [简体中文](install.zh-CN.md)

You need Windows 11 on an x64 PC. The same program comes in two forms:

| | [RSExplorer-setup.exe](https://github.com/SpookySandwich/RSExplorer/releases/latest/download/RSExplorer-setup.exe) | [RSExplorer-portable.zip](https://github.com/SpookySandwich/RSExplorer/releases/latest/download/RSExplorer-portable.zip) |
| :-- | :-- | :-- |
| Best for | Most people | Trying it, or keeping it in a folder of your choice |
| Start menu | Yes | No |
| Updating | Run the newer setup | Replace the files yourself |
| Search service | Windows asks during the setup | Windows asks at the first start |
| Settings | In `%LOCALAPPDATA%\RSExplorer` | In the same place |

RSExplorer isn't digitally signed, so Windows SmartScreen may warn you about either of them. To check a download, compare its SHA-256 with `SHA256SUMS.txt` on the [Releases page](https://github.com/SpookySandwich/RSExplorer/releases):

```powershell
Get-FileHash .\RSExplorer-setup.exe
```

## With the setup

1. Open `RSExplorer-setup.exe` and choose **Install**. RSExplorer is installed for your Windows account, in `%LOCALAPPDATA%\Programs\RSExplorer`. That takes no administrator's rights.
2. Windows asks you once to approve the [search service](search-service.md), `rsexplorer-index.exe`. If you say no, everything still works, searches just take longer, and RSExplorer asks again another time.
3. Leave **Start RSExplorer** checked and choose **Finish**.

### Update

Run the newer setup. It closes RSExplorer first, also when it only waits in the background as your default file manager, and you can start it again at the end. If RSExplorer is still copying files, the setup asks you to wait and doesn't cut it off.

Your settings and the choice of the default file manager stay as they are. Windows asks about the search service again only if the new version has a newer one. A setup doesn't replace a newer version with an older one. To go back, uninstall RSExplorer first.

## With the portable ZIP

1. Extract the ZIP to a folder you will keep.
2. Open `RSExplorer.exe` and choose **Start browsing**.
3. Windows asks you to approve the search service. If you say no, you are asked again the next time you start RSExplorer.

Nothing is installed before you open the program. Portable means that it runs from its own folder. It still keeps its settings in your user folder, and the search service becomes part of Windows once you approve it.

To update, close RSExplorer and extract the new ZIP over the old files. As your default file manager it keeps running in the background, so turn that off first and on again afterwards.

### Move from the ZIP to the setup

If you extracted the ZIP to `%LOCALAPPDATA%\Programs\RSExplorer`, run the setup. It takes that folder over.

If the folder is somewhere else:

1. Turn off **Default file manager** in RSExplorer Settings, if it is on, and close RSExplorer.
2. Run the setup, then delete the old folder.

Your settings and the search service stay in both cases.

## Make it the default file manager

**Default file manager** on the welcome page is off until you turn it on. It opens folders, drives and Win+E in RSExplorer for your Windows account, and starts it at sign-in. RSExplorer asks before it changes anything. The setup never does this for you.

The desktop and taskbar stay with Windows, and apps that call File Explorer directly still open it.

You will find the choice again under **More options (…) → RSExplorer Settings**. Turn it off before you move the folder of the portable version. `RSExplorer.exe --restore-defaults` does the same.

## Uninstall

RSExplorer shares pins, folder options, search options and recent addresses with File Explorer. What you changed there stays as you left it.

### Installed with the setup

1. Open **Settings → Apps → Installed apps** and uninstall RSExplorer there.
2. Choose whether to keep your settings, in case you install RSExplorer again.
3. Windows asks you to approve the removal of the search service. If you say no, the last window tells you how to remove it later.

If RSExplorer is your default file manager, this brings back the settings you had before.

### Portable

1. Run `RSExplorer.exe --uninstall`. If RSExplorer is your default file manager, it brings back the settings you had before. Then it removes the search service and its index, for which Windows asks for approval.
2. Close RSExplorer and delete its folder.
3. To remove its settings and caches too, delete `%LOCALAPPDATA%\RSExplorer`.

### If the folder is already gone

The search service is still there. Remove it in PowerShell, opened as an administrator:

```powershell
& "$env:ProgramFiles\RSExplorer search index\rsexplorer-index.exe" uninstall
```

## Install silently

```powershell
.\RSExplorer-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

| Switch | What it does |
| :-- | :-- |
| `/VERYSILENT` | Shows no windows. `/SILENT` shows the progress. |
| `/SUPPRESSMSGBOXES` | Shows no messages either. |
| `/NORESTART` | Never restarts Windows. RSExplorer doesn't need that anyway. |
| `/LANG=en` | Uses this language in place of the one Windows is displayed in: `en`, `zh_CN`, `zh_TW`, `ja` or `ko`. |
| `/LOG="file"` | Writes down what was done. |

Windows still asks about the search service, unless the setup was started with administrator's rights by the user who is signed in. After such a setup, Windows asks for these rights when you uninstall as well. An update opens RSExplorer again if it was open, but not when the setup has administrator's rights, as RSExplorer would get them too.

| Exit code | Meaning |
| :-- | :-- |
| 0 | Installed, with or without the search service. |
| 1 | A newer version is installed already, or the setup couldn't start. |
| 7 | RSExplorer was still busy after half a minute. Nothing was replaced. |
| Any other | The setup was canceled or failed. |

To uninstall silently:

```powershell
& "$env:LOCALAPPDATA\Programs\RSExplorer\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

This keeps your settings. Add `/DELETESETTINGS` to remove them too. Exit code 0 means that RSExplorer was removed. Windows asks about the search service here as well, and without your approval the service stays. With any other code nothing was removed: RSExplorer was still busy, or it couldn't bring back your previous file manager.
