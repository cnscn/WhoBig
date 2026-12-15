# 💪WhoBig

A disk usage analyser for Windows — see at a glance what's eating your disk.

Just double-click `whobig.exe` — the path box is already `C:\`. Press `Scan` to start, or use `Browse…` to pick another folder (it scans right away).

<img src="screenshots/window-en.png?v=3" width="900">

Switch the UI language with `EN` / `CN` in the top-right corner; the light/dark theme sits next to it. Both choices are remembered, so the app reopens the way you left it.

## ✨ Key Features

- 🦀 **Powered by Rust**: memory-safe, one single exe (~7 MB), no runtime dependencies, no console window on launch.
- 🛡️ **Delete Guard**: system-critical paths (Windows, Program Files, boot files…) are refused at the app level, not just by the OS.
- ⚡ **Smart caching**: folder sizes are keyed on `LastWriteTime`, so an unchanged folder skips its whole subtree — the second scan is basically instant.
- 🔄 **Auto refresh**: the current folder's mtime is polled every 0.7 s; delete something in Explorer and the list re-scans the layer, keeping your selection.
- 🎨 **Modern UI**: built with egui — size column plus a share bar, so the biggest hog stands out immediately.
- 🔍 **Fast drill-down**: step into folders, filter by name, folders only, size threshold, and a "biggest files" side panel.
- 🧪 **Rock-solid quality**: 29 unit tests covering the core logic.

## 📁 Project Layout

```
whobig/
├── src/
│   ├── main.rs       # entry point, UI, event handling
│   ├── scan.rs       # scanning core: background thread walks the tree, results stream in
│   ├── model.rs      # directory tree (flat arena + indices)
│   ├── cache.rs      # folder mtime → size cache
│   ├── i18n.rs       # every bilingual string; the code only refers to keys
│   ├── settings.rs   # remembers the chosen language and theme
│   └── util.rs       # formatting, recycle-bin delete, delete guard, disk info
├── assets/           # app icon (compiled into the exe)
├── screenshots/      # UI screenshots
├── Cargo.toml        # project config
├── THIRD-PARTY.md    # third-party components and font licences
└── README.md         # this file
```

## 🛠️ Build

```bash
# English UI by default
cargo build --release --features default-en   # → target\release\whobig.exe

# Chinese UI by default
cargo build --release                         # → target\release\whobig.exe
```

`cargo` only drops the exe in `target\release\`; `build.ps1` copies both variants to `dist\en\whobig.exe` and `dist\cn\whobig.exe` (same file name, the folder picks the default language) and runs the test suite.

## 💡 Usage

1. **Start**: double-click, the path box shows `C:\`. Nothing is scanned until you press `Scan`.
2. **Pick a folder**: type a path and press Enter, or use `Browse…` — the chosen folder is scanned immediately.
3. **Read the list**: sorted by size, with a share-of-parent bar on the right; double-click or Enter to drill in.
4. **Filter**: by name, folders only, or a size threshold.
5. **Delete**: tick items and press Delete — recycle bin by default, with a permanent option in the confirm dialog. System folders are blocked.
6. **Cache override**: if a folder's size looks off, hit `cached · recount` on that row; only that subtree is re-measured and the difference propagates to all ancestors.
7. **Language & theme**: `EN` / `CN` and the light/dark toggle in the top-right corner; both stick for next launch.

## 📜 License

MIT · third-party components and font licences: [THIRD-PARTY.md](THIRD-PARTY.md)
