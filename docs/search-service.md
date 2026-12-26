# The search service

English · [简体中文](search-service.zh-CN.md)

To find files by name without looking through every folder, RSExplorer comes with a small Windows service, `rsexplorer-index.exe`. You need no other program for that. The service is optional: without it, searches read the folders and take longer.

## What it reads and keeps

It reads the file tables of the NTFS drives in your PC and keeps the names, with rough sizes and dates, in an index that only Windows and administrators can open. It follows the changes on these drives, so the index stays current. The index stays in memory, on top of what RSExplorer itself uses: the more files you have, the more.

It never opens your files, so it doesn't know what is in them, and it sends nothing over a network.

Network drives, FAT and exFAT drives, and drives that can be unplugged are not in the index. RSExplorer reads their folders when you search there.

## Who can learn what from it

RSExplorer shows you only what your account may see.

But the service knows the names of all files on these drives. On a shared PC, another program running in an account that approved the service could learn the names of other people's files.

## What it changes

- Windows asks for approval once, during the setup or at the first start of the portable version, and again when RSExplorer comes with a newer service. The service then copies itself to Program Files and starts with Windows. It runs with system rights, because reading a drive's file table needs them.
- If a drive has its change journal switched off, the service switches it on. It stays on after the service is removed.
- Uninstalling RSExplorer removes the service and its index. [Uninstall](install.md#uninstall) has the steps, also for the portable version.

It is made from the index of [glint](https://github.com/shadijhade/glint) by Shadi Sadi. [How it works](../rsexplorer-index/README.md) is for those who want to read the code, and [Security](../SECURITY.md) says how to report a problem.
