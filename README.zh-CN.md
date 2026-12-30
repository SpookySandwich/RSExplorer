<div align="center">

<img src="docs/images/icon.png" width="100" height="100" alt="">

# RSExplorer

### 用 Rust 写的 Windows 文件资源管理器

还是你熟悉的界面和用法，响应更快，搜索更快，占用的内存也更少。

[![CI](https://github.com/SpookySandwich/RSExplorer/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/SpookySandwich/RSExplorer/actions/workflows/ci.yml) [![版本 0.1.0](https://img.shields.io/badge/version-0.1.0-0067c0?style=flat&labelColor=30363d)](https://github.com/SpookySandwich/RSExplorer/releases) [![许可证：GPL 3.0 或更高版本](https://img.shields.io/badge/license-GPL--3.0--or--later-0067c0?style=flat&labelColor=30363d)](LICENSE) [![Windows 11，x64](https://img.shields.io/badge/Windows_11-x64-0067c0?style=flat&labelColor=30363d)](#下载)

[为什么](#为什么要重写) · [下载](#下载) · [设为默认](#设为默认文件管理器) · [功能](#功能) · [与文件资源管理器对比](#与文件资源管理器对比) · [编译](#编译) · [English](README.md)

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/cover-dark.zh-CN.webp">
  <img src="docs/images/cover-light.zh-CN.webp" width="100%" alt="RSExplorer 中的一个文件夹，里面有照片和文档，开着三个标签页和预览窗格">
</picture>
</p>

</div>

## 为什么要重写？

RSExplorer 是用 Rust 重写的 Windows 文件资源管理器。它启动更快，占用的内存更少，在整个驱动器上找一个文件只需半秒左右。我们的目标是让界面和操作体验的每个细节都与原版一致。

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/speed-dark.zh-CN.webp">
  <img src="docs/images/speed-light.zh-CN.webp" width="100%" alt="条形图，RSExplorer 与文件资源管理器对比。在 500 万个文件中按名称搜索：0.5 秒对 76 秒。打开新窗口：0.09 秒对 0.40 秒。在新标签页中显示主文件夹：0.23 秒对 1.6 秒。启动并显示 2 万个文件：0.33 秒对 1.2 秒。新窗口占用的内存：53 MB 对 107 MB。">
</picture>
</p>

<sub>在同一台 Windows 11 笔记本上与文件资源管理器轮流测试，取中位数。所搜索的驱动器没有 Windows 索引，除用户文件夹外通常都是这样。内存占用会随使用增加，搜索索引每 100 万个文件另占约 30 MB。<a href="tools/perf/README.md#december-24-measurements">测试方法（英文）</a></sub>

## 哪个是 Windows 自带的文件资源管理器？

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/which-dark.zh-CN.webp">
  <img src="docs/images/which-light.zh-CN.webp" width="100%" alt="A、B 两个窗口显示同一个照片文件夹，看上去一样">
</picture>
</p>

<details>
<summary><b>看答案</b></summary>
<br>

**A 是文件资源管理器，B 是 RSExplorer。**

</details>

## 实际使用

<p>
<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/in-use-still.zh-CN.webp">
  <img src="docs/images/in-use.zh-CN.webp" width="100%" alt="RSExplorer 打开文件夹，在预览窗格中显示照片，切换标签页，并在输入时搜索">
</picture>
</p>

## 功能

<table>
<tr>
<td width="50%" valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/tabs-dark.zh-CN.webp"><img src="docs/images/tabs-light.zh-CN.webp" alt="一个窗口里的三个标签页"></picture>
<p><b>标签页</b><br>可以调整顺序、移到另一个窗口，或者单独成为一个窗口。</p>
</td>
<td width="50%" valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/preview-dark.zh-CN.webp"><img src="docs/images/preview-light.zh-CN.webp" alt="文件列表旁边的预览窗格"></picture>
<p><b>预览和详细信息</b><br>图片、文本、PDF、Office 文件，以及 Windows 能预览的其他文件。</p>
</td>
</tr>
<tr>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/layouts-dark.zh-CN.webp"><img src="docs/images/layouts-light.zh-CN.webp" alt="按“详细信息”布局显示并分组的文件夹"></picture>
<p><b>八种布局</b><br>可以排序、分组、按列筛选，每个文件夹单独记住。</p>
</td>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/gallery-dark.zh-CN.webp"><img src="docs/images/gallery-light.zh-CN.webp" alt="图库，最新的照片排在最前"></picture>
<p><b>图库</b><br>所有照片放在一起，最新的排在最前。</p>
</td>
</tr>
<tr>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.zh-CN.webp"><img src="docs/images/search-light.zh-CN.webp" alt="搜索结果，匹配的文字以高亮显示"></picture>
<p><b>搜索</b><br>在整个驱动器上按名称搜索只要半秒左右，也能搜索属性和内容，语法与 Windows 相同。</p>
</td>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/menu-dark.zh-CN.webp"><img src="docs/images/menu-light.zh-CN.webp" alt="一张照片的右键菜单"></picture>
<p><b>右键菜单</b><br>Windows 和各个应用的命令，都在原来的位置。</p>
</td>
</tr>
<tr>
<td valign="top">
<img src="docs/images/themes.zh-CN.webp" alt="同一个窗口，一半是浅色主题，一半是深色主题">
<p><b>浅色和深色</b><br>还有高对比度主题，跟随 Windows 设置。</p>
</td>
<td valign="top">
<picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/languages-dark.webp"><img src="docs/images/languages-light.webp" alt="英文和简体中文的 RSExplorer"></picture>
<p><b>你的语言</b><br>文字直接取自 Windows，用词一致。</p>
</td>
</tr>
</table>

以上图片中的文件都是为演示准备的。

<details>
<summary><b>还有这些</b></summary>
<br>

- **文件夹：** 紧凑视图、项目复选框、键入以选择，文件可以拖到标签页、工具栏和固定的文件夹上。
- **文件操作：** 复制、移动、重命名、删除到回收站、撤消和拖放。
- **各个位置：** 主文件夹、此电脑、网络、库、Linux、回收站和压缩文件。ZIP 文件里的内容可以直接修改，其他压缩格式不行。
- **预览在独立进程中运行：** Windows 和各应用提供的预览程序与 RSExplorer 分开运行，权限通常也更低。

详细说明见[功能与限制](FEATURES.md)（英文）。

</details>

## 与文件资源管理器对比

| | 文件资源管理器 | RSExplorer |
| :-- | :-- | :-- |
| 布局、用词和快捷键 | 你熟悉的样子 | 相同，逐图比对过 |
| 固定的文件夹、文件夹选项、最近输入的地址 | 与 RSExplorer 共用 | 与文件资源管理器共用 |
| 源代码 | 不公开 | 公开，一个完整的 Rust 项目，连按钮都在里面 |
| 按名称搜索 | 有 Windows 索引就用索引，没有就逐个查找文件夹 | 自带索引，包含电脑中 NTFS 驱动器上的文件名 |
| 应用的右键菜单命令 | 全部 | 几乎全部，少数应用只在文件资源管理器中添加 |
| 控制面板 | 在窗口内打开 | 在 Windows 自己的窗口中打开 |
| 固定到任务栏 | 有 | 没有 |
| 桌面和任务栏 | 有 | 没有，仍由 Windows 管理 |

## 下载

目前是预览版。日常的文件操作已经可以用，部分 Windows 集成和辅助功能仍在开发中。

| | 安装版 | 便携版 |
| :-- | :-- | :-- |
| Windows 11，x64 | [RSExplorer-setup.exe](https://github.com/SpookySandwich/RSExplorer/releases/latest/download/RSExplorer-setup.exe) | [RSExplorer-portable.zip](https://github.com/SpookySandwich/RSExplorer/releases/latest/download/RSExplorer-portable.zip) |

软件没有数字签名，Windows 可能会弹出警告。说明见[安装与卸载](docs/install.zh-CN.md)。

## 设为默认文件管理器

<img src="docs/images/default-manager.zh-CN.png" width="100%" alt="点击工具栏上的更多选项（…），选择 RSExplorer 设置，在 Windows 集成下打开默认文件管理器，选择“是”确认。">

## 搜索服务

按名称搜索这么快，是因为有一个小型 Windows 服务把 NTFS 驱动器上的文件名保存在内存里。它从不打开你的文件，也不会通过网络发送任何内容。Windows 会询问一次是否允许安装。不装也能正常使用，只是搜索会慢一些。

## 语言

RSExplorer 跟随 Windows 的显示语言。为了避免重复翻译，与文件资源管理器共用的界面文字直接从 Windows 读取，只有少量文字需要手动翻译。想修改或添加翻译，请看[翻译说明](CONTRIBUTING.md#translations)（英文）。

## 编译

先安装 [rustup](https://rustup.rs)、MSVC C++ 生成工具和 Windows SDK，然后在 PowerShell 中运行：

```powershell
cargo build --locked --release
.\target\release\rsexplorer.exe
```

这样编译出来的程序旁边没有搜索服务，搜索时直接读取文件夹。普通编译的程序里还会带有你的用户文件夹名，如果要发给别人，请按[打包说明](tools/package/README.md)（英文）编译。

怎样测试、怎样报告与文件资源管理器不同的地方，见[贡献指南](CONTRIBUTING.md)（英文）。安全问题请看[安全说明](SECURITY.md)（英文）。

## 致谢与许可

RSExplorer 自身的代码采用 [GPL 3.0 或更高版本许可证](LICENSE)。

- 界面由经过修改的 [GPUI Fast](gpui-fast/) 绘制，它采用 [Apache 2.0 许可证](gpui-fast/LICENSE)。
- 搜索服务基于 Shadi Sadi 的 [glint](https://github.com/shadijhade/glint) 索引实现，采用 [MIT 许可证](rsexplorer-index/LICENSE-glint.txt)。
- 其他依赖项遵循各自的许可证，两种下载都附有全部许可证。
- 安装程序用 Jordan Russell 和 Martijn Laan 的 [Inno Setup](https://jrsoftware.org/inno-setup) 制作。

RSExplorer 是独立项目，并非由 Microsoft 开发，也未获得 Microsoft 认可。提到 Windows 和文件资源管理器，只是为了说明它与它们的关系。
