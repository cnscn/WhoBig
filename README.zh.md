# 💪WhoBig 谁占得大

Windows 谁吃了磁盘一眼就知道。

双击 `whobig.exe` 即可，路径栏已填好 `C:\`，点「扫描」开始；点 `浏览…` 可以挑目录（选完直接扫）。

<img src="screenshots/window-zh.png?v=3" width="900">

界面右上角 `EN` / `CN` 一键切换。

## ✨ 核心特性
- 🦀 **Rust 驱动**：内存安全，多线程极速扫描，告别卡顿。
- 🛡️ **Delete Guard**：内置系统级防护，严拒误删 Windows/Program Files/引导文件等核心目录。
- ⚡ **智能缓存**：基于 LastWriteTime 感知，二次扫描瞬间完成。
- 🧪 **工程级质量**：核心逻辑全覆盖测试，稳如磐石。


## 🛠️构建

```
cargo build --release --features default-en   # 默认英文界面 → dist\en\whobig.exe
cargo build --release                          # 默认中文界面 → dist\cn\whobig.exe
```

两版同名 `whobig.exe`，只靠目录区分默认语言。单文件 exe，无运行时依赖，双击不会弹控制台窗口。

## 📜 License
MIT · 第三方组件与字体许可见 [THIRD-PARTY.md](THIRD-PARTY.md)
