# 💪WhoBig

See at a glance what's eating your Windows disk.

Just double-click `whobig.exe` — the path box is already `C:\`. Press `Scan` to start, or use `Browse…` to pick another folder (it scans right away).

<img src="screenshots/window-en.png?v=3" width="900">


## ✨ Key Features

   - 🦀 Powered by Rust: Memory-safe, multi-threaded, and lightning-fast. No more lag.
   - 🛡️ Delete Guard: Enterprise-grade protection. Strictly prevents accidental deletion of system-critical paths (Windows, Program Files, boot files, etc.).
   - ⚡ Smart Caching: LastWriteTime-aware. Subsequent scans complete in milliseconds.
   -  🧪 Rock-Solid Quality: Core logic fully covered by unit tests.


## 🛠️Build

```
cargo build --release --features default-en   # English UI by default → dist\en\whobig.exe
cargo build --release                          # Chinese UI by default → dist\cn\whobig.exe
```

Same `whobig.exe` name in both folders, only the default language differs. Single-file executables with no runtime dependencies, and no console window when launched.

## 📜 License
MIT · third-party components and font licences: [THIRD-PARTY.md](THIRD-PARTY.md)
