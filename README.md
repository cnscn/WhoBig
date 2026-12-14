# WhoBig 谁占得大

Windows 谁吃了磁盘一眼就知道。

双击 `whobig.exe` 即可，默认扫 C 盘根目录；路径那一栏点 `浏览…` 可以挑目录（选完直接扫）。

<img src="screenshots/window-zh.png" width="900">

界面右上角 `EN` / `中文` 一键切换。

## 构建

```
cargo build --release    # 产物在 target\release\whobig.exe
```

MIT · 第三方组件与字体许可见 [THIRD-PARTY.md](THIRD-PARTY.md)
