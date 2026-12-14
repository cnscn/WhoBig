# 💪WhoBig

See at a glance what's eating your Windows disk.

Just double-click `whobig.exe` — the path box is already `C:\`. Press `Scan` to start, or use `Browse…` to pick another folder (it scans right away).

<img src="screenshots/window-en.png" width="900">

Switch the UI language with `EN` / `Chinese` in the top-right corner.


## ✨ Key Features

   - 🦀 Powered by Rust: Memory-safe, multi-threaded, and lightning-fast. No more lag.
   - 🛡️ Delete Guard: Enterprise-grade protection. Strictly prevents accidental deletion of system-critical paths (Windows, Program Files, boot files, etc.).
   - ⚡ Smart Caching: LastWriteTime-aware. Subsequent scans complete in milliseconds.
   -  🧪 Rock-Solid Quality: Core logic fully covered by unit tests.


## 🛠️Build

```
cargo build --release    # output: target\release\whobig.exe
```

## 📜 License
MIT · third-party components and font licences: [THIRD-PARTY.md](THIRD-PARTY.md)
