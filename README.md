# CrowShell

Windows UI sucks. It has always sucked, and it has gotten worse with each new version of Windows. It finally got me to look at it and say "Fine, I will do it myself", so here we are.

I make this for my own machines. I also plan to make a custom Windows ISO that strips out the original Windows UI and puts this shell in its place. **Coming soon.**

![My desktop with CrowShell](assets/screenshots/desktop.webp)

CrowShell replaces the taskbar, Start menu, desktop, File Explorer, Settings, Control Panel, Task Manager and pretty much every other program that comes with Windows 11. Explorer doesn't even have to be running. Everything is written from scratch in Rust and looks like it belongs together.

**Jump to:** [How fast it is](#how-fast-it-is) · [What it brings back](#what-it-brings-back) · [What's new](#whats-new) · [Everything that gets replaced](#everything-that-gets-replaced) · [Shortcuts](#shortcuts) · [Install](#install) · [What doesn't work yet](#what-doesnt-work-yet)

![Files and Photos open on my desktop](assets/screenshots/windows.webp)

## How fast it is

Half of Windows 11 is web pages pretending to be programs. There is none of that here. No Electron, no WebView, no HTML, no JavaScript. Every window is drawn straight with Direct2D.

| | RAM | Opens in |
|---|---|---|
| Dock (taskbar, Start menu, every panel) | 13 MB | 33 ms |
| Desktop with wallpaper and icons | 5 MB | 63 ms |
| Files, in a folder with 10,000 files | 12 MB | 51 ms |
| Settings | 5 MB | 29 ms |
| Tasks | 11 MB | 50 ms |
| Terminal | 5 MB | 38 ms |
| Notepad | 8 MB | 26 ms |
| Calculator | 6 MB | 28 ms |
| Player | 6 MB | 30 ms |
| Sticky Notes | 4 MB | |

- Copying is faster too. On an SSD, Files copies 5,000 small files in under a second, where Windows takes almost 20.
- The whole shell takes about 20 MB of RAM while you use your PC. The first version of the dock alone took 54 MB.
- When you aren't touching it, the dock uses about 0.05 seconds of CPU time per minute.
- The full install is 27 programs in 45 MB.
- It draws saved pictures of your wallpaper and icons first and loads everything else after, so there is something on the screen right away instead of a blank desktop.
- Nothing phones home. No ads, no account, no telemetry, no "recommended" anything.

Measured on a Ryzen 7 9800X3D with Windows 11 25H2.

## What it brings back

All the good stuff from XP and 7 that Microsoft threw away.

### Desktop gadgets

Clocks, calendars, notes, CPU/GPU/RAM/disk/network meters, a music player, visualizers, slide show, volume mixer and the picture puzzle. Put one on the desktop, fill the whole screen or line them up in a sidebar like in Windows 7.

There are 14 clocks, 7 visualizers and 11 PC meters that come in 7 styles. If you ever used Rainmeter, the 8 themes give you a finished desktop in one click, and you can save and share your own.

Some of the themes on my own wallpapers:

| | |
|---|---|
| ![Neon theme](assets/screenshots/gadgets-neon.webp) | ![Studio theme](assets/screenshots/gadgets-studio.webp) |
| **Neon** | **Studio** |
| ![Aurora theme](assets/screenshots/gadgets-aurora.webp) | ![Mono theme](assets/screenshots/gadgets-mono.webp) |
| **Aurora** | **Mono** |
| ![Retro 7 theme](assets/screenshots/gadgets-retro.webp) | ![Choosing a theme](assets/screenshots/gadgets-themes.webp) |
| **Retro 7**, like it was in 2009 | Pick one, click once |

### Sticky Notes

The Windows 7 ones: paper on your desktop, no account and no sign in. Bold, lists, checkboxes, colors, reminders and a search through all of them. Deleted notes can be brought back for 30 days.

![Sticky Notes](assets/screenshots/notes.webp)

### Aero glass

Real see-through glass on the dock, the panels and every window. Choose clear, blurry or frosted, then set the color and strength. It's off by default.

Also back:

- **Aero Peek**: hold the pointer over a window in the dock to see only that one.
- **Aero Shake**: grab a window and shake it to minimize all the others.
- **Flip 3D**: windows in a stack you scroll through.

![Aero glass settings](assets/screenshots/settings-glass.webp)

### The classic Start menu

Pinned and recent programs on the left, your folders on the right, All Programs and a search box at the bottom. It's a switch in Settings, off by default.

<img src="assets/screenshots/classic-start.webp" alt="The classic Start menu" width="420">

### Themes and screen savers

Luna, Royale Noir, Aero and more. One click changes the wallpaper, colors, sounds and mouse pointers together. Screen savers are back too: Aurora, Bubbles, Ribbons, Pipes, Starfield, 3D Text, Mystify and Photos. They run on the graphics card and go to sleep with the display.

| | |
|---|---|
| ![Themes](assets/screenshots/settings-themes.webp) | ![Screen savers](assets/screenshots/settings-saver.webp) |
| ![Pipes](assets/screenshots/saver-pipes.webp) | ![Ribbons](assets/screenshots/saver-ribbons.webp) |
| ![Mystify](assets/screenshots/saver-mystify.webp) | ![Aurora](assets/screenshots/saver-aurora.webp) |

### The games

Solitaire, FreeCell, Spider, Minesweeper and Hearts. No ads and no subscription for solitaire.

| | |
|---|---|
| ![Solitaire](assets/screenshots/game-solitaire.webp) | ![FreeCell](assets/screenshots/game-freecell.webp) |
| ![Hearts](assets/screenshots/game-hearts.webp) | ![Minesweeper](assets/screenshots/game-minesweeper.webp) |

### A proper media player

Albums, playlists, films with subtitles, a ten-band equalizer, no gaps between songs, a mini player and visualizations that go fullscreen.

![Player with a visualization](assets/screenshots/player-now.webp)

### Everything else that came back

- Window names next to the icons, one button per window
- Taskbar on any edge of the screen, in three sizes, and it can hide itself
- Quick Launch and folders as menus on the bar
- Jump lists
- Seconds on the clock, clocks for other cities, week numbers
- Sound schemes and a startup sound
- Mouse pointer schemes
- A color mixer for your windows
- Devices and Printers
- Experience Index
- WordPad, as Write
- All the old Folder Options: Send to, New, columns, group by, seven views

## What's new

Things Windows never had, or makes you install ten programs for.

### The dock

Starts as a small floating bar. Everything on it can be switched on, off or moved:

- Download and upload speed
- CPU, RAM, GPU, VRAM and temperatures
- Battery of your mouse, keyboard and headset
- What song is playing, with buttons
- A focus timer, Caps Lock and Num Lock, uptime
- App names next to the icons

It can float or fill the whole edge, sit on any side of the screen and show up on every monitor.

![The dock with app names](assets/screenshots/dock-names.webp)

![Launcher, quick settings, emoji, Run, notifications and calendar](assets/screenshots/panels.webp)

The launcher finds apps, files and settings as you type, and does math in the search box.

### Fans

Set your fans from Settings. Make groups, name them ("Front Intake"), then pick a fixed speed or draw a curve. If something gets too hot they go to full speed, and if a temperature can't be read your PC takes them back.

Graphics card fans work on NVIDIA. Motherboard fans work on Gigabyte boards without installing anything, and on others if you have PawnIO or LibreHardwareMonitor.

![My fans](assets/screenshots/settings-fans.webp)

### RGB, mouse and keyboard

All your lights in one place instead of five programs that fight each other. Mice and keyboards from Logitech, MCHOSE and AJAZZ get their own pages, with things like actuation, rapid trigger, DPI and what each key does.

| | |
|---|---|
| ![Keyboard settings](assets/screenshots/settings-keyboard.webp) | ![Lighting](assets/screenshots/settings-lighting.webp) |

### Power plan maker

Every power setting Windows has, including the ones it hides, with an explanation of what each does. Make your own plans, compare two of them and have them switch by themselves when something goes fullscreen, when an app runs or at certain hours.

![Power plan maker](assets/screenshots/settings-plans.webp)

### PC helper

A local AI that helps with problems on your PC. It looks at your hardware and tells you which model to get, or it connects to one that runs on another PC in your house. Nothing leaves your network. It can only look; anything it wants to change is a button you have to press. Off by default.

![The model it picked for my PC](assets/screenshots/settings-agents.webp)

### Color picker

Win+Shift+C, click anywhere and the color is copied. The editor shows it in every format you could want.

![The color editor](assets/screenshots/colors.webp)

### Video

Plays what VLC plays, through FFmpeg: MKV, MP4, AVI, TS and the rest, H.264, HEVC, AV1 and VP9 decoded by the graphics card, HDR toned down for an ordinary screen. Subtitles from the film or a file next to it, sound and subtitle delays, speed without the chipmunk voice, a picture over the seek bar, the rest of the folder as a playlist, and it remembers where you stopped. VLC's keys work.

Also in there: volume up to 200 %, frame by frame, A-B loop, crop, zoom, aspect ratio, rotate, deinterlacing, picture and sound adjustments with an equalizer, network streams, snapshots and everything about the file with Ctrl+I. Paused, it uses next to nothing.

### USB screens

Those little screens that go in your case, like Thermalright's Trofeo Vision bar, without Thermalright's app. Put the clock, CPU, GPU, memory and other gadgets on it, drag them around and resize them in Settings with a live preview, and put a picture, a GIF or a video behind them. It turns on with your PC, keeps showing while it's locked, and can even start before you sign in.

It speaks all five ways Thermalright's screens talk over USB, but I've only had my own 9.16" bar to try it on. Screens that show up as a disk are left alone on purpose.

![My Trofeo Vision bar under the graphics card, showing gadgets over a picture](assets/screenshots/usb-screen-photo.webp)

![USB screens in Settings](assets/screenshots/settings-usb-screens.webp)

### And more

- **Sensors**: more than 300 of them in Tasks, with a minute of history
- **Disk usage** in Files: see what's eating your drive
- **Terminal** with tabs, panes, a command palette and one that slides down from the top
- **Snap layouts**, window groups, and virtual desktops
- **Screenshots** with an editor, copying text out of pictures, and screen recording
- **Storage cleanup** with separate buttons for the Temp folder and the graphics driver cache
- **Crowfetch**, because of course

## Everything that gets replaced

| Windows | CrowShell |
|---|---|
| Taskbar, Start, tray, Alt+Tab, Task View, quick settings, notifications, emoji, clipboard history | **Dock** |
| File Explorer, the desktop, copy windows, Properties, ZIP, phones | **Files** |
| Settings and Control Panel | **Settings** (65 pages) |
| Task Manager, Resource Monitor, Services | **Tasks** |
| Device Manager, Disk Management, Event Viewer, Task Scheduler, Registry Editor | **Manage** |
| Windows Terminal, the console | **Terminal** |
| Photos | **Photos** |
| Windows Media Player | **Player** |
| Films & TV, VLC | **Video** |
| Snipping Tool, Game Bar recording | **Snip** |
| Notepad, WordPad, Paint, Calculator, Clock, Sound Recorder | **Notepad, Write, Paint, Calculator, Clock, Recorder** |
| Sticky Notes | **Sticky Notes** |
| Magnifier, On-Screen Keyboard, Character Map | **Magnifier, Keyboard, Character map** |
| Print and scan windows | **Print, Scan** |
| PowerToys Color Picker | **Colors** |
| Thermalright's TRCC for its USB screens | **Settings › USB screens** |

<table>
<tr>
<td width="50%"><img src="assets/screenshots/files.webp" alt="Files with the preview pane"><br><b>Files.</b> Tabs, preview, search in subfolders, ZIPs and phones as folders, undo for almost everything. Copying shows the speed and time left, and lets you pause.</td>
<td width="50%"><img src="assets/screenshots/tasks.webp" alt="Tasks on its Performance page"><br><b>Tasks.</b> What Task Manager has, plus sensors, network connections, loaded libraries and a process tree.</td>
</tr>
<tr>
<td><img src="assets/screenshots/terminal.webp" alt="Terminal running crowfetch"><br><b>Terminal.</b> PowerShell, Command Prompt, Git Bash and WSL.</td>
<td><img src="assets/screenshots/photos.webp" alt="Editing a picture in Photos"><br><b>Photos.</b> Opens fast, zooms smoothly, crops and fixes colors.</td>
</tr>
<tr>
<td><img src="assets/screenshots/paint.webp" alt="A picture open in Paint"><br><b>Paint.</b> Brushes, shapes, text, crop, undo. No AI buttons.</td>
<td><img src="assets/screenshots/tasks-sensors.webp" alt="Sensors"><br><b>Sensors.</b> Now, lowest, highest, average, and a log to CSV.</td>
</tr>
<tr>
<td><img src="assets/screenshots/manage.webp" alt="Registry in Manage"><br><b>Manage.</b> The old admin consoles in one window. It backs up a registry key before you delete it.</td>
<td><img src="assets/screenshots/charmap.webp" alt="Character map"><br><b>Character map.</b> Search any symbol by its name.</td>
</tr>
</table>

## Shortcuts

Windows' shortcuts keep working. These are the useful ones:

| Keys | What it does |
|---|---|
| Win | Launcher |
| Win+E / I / R | Files / Settings / Run |
| Win+A / N | Quick settings / notifications and calendar |
| Win+V / Win+. | Clipboard history / emoji |
| Win+Z | Snap layouts |
| Win+Tab | Task View |
| Win+Shift+Tab | Flip 3D |
| Win+Ctrl+D, Left, Right, F4 | Virtual desktops |
| Win+Shift+S | Screenshot |
| Win+Alt+R | Record the screen |
| Win+Shift+C | Color picker |
| Win+1 to 0 | Open the apps in the dock |
| Ctrl+Shift+Esc | Tasks |

## Install

Download `CrowShell-<version>.zip` from [Releases](https://github.com/thedarkcr0w/crowshell/releases), unpack it anywhere and double-click `Setup.cmd`. Windows will warn you because the programs aren't signed: "More info", then "Run anyway". Later versions come through Settings › About › Check for updates.

To build it yourself you need Windows 11 x64, [Rust](https://rustup.rs) and the Visual Studio 2022 Build Tools. `get-ffmpeg.ps1` fetches the FFmpeg that Video uses (a fixed build, checked against its SHA-256):

```powershell
.\scripts\get-ffmpeg.ps1
cargo build --release
.\scripts\install.ps1 -NoBuild
```

It installs for your user only and starts when you sign in. To leave the dock, right-click its clock and pick Quit. To remove it all:

```powershell
.\scripts\install.ps1 -Uninstall
```

Just want a look? `.\target\release\crowshell.exe` runs the dock without installing anything.

## What doesn't work yet

I'm still working on this every day, and a lot of it is fresh and barely tested. What's missing right now:

- The sign-in screen, lock screen and UAC prompts are still Windows' own.
- Other programs still show Windows' own Open and Save windows.
- Without Explorer some Store apps won't start.
- Display scale can only be changed in Windows.
- Printing and scanning have never met a real printer or scanner.
- USB screens: only Thermalright's 9.16" bar has been tried. The other models are written from how Thermalright's own app talks to them.
- Video doesn't send HDR to an HDR screen yet, ASS subtitles show without their styling, and surround sound comes out as stereo.
- The custom ISO.

Want to know how it's built? [AGENTS.md](AGENTS.md) explains the code. The pictures are from my own PC, drawn by the programs themselves. I have no music on it, so the songs are made up, and so are the sticky notes.

## License

CrowShell is licensed under [CC BY-NC-SA 4.0](LICENSE) (Creative Commons Attribution-NonCommercial-ShareAlike 4.0). Use it, change it and share it, with credit.

Video uses [FFmpeg](https://ffmpeg.org) 9.1 (commit [6a99270c64](https://github.com/FFmpeg/FFmpeg/tree/6a99270c64)), licensed under the LGPL v3, unmodified, as built by [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds). Its DLLs come in their own folder (`ffmpeg`, with its license and where its source is) and are loaded only when a film is opened.

## Copyright & Attribution

Copyright © 2026 thedarkcr0w. All rights reserved subject to the CC BY-NC-SA 4.0 license.

Any publicly distributed fork, modification, or derivative of CrowShell must provide appropriate credit to the original author.

- Original project: CrowShell
- Original author: thedarkcr0w (Vladimir Čotrić)
- Original repository: https://github.com/thedarkcr0w/crowshell

Attribution must be retained in a reasonable and accessible manner. Commercial use requires prior written permission from the copyright holder.
