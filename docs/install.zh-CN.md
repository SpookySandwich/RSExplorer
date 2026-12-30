# 安装与卸载

[English](install.md) · 简体中文

需要 x64 电脑和 Windows 11。同一个程序有两种下载方式：

| | [RSExplorer-setup.exe](https://github.com/SpookySandwich/RSExplorer/releases/latest/download/RSExplorer-setup.exe) | [RSExplorer-portable.zip](https://github.com/SpookySandwich/RSExplorer/releases/latest/download/RSExplorer-portable.zip) |
| :-- | :-- | :-- |
| 适合 | 大多数人 | 想先试用，或者想自己决定放在哪个文件夹 |
| “开始”菜单 | 有 | 没有 |
| 更新 | 运行新的安装程序 | 自己替换文件 |
| 搜索服务 | 安装时由 Windows 询问 | 第一次启动时由 Windows 询问 |
| 设置 | 保存在 `%LOCALAPPDATA%\RSExplorer` | 保存在同一位置 |

RSExplorer 没有数字签名，两种下载都可能引起 Windows SmartScreen 警告。想核对下载的文件，可以把它的 SHA-256 与 [Releases 页面](https://github.com/SpookySandwich/RSExplorer/releases)上的 `SHA256SUMS.txt` 对比：

```powershell
Get-FileHash .\RSExplorer-setup.exe
```

## 使用安装程序

1. 打开 `RSExplorer-setup.exe`，选择**安装**。RSExplorer 只为当前 Windows 帐户安装，位置是 `%LOCALAPPDATA%\Programs\RSExplorer`，不需要管理员权限。
2. Windows 会询问一次是否允许安装[搜索服务](search-service.zh-CN.md) `rsexplorer-index.exe`。如果选择“否”，其他功能不受影响，只是搜索会慢一些，RSExplorer 以后会再问。
3. 保持勾选**启动 RSExplorer**，选择**完成**。

### 更新

运行新的安装程序即可。它会先关闭 RSExplorer，即使 RSExplorer 只是作为默认文件管理器在后台等待也一样，装好后可以直接重新打开。如果 RSExplorer 还在复制文件，安装程序会请你稍等，不会中断复制。

设置和默认文件管理器的选择都会保留。只有新版本带有更新的搜索服务时，Windows 才会再次询问。安装程序不会用旧版本替换新版本，想换回旧版本，请先卸载 RSExplorer。

## 使用便携版 ZIP

1. 解压到一个固定的文件夹。
2. 打开 `RSExplorer.exe`，选择**开始浏览**。
3. Windows 会询问是否允许安装搜索服务。如果选择“否”，下次启动 RSExplorer 时会再问一次。

打开程序之前，不会安装任何东西。“便携”是指程序直接在自己的文件夹中运行。它的设置仍然保存在你的用户文件夹里，搜索服务在你允许之后也会装进 Windows。

更新时，先关闭 RSExplorer，再把新的 ZIP 解压到原来的文件夹，覆盖旧文件。如果它是默认文件管理器，关闭窗口后仍会在后台运行，请先关闭这个选项，更新后再打开。

### 从 ZIP 换成安装程序

如果当初解压到了 `%LOCALAPPDATA%\Programs\RSExplorer`，直接运行安装程序，它会接管这个文件夹。

如果放在别的文件夹：

1. 如果打开了**默认文件管理器**，先在 RSExplorer 设置中关闭它，再关闭 RSExplorer。
2. 运行安装程序，然后删除旧文件夹。

两种情况下，设置和搜索服务都会保留。

## 设为默认文件管理器

欢迎页上的**默认文件管理器**默认是关闭的。打开后，当前 Windows 帐户会用 RSExplorer 打开文件夹、驱动器和 Win+E，并在登录时启动它。更改之前会先征求你的确认，安装程序不会替你做这个决定。

桌面和任务栏仍由 Windows 管理，直接调用文件资源管理器的应用也还是会打开文件资源管理器。

以后可以在**更多选项 (…) → RSExplorer 设置**中更改。移动便携版所在的文件夹之前，请先关闭这个选项，也可以运行 `RSExplorer.exe --restore-defaults`，效果相同。

## 卸载

固定的文件夹、文件夹选项、搜索选项和最近输入的地址由 RSExplorer 与文件资源管理器共用，你改过的会保持原样。

### 用安装程序安装的

1. 打开**设置 → 应用 → 安装的应用**，在那里卸载 RSExplorer。
2. 选择是否保留设置，以便以后重新安装时继续使用。
3. Windows 会请你确认删除搜索服务。如果选择“否”，最后的窗口会告诉你以后怎样删除它。

如果 RSExplorer 是默认文件管理器，卸载时会恢复原来的设置。

### 便携版

1. 运行 `RSExplorer.exe --uninstall`。如果 RSExplorer 是默认文件管理器，它会恢复原来的设置，然后删除搜索服务及其索引。删除服务时 Windows 会请你确认。
2. 关闭 RSExplorer，删除它所在的文件夹。
3. 如果想把设置和缓存也清掉，删除 `%LOCALAPPDATA%\RSExplorer`。

### 已经先删掉了文件夹

这时搜索服务仍留在系统中。请以管理员身份打开 PowerShell，运行下面的命令将它删除：

```powershell
& "$env:ProgramFiles\RSExplorer search index\rsexplorer-index.exe" uninstall
```

## 静默安装

```powershell
.\RSExplorer-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

| 参数 | 作用 |
| :-- | :-- |
| `/VERYSILENT` | 不显示任何窗口。`/SILENT` 会显示进度。 |
| `/SUPPRESSMSGBOXES` | 也不显示消息框。 |
| `/NORESTART` | 不重新启动 Windows。RSExplorer 本来也不需要重启。 |
| `/LANG=zh_CN` | 不按 Windows 的显示语言，而是使用指定的语言：`en`、`zh_CN`、`zh_TW`、`ja` 或 `ko`。 |
| `/LOG="文件"` | 记录安装过程。 |

Windows 仍会询问搜索服务，除非安装程序是由当前登录的用户以管理员权限启动的。这样安装之后，卸载时 Windows 也会要求管理员权限。更新时，如果 RSExplorer 原本开着，装好后会重新打开。但安装程序带有管理员权限时不会这样做，否则 RSExplorer 也会得到这些权限。

| 退出代码 | 含义 |
| :-- | :-- |
| 0 | 安装完成，无论是否装上了搜索服务。 |
| 1 | 已经装有更新的版本，或者安装程序无法启动。 |
| 7 | 等了半分钟，RSExplorer 仍有操作未完成。没有替换任何文件。 |
| 其他 | 安装被取消或失败。 |

静默卸载：

```powershell
& "$env:LOCALAPPDATA\Programs\RSExplorer\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

这样会保留设置，加上 `/DELETESETTINGS` 则一并删除。退出代码 0 表示 RSExplorer 已经卸载。Windows 同样会询问搜索服务，没有得到允许时服务会留下。其他代码表示什么都没有删除：RSExplorer 仍有操作未完成，或者无法恢复原来的文件管理器。
