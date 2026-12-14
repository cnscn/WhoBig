# 💪WhoBig 谁占得大

Windows 磁盘占用分析工具 —— 谁吃了磁盘，一眼就知道。

双击 `whobig.exe` 即可，路径栏已填好 `C:\`，点「扫描」开始；点 `浏览…` 可以挑目录（选完直接扫）。

<img src="screenshots/window-zh.png" width="900">

界面右上角 `EN` / `CN` 一键切换语言。

## ✨ 核心特性

- 🦀 **Rust 驱动**：内存安全，单文件 exe（约 7 MB），无运行时依赖，双击不弹控制台。
- 🛡️ **Delete Guard**：内置系统级防护，Windows / Program Files / 引导文件等核心目录在软件层直接拒绝删除。
- ⚡ **智能缓存**：按目录 `LastWriteTime` 记体积，目录没变就整棵子树跳过，二次扫描基本是 0 秒。
- 🔄 **自动刷新**：盯着当前层的 mtime（0.7 秒一次），外面删了东西会自动重扫这一层并恢复选中。
- 🎨 **现代 UI**：基于 egui 构建，体积条 + 占比进度条，谁最胖一眼看得出。
- 🔍 **快速定位**：逐层下钻、按名称过滤、只看目录、大小阈值、一键看「空间大户」。
- 🧪 **工程级质量**：核心逻辑 29 项单元测试覆盖。

## 📁 项目结构

```
whobig/
├── src/
│   ├── main.rs       # 主程序入口、UI 界面、事件处理
│   ├── scan.rs       # 扫描核心：后台线程逐层遍历，边扫边出结果
│   ├── model.rs      # 目录树数据结构（扁平 arena + 索引）
│   ├── cache.rs      # 目录 mtime → 体积 的缓存读写
│   ├── i18n.rs       # 中英文案与数字格式
│   └── util.rs       # 工具函数：格式化、回收站删除、删除防护、系统信息
├── assets/           # 应用图标（编译进 exe）
├── screenshots/      # 界面截图
├── Cargo.toml        # 项目配置
├── THIRD-PARTY.md    # 第三方组件与字体许可
└── README.md         # 本文档
```

## 🛠️ 构建

```bash
# 默认英文界面
cargo build --release --features default-en   # → target\release\whobig.exe

# 默认中文界面
cargo build --release                          # → target\release\whobig.exe
```

`cargo` 只把 exe 放在 `target\release\`；仓库里的 `build.ps1` 会把两版分别拷成 `dist\en\whobig.exe` 和 `dist\cn\whobig.exe`（同名，靠目录区分默认语言），并顺带跑一遍测试。

## 💡 使用说明

1. **启动**：双击运行，路径栏默认 `C:\`，点「扫描」才开始（不点不扫）。
2. **换目录**：路径栏输入后回车，或点「浏览…」，选完立刻扫。
3. **看排行**：列表按体积排序，右侧「占父目录比」进度条显示占比；双击 / 回车进入子目录。
4. **筛选**：按名称过滤、只看目录、设大小阈值。
5. **删除**：勾选后按 Delete，默认进回收站（可还原），确认框里可改成永久删除；系统目录会被拦下。
6. **缓存对冲**：某个目录的体积看着不对，点行里的「缓存 · 重算」只重算这一棵，差额自动补到所有祖先。
7. **切换语言**：右上角 `EN` / `CN`。

## 📜 License

MIT · 第三方组件与字体许可见 [THIRD-PARTY.md](THIRD-PARTY.md)
