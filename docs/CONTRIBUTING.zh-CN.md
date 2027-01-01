# 贡献指南

[English](CONTRIBUTING.md) · 简体中文

RSExplorer 应该与文件资源管理器一样，只是更快。贡献分为三类：

1. **与文件资源管理器不同的地方。** 这类反馈最有用。RSExplorer 的外观或行为只要不一样，就是错误。请在同一个文件夹中给两个程序各截一张图。
2. **速度或内存优化。** 欢迎，前提是外观和用法都不变。请给出优化前后的数据，并说明测量方法。
3. **新功能。** 文件资源管理器没有的功能，我们尽量不加，但合理的可以考虑，例如平滑滚动。动手写之前请先提交 issue。

请检查截图中有没有私人文件名，导航窗格会显示你固定的文件夹。

## 编译和测试

需要 Windows 11 x64、[rustup](https://rustup.rs)、MSVC C++ 生成工具和 Windows SDK。

```powershell
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
cargo fmt --check
```

一个 pull request 只做一件事。如果使用 AI，请先让它读 [AGENTS.md](AGENTS.md)（英文）。

## 翻译

大部分文字直接取自 Windows，其余的在 [locales](../locales) 中，每种语言一个文件。在 `en.toml` 中找到英文，再修改你的语言文件中相同的键，保留 `{0}` 和 `{1}`。想查看效果，把 `RSEXPLORER_LANGUAGE` 设为你的语言，例如 `ja`，然后启动 RSExplorer。

提交贡献即表示你同意以 [GPL 3.0 或更高版本](../LICENSE)发布你的作品。
