# Security

## Reporting a problem

Please report a security problem in private, not in a public issue: open the [Security tab](https://github.com/SpookySandwich/RSExplorer/security) of this repository and choose **Report a vulnerability**. Say which version you have, what someone could do with the problem, and how to see it happen. Leave out anything private, such as real file names.

RSExplorer is a preview. Fixes go into the newest version only.

## The search service

This is the part to look at first, because it runs with more rights than you have.

- `rsexplorer-index.exe` is a Windows service that runs as LocalSystem. Reading a drive's file table needs that. It gives up the Windows privileges it does not use.
- Windows asks an administrator to approve it. It then runs from its own copy in Program Files, which only administrators can change.
- It reads the file tables and change journals of the fixed NTFS drives, and keeps the names with rough sizes and dates. It never opens your files and never connects to a network.
- Its index can be opened only by Windows and administrators. It answers over a local pipe, and only to administrators and the accounts it was installed for.
- **This is by design:** a program running in an account that approved the service can learn the names and the rough sizes and dates of all files on those drives, also of files that account may not open. RSExplorer itself shows only what your account may see.

Please report a way for any other account to ask the service, a way to make it write or run something, a way to crash it with a request or a damaged drive, or anything it gives out beyond the list above. Its [README](rsexplorer-index/README.md) describes how it works.

## Other parts worth a look

- Previews and thumbnails from files you did not make. The preview handlers of Windows and your apps run in a separate process, usually with fewer rights.
- ZIP files, which RSExplorer reads and changes itself.
- Setting RSExplorer as the default file manager, and undoing it.
- The setup and its uninstaller. They run with your own rights, and Windows asks for more only for `rsexplorer-index.exe`.
