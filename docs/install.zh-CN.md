# 安装说明

[English](install.md) · 简体中文

## 删除便携版

删除文件夹之前，请先运行下面的命令。它会恢复原来的默认文件管理器，并删除快速搜索：

```powershell
.\RSExplorer.exe --uninstall
```

如果文件夹已经删掉了，请以管理员身份打开 PowerShell，删除搜索服务：

```powershell
& "$env:ProgramFiles\RSExplorer search index\rsexplorer-index.exe" uninstall
```

设置保存在 `%LOCALAPPDATA%\RSExplorer`，安装版也一样。

移动或替换文件夹之前，请先在“RSExplorer 设置”中关闭**默认文件管理器**，否则 RSExplorer 会一直在后台运行。

## 静默安装

```powershell
.\RSExplorer-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CURRENTUSER
```

| 参数 | |
| :-- | :-- |
| `/CURRENTUSER`、`/ALLUSERS` | 仅为自己安装，或为所有用户安装（需要管理员） |
| `/DIR="文件夹"` | 安装位置 |
| `/TASKS="startmenuicon,desktopicon"` | 创建哪些快捷方式 |
| `/LANG=zh_CN` | `en`、`zh_CN`、`zh_TW`、`ja` 或 `ko` |
| `/LOG="文件"` | 写入日志 |

| 退出代码 | |
| :-- | :-- |
| 0 | 安装完成 |
| 1 | 已经装有更新的版本，或者安装程序无法启动 |
| 7 | RSExplorer 仍在复制文件，或者有对话框没有关闭 |

静默卸载时，用前三个参数运行安装文件夹中的 `unins000.exe`。加上 `/DELETESETTINGS` 会同时删除设置。
