# CrowShell

CrowShell is a desktop environment for Windows 11 (x64), written in native Rust. It gives
you one look and one place for the things Windows spreads over four generations of windows:
a floating dock, a launcher, a file manager, Settings, Task Manager and the MMC consoles,
plus the small programs and desktop touches that Windows XP and 7 had and 11 lost. It runs
fine beside Explorer, and it can also run without it.

There is no web runtime anywhere: no WebView2, Electron, HTML or JavaScript. Windows are drawn
with Direct2D and DirectWrite, and nothing is sent over the network unless you ask for it
(the optional PC helper downloads a language model only when you click to).

## What it replaces

- The taskbar, Start menu, notification area, Alt+Tab, Task View, quick settings, the calendar
  and notification panel, the emoji picker and clipboard history (the dock and launcher).
- File Explorer, its copy dialogs, Properties and Open with (Files); the desktop's icons.
- Settings and Control Panel (Settings), Task Manager (Tasks), Device Manager, Disk Management,
  Event Viewer, Task Scheduler, environment variables and Registry Editor (Manage).
- Terminal and console windows (Terminal), Photos, Windows Media Player and Films & TV (Player).
- Notepad, Paint, Calculator, WordPad, Character Map, Sound Recorder, Clock, Magnifier, the
  On-Screen Keyboard, Sticky Notes, Snipping Tool and screen recording, the color picker,
  printing and scanning.
- What Windows 7 and XP had: Aero glass, desktop gadgets, Aero Peek, Shake and Flip 3D, jump
  lists, screen savers, sound schemes, mouse pointer schemes, Solitaire, FreeCell, Spider,
  Minesweeper, Hearts and Pinball.
- Optional: fan control, RGB lighting, settings for some mice and keyboards, and a local
  language model that helps with questions about the PC.

`docs/roadmap-legacy.md` says what is done and what is left; `docs/settings-coverage.md` says
where each of Windows' settings is.

## Build and install

CrowShell needs Windows 11 x64 and the Rust toolchain pinned in `rust-toolchain.toml`
(`stable-x86_64-pc-windows-msvc`) with the Visual Studio 2022 Build Tools for the linker.

```powershell
cargo build --release          # programs land in target\release
.\scripts\install.ps1          # build, install for this user, start at sign-in
.\scripts\install.ps1 -NoBuild # install what is already built
.\scripts\install.ps1 -Uninstall
```

The installer copies the programs to `%LOCALAPPDATA%\Programs\CrowShell`, adds a sign-in
entry and Start menu shortcuts for the current user, and touches no other user's settings.
To try the dock without installing, run `.\target\release\crowshell.exe`; right-click the
clock and choose Quit to leave it.

For developers: `AGENTS.md` describes the code and the rules it follows, and `docs/` holds the
specification and the decisions behind it.

## License

CrowShell is licensed under [CC BY-NC-SA 4.0](LICENSE) (Creative Commons Attribution-NonCommercial-ShareAlike 4.0).
