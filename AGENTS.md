# AGENTS.md: CrowShell

Native Rust replacement desktop environment for Windows 11 x64. The source of truth is
[docs/spec/CrowShell-Specification-v0.1.md](docs/spec/CrowShell-Specification-v0.1.md); open questions
and corrections are in [docs/spec/spec-review-v0.1.md](docs/spec/spec-review-v0.1.md). Decisions
are recorded in [docs/adr/](docs/adr/).

## Build and test

```powershell
cargo build                     # debug
cargo build --release           # LTO, PDBs next to binaries
cargo clippy --all-targets      # must be warning-free
cargo fmt --check
cargo test
.\target\release\crowshell-spike.exe                       # interactive spike
.\target\release\crowshell-spike.exe --measure hardware    # prints memory JSON after 3 s
.\target\release\crowshell.exe                             # the dock, in place of the stock taskbar
.\target\release\crowshell.exe --keep-taskbar              # the dock above the stock taskbar
.\target\release\crowshell.exe --restore-taskbar           # put the stock taskbar back after a crash
.\target\release\crowshell.exe --supervise                 # run the dock, start it again after a crash (what sign-in runs)
.\target\release\crowshell.exe --snapshot dock.png         # render the dock to a PNG, no display needed
.\target\release\crowshell.exe --snapshot-launcher l.png dis  # the launcher, optionally with a query
.\target\release\crowshell-terminal.exe --snapshot t.png cmd /k crowfetch  # the terminal after a command ran
.\target\release\crowshell-manage.exe devices             # Manage, on one of its tools
.\target\release\crowfetch.exe                             # system summary in the current console
cargo test -p crow-win32 -- --ignored                      # machine-dependent checks; quit the dock first (the tray host test disturbs it)
```

The dock runs in place of the stock taskbar (compatibility mode, ADR-0003): it sets the
taskbar to auto-hide and hides it, saving the original state to
`%LOCALAPPDATA%\CrowShell\stock-taskbar-state` first, and restores it on exit, on Ctrl+C in
the launching terminal, on Ctrl+Alt+Shift+R (while Explorer runs), or at the next start after a crash. It reserves
its own band through the appbar API. To quit it, right-click the clock, then
click "Quit". Set `CROWSHELL_DEBUG=1` to trace frames and icon loading to stderr, and
`CROWSHELL_SNAPSHOT_DPI=144` to render a snapshot at 150 %. **Never take focus from the user during checks**: run app windows with
`CROWSHELL_TEST_MONITOR=secondary` (opens on the non-primary display without activation),
close them with a posted `WM_CLOSE`, and do not restart the dock while the user is in a
fullscreen app (restarting shows the stock taskbar for a moment). **Review UI changes with a
snapshot**: it uses the same `Canvas` drawing as the live window, and works when the display
is off (DWM stops composing then, so screen captures and `PrintWindow` show stale content).

Toolchain is pinned to `stable-x86_64-pc-windows-msvc` in `rust-toolchain.toml`. Needs the MSVC
Build Tools (VS 2022) for `link.exe`. The `windows` crate is pinned to an exact version in the
workspace `Cargo.toml`; bump it deliberately and in its own change.

## Module map

| Path | What it is |
|---|---|
| `crates/win32` (`crow-win32`) | Safe, reviewed wrappers: owned windows and wndproc, message loop, DPI, documented DWM attributes, WinEvent hooks, top-level window eligibility, process queries (Efficiency mode, `procs::performance` commit/cache/pools, window `is_hung`), appbars, icons, monitors, wallpaper, clock and date formatting, app names, COM apartment, console, services (read-only), startup entries, system info (`sysinfo`), installed programs, NVIDIA sensors (`nvidia`, NVML), audio devices and sessions (`sound`), network adapters (`adapters`), power plans (`power`), theme and wallpaper (`personalize`, `wallpaper::set_all`), the Windows key hook (`winkey`: lone Win, Win+E/I/A/N/X/V/Tab/./;/S/R, Win+D show desktop, Win+M minimize all, Win+1…9/0 the dock's apps, Win+arrows snap windows when Explorer is not running (`snap.rs`), Ctrl+Shift+Esc, Alt+Tab, Print Screen, media keys), tray host (`trayhost`, ADR-0004; on unless `dock.tray_host = false`), clipboard history listener and reader (`clipboard::listen`, `read`), synthesized paste (`input`), screen capture (`capture`, GDI), visible window bounds (`dwm::frame_bounds`), fast folder listing (`files::DirReader`), pseudoconsoles (`pty`, ConPTY), shell file operations (`files::perform`, IFileOperation) and file clipboard (`clipboard::set_files`, `get_files`), file drag and drop (`dragdrop`: IDropTarget, SHDoDragDrop; OLE apartment `com::init_ole`), Windows Search index queries (`index`, OLE DB), display modes, main display and HDR (`display`), mouse and keyboard preferences (`inputprefs`, SystemParametersInfo), the Recycle Bin (`recycle`: list, restore and delete by the items' shell verbs, empty), Bluetooth (`bluetooth`: radio, paired devices, unpair; WinRT, blocking, worker threads only), default apps (`defaults`: AssocQueryString, SHOpenWithDialog), the shell context menu (`shellmenu`: commands read from IContextMenu without showing it, invoked by id), Windows Update state (`updates`: IUpdateSession search and history, read only), time zones (`timezone`: list, current, set with SeTimeZonePrivilege), accessibility preferences (`access`, SystemParametersInfo), live Aero-glass (`glass`: a pane of DWM's host backdrop blur kept below a layered window), Wi-Fi (`wifi`: WlanAPI networks, scan, connect with a saved or new profile, disconnect, forget; the Wi-Fi radio via Windows.Devices.Radios; blocking, worker threads only), the windows wallpaper apps look for (`desktop_host`), Explorer's icon places (`desktop_icons`, read only), the desktop's shell menu (`shellmenu::background`), notifications (`notify`: list, remove, clear through the user notification listener; worker threads only), photo details (`photo`), Night light through the gamma ramps (`nightlight`), printers (`printers`), accounts (`account`, read only), connected HID and USB devices (`hid`, read only), RGB lights that follow the HID LampArray standard (`lamparray`: the only HID writes anywhere), named events and wake-ups for waiting threads (`signal`: resume from sleep, HID devices coming and going, registry keys), system parameter changes that never wait for other apps (`sysparam`), devices (`devices`: CfgMgr32 list, details, problems in words, on/off, uninstall), event logs (`events`: wevtapi, read only), scheduled tasks (`tasksched`: Task Scheduler 2.0), physical disks, partitions and their health (`disks`), environment variables (`environment`; `announce` waits, worker threads only), the registry for people (`registry`), administrator rights (`elevation`), hardware information for Tasks' sensors (`hw`: performance counters by path, NVML in full and the graphics kernel's figures, processor topology, SMBIOS, drive temperature/NVMe health/SMART, sensors HWiNFO, Afterburner, Core Temp and AIDA64 share, WMI queries, interface counters, ping, connections per process, USB speeds, EDID, TPM and Secure Boot, per-process facts; blocking, worker threads only). **The only crate besides `crow-render` that may contain `unsafe`.** |
| `crates/render` (`crow-render`) | Direct2D/DirectWrite `Surface` per HWND, device-loss handling, hardware or software backend; `LayeredSurface` for shaped translucent shell surfaces (`UpdateLayeredWindow`), `LayeredParts` for one as big as the desktop (only what changed is drawn); offscreen PNG snapshots; text styles and measuring, gradients, shadows, WIC images. |
| `crates/config` (`crow-config`) | User settings in `%LOCALAPPDATA%\CrowShell\settings.ini` (key = value, unknown lines kept, bad values fall back), atomic save, the `CrowShell.SettingsChanged` message name. |
| `crates/theme` (`crow-theme`) | Visual tokens (Lucent): colors, fonts; `window` tokens for app windows over Mica. |
| `crates/ui` (`crow-ui`) | Shared widgets: the glass context menu (its own window, posted messages; above a point or at the cursor) and `table` (sortable, searchable table with a detail pane, drawn in its owner; Tasks and Settings), `glass` (the user's Aero-glass setting: `dress(win)` gives an app window its backdrop, `changed()` is the message to do it again), `caption` (an app's own title bar). |
| `crates/lighting` (`crow-lighting`) | The PC's RGB lights: what is connected and how each is controlled (`backend/`: HID LampArray, OpenRGB's SDK server, GoXLR Utility, Razer Chroma, SteelSeries GG; `others.rs`: devices that can't be controlled, and why), effects (`effect.rs`), settings in `%LOCALAPPDATA%\CrowShell\lighting.ini` (`config.rs`), and the worker process (`worker.rs`, `crowshell-settings --lighting`; to be started at sign-in when `worker::wanted()`), idle unless an effect moves that the device can't show itself. No SMBus, I2C, drivers or flash writes. `#![forbid(unsafe_code)]`. |
| `crates/tasklist` (`crow-tasklist`) | The set of taskbar-eligible windows, kept current from WinEvents. Safe Rust only. |
| `apps/shell` (`crowshell-shell`, binary `crowshell`) | The persistent shell process. Now: the floating dock styled after Lucent (start tile, apps grouped per executable with running dots, calendar and clock cards, tooltips, wallpaper glass), a layered appbar that replaces the stock taskbar (compatibility mode); panels: system monitor, quick settings (`quick_panel.rs`, Win+A), calendar and notifications (`calendar_panel.rs`, `notes.rs`, Win+N; a badge on the date card counts the unread), background apps; the Alt+Tab switcher (`switcher.rs`); Task View (`taskview.rs`, Win+Tab: live thumbnails, filter, close); the screenshot tool (`snip.rs`, Win+Shift+S and Print Screen: region, window or screen to the clipboard and Pictures\Screenshots); the emoji picker (`emoji_panel.rs`, `emoji_data.rs`, Win+. and Win+;: color emoji, categories, search, recents, typed into the previous window); clipboard history (`clip_panel.rs`, `clip_history.rs`, Win+V: text and pictures in memory, pinned text saved, private copies skipped); docks on other monitors (`mirror.rs`); Night light (fades, its own hours; `night.*` settings); without Explorer (the dock notices when it goes or comes back: `on_shell_changed`; Win+X "Bring Windows' desktop back", and quitting the dock, start it again): the desktop, startup apps that are not turned off (within 5 minutes of the sign-in), notification banners (`banner.rs`; `dock.banners = true` forces them) and snapping by dragging to an edge (`drag_snap.rs`). The launcher (`src/launcher.rs`) is a second window behind the Start tile: installed apps from the shell's Applications folder, loaded on a worker thread, fuzzy search (`src/search.rs`), Settings pages, and files and folders (`src/file_search.rs`: the Windows Search index when its service runs, otherwise an in-memory name list of the user's folders built at the first file query; Ctrl+Enter opens the folder); a sum shows its answer as the first tile, `src/calc.rs`). Visual tokens in `src/theme.rs`. `#![forbid(unsafe_code)]`. |
| `apps/settings` (`crowshell-settings`) | Settings: System (`system.rs`: Windows, device, CPU, memory, GPUs, board, displays, drives, Copy specs), Display (`display_page.rs`: arrangement, resolution, refresh rate, orientation, main display, HDR; every mode change counts down 15 s and reverts unless kept; scale read only), Apps (`apps_page.rs`: installed programs, two-step Uninstall), Default apps (`defaults_page.rs`: app per link type and file type with icons; Change opens Windows' own chooser on a thread), Sound (`sound_page.rs`: devices and app mixer with sliders and mute), Mouse & keyboard (`input_page.rs`: primary button, pointer speed, enhance pointer precision, wheel lines, scroll inactive windows, double-click speed, key repeat; sliders apply on release), Bluetooth & devices (`bluetooth_page.rs`: radio on/off, paired devices with connection state, two-click Remove, Add device via Windows' pairing; WinRT on a worker), Wi-Fi (`wifi_page.rs`: radio, networks in range with signal and security, Connect with the password typed in the page, Disconnect, two-click Forget, Refresh scans; enterprise networks open Windows' flyout; on a worker), Network (`network_page.rs`: adapters and addresses), Power (`power_page.rs`: plans, timeouts, power actions), Storage (`storage_page.rs`: drives with usage, two-click cleanup of temp files older than a day and crash dumps on a worker, Recycle Bin and Downloads sizes), Personalization (`personal_page.rs`: modes, transparency, accent, wallpaper grid), Lighting (`lighting_page.rs`, `lighting_pictures.rs`: RGB lights of all devices or one at a time: effect, color, brightness, speed; devices that can't be controlled with the reason; saves and tells the lighting worker; `--lighting-devices` prints what is found), Accessibility (`access_page.rs`: Sticky/Filter/Toggle keys and their shortcuts, animations, access-key underlines, notification duration), Date & time (`time_page.rs`: time zone from Windows' list, automatic daylight saving), Windows Update (`update_page.rs`: pending updates and history via the Update Agent on a worker; installing opens Windows Update), Dock (start at sign-in: this user's Run entry for `crowshell.exe --supervise`; display, replace taskbar, tooltips, previews, PC info; applied to the running dock live), Night light, Printers and Account (`lists.rs`) and Fonts (`fonts_page.rs`: each family in itself, search) on the shared page trait (`page.rs`: use it for new pages), shortcuts to Windows settings pages, About. `--snapshot`. `#![forbid(unsafe_code)]`. |
| `apps/files` (`crowshell-files`) | Files: File Explorer replacement (standalone). Sidebar (known folders, drives with free space), back/forward/up, breadcrumb (click, Ctrl+L, Alt+D or F4 to edit, copy or paste the path; `pathbar.rs`), filter, sortable details list with shell icons and type names, natural name order, grid with thumbnails, context menu, folder watcher, tabs, multi-select (Ctrl/Shift+click, Ctrl+A), cut/copy/paste of files in Explorer's clipboard format, F2 rename in place, Ctrl+Z undo, copy/move/recycle/delete on a worker with the shell's own progress and conflict windows (`fileops.rs`), drag and drop in and out (drops onto the folder, folder rows and sidebar places; drags out on a thread of their own), Recycle Bin view (date deleted, original location; Restore, Delete permanently, Restore all, Empty; drop onto it to recycle), Extract all / Compress to ZIP (Windows' tar.exe on the worker), Recent view (Windows' Recent shortcuts resolved to the real files; Open file location, Remove from Recent), subfolder search (Enter in the filter; `deep.rs`, streamed from a worker, location relative to the folder), More options (the shell's full context menu incl. app extensions, read and run on workers), sidebar pins (`pins.rs`, saved; the sidebar scrolls), desktop mode (`--desktop`, `desktop.rs`: the icons where Explorer has them, on any display (`desk.rs`: taken over with `--remember-desktop`, kept in `desktop-icons`), drag to rearrange, box selection, names changed in a box under the icon (`rename.rs`), sizes with Ctrl+wheel, and Windows' own desktop menu with what apps added (`desk_menu.rs`). Without Explorer: each display's wallpaper at the bottom, `crow_win32::desktop_host` (`Progman`/`WorkerW`, where Wallpaper Engine draws) above it, the icons as a layered window on top. Started and closed by the dock when Explorer is not the shell, or `dock.desktop` is on; measured off the screen with `CROWSHELL_MEASURE_DESKTOP=300`, `measure.rs`), preview pane (`preview.rs`: thumbnail, details, image size, text head, folder contents); Disk usage switch in the sidebar (off at start): parallel scan, folder list and treemap (`analyze.rs`, `analyze_view.rs`). `--snapshot`. `#![forbid(unsafe_code)]`. |
| `apps/tasks` (`crowshell-tasks`) | Tasks: Task Manager replacement (standalone), laid out as Windows 11's: search box in its own title bar, navigation rail (hamburger), page title and command bar (`chrome.rs`). Processes (Apps / Background / Windows processes, expandable groups, totals above load-shaded CPU/Memory/Disk/GPU columns, Not responding and Efficiency mode status, publisher; `list.rs`, `view.rs`), Performance (device list with thumbnails; CPU with speed and per-logical-processor grid, memory composition, disk active time, network, GPU with NVML sensors; Copy; `perf_page.rs`; the detail grid and the clocks view `perf_details.rs`), Sensors (`sensors/`: some 300 sensors by device with now, lowest, highest, average, a minute of history; search, CSV, log; read on two workers, `fast.rs` every tick and `slow.rs`; what needs a kernel driver says so instead of a number; the Latency and speed tab, `latency.rs`: caches, memory, between cores, timers, a drive, on Run only), App history (CPU time and disk totals since start; Windows' SRUM database is not read), Startup apps, Users (by account), Details (PID, user, threads, handles, description, tree; right-click the header for 22 more columns, `columns.rs`, `tasks.details_columns`), Services (`sysviews.rs`), Settings (start page, update speed: `tasks.*`; `settings_page.rs`). Detail pane (priority, file location, End process tree; loaded libraries and connections, `pane_tabs.rs`), row context menu (crow-ui glass menu), Efficiency mode, Run new task flyout (Ctrl+Enter as administrator), two-step End task. Samples at the chosen speed only while visible (a sensor log the user starts goes on). `--snapshot` (`CROWSHELL_SNAPSHOT_MODE`, `_DEVICE`, `_NAV`, `_EXPAND`, `_TREE`, `_RUN`, `_COLUMNS`, `_PANE`, `_SENSOR`, `_SCROLL`, `_QUERY`). `#![forbid(unsafe_code)]`. |
| `apps/manage` (`crowshell-manage`) | Manage: Windows' MMC consoles in one window (`main.rs`: sidebar, `Tool` trait, own title bar, `--snapshot out.png [tool]`, a tool by name on the command line; window class `CrowShell.Manage`). Devices (`devices.rs`: by class, problems first and in words, driver and ids, turn off/on, uninstall, scan; read again on `WM_DEVICECHANGE`), Events (`events.rs`: the last two weeks' crashes, hangs, blue screens and sudden shutdowns by day, then System, Application, Security and Setup by level, time, source and text), Scheduled tasks (`schedule.rs`: folders, triggers and results in words, run, end, turn off/on, delete), Disks (`disks.rs`: partitions to scale, health, temperature and NVMe log, rename, change letter; no formatting), Environment (`environment.rs`: yours and the PC's, Path as a list with missing folders marked, Undo), Registry (`registry.rs`: lazy tree, address bar, values edited in place, streamed search, .reg export; a key is exported to `%LOCALAPPDATA%\CrowShell\registry` before it is deleted). `kit.rs` is what they share: buttons, text fields, detail pane, tree, "click again" (`Armed`), workers; drawing notes where things are (`Ui::hit`), and clicks look there. Changes take a second click; what needs administrator rights says so and offers to open Manage elevated. `#![forbid(unsafe_code)]`. |
| `apps/terminal` (`crowshell-terminal`) | Terminal: PowerShell, Windows PowerShell, Command Prompt, Git Bash and WSL distributions in tabs over ConPTY; own VT parser and grid (`vt.rs`: SGR 16/256/24-bit, scroll regions, alternate screen, scrollback), selection, copy and paste, text size. Adds its folder to the shells' PATH. `--snapshot out.png [command]`. `#![forbid(unsafe_code)]`. |
| `apps/photos` (`crowshell-photos`) | Photos: picture viewer (standalone). WIC decoding on a worker, scaled to the display, with EXIF orientation, color profiles to sRGB and animated GIFs (`crow-render` `photo.rs`); zoom at the pointer with gliding motion (`view.rs`), pan, filmstrip, info card (`crow-win32` `photo.rs`), rotate (view only), fullscreen, slideshow, delete to the Recycle Bin, copy, set as wallpaper. The neighbours are decoded ahead; a new wish replaces queued work (`loader.rs`). Files opens it with "View in Photos" and Space (quick look). `--snapshot`. `#![forbid(unsafe_code)]`. |
| `apps/fetch` (`crowfetch`) | Console tool: this PC at a glance (OS, host, uptime, programs, shell, terminal, theme, displays, CPU, GPU, memory and disk bars, local IP) beside a half-block crow in the accent gradient. `--no-logo`, `--plain`, `NO_COLOR`. `#![forbid(unsafe_code)]`. |
| `apps/spike` (`crowshell-spike`) | M0 spike: glass window with an event-driven list of open windows; `--measure` mode. `#![forbid(unsafe_code)]`. |
| `docs/` | Spec, review, ADRs, measurements. |

Add crates only when a second consumer needs a boundary (review R2). Planned next: `ui`
(retained layer, after the UI bake-off ADR), `sysmon` (not `telemetry`; spec §12 forbids telemetry by
default), `ipc`, `config`.

## Hard rules (from spec §1, §12, §15)

- **No web runtime of any kind** in first-party code: no WebView2, Tauri, Electron, HTML/CSS, JS.
- **Never change shell, Winlogon, IFEO, policy, services or default-app configuration on the
  development machine.** Shell takeover work happens only in a disposable VM with snapshots.
  Unit tests never modify OS state.
- No DLL injection, no binary patching, no kernel drivers, no bypassing signing or UAC, no
  undocumented composition APIs (`SetWindowCompositionAttribute`) outside a feature flag that
  is off by default.
- Do not invent Win32 APIs or guess internal offsets. Cite the Microsoft Learn page for any
  new API in the PR. Check signatures in the pinned `windows` crate source, not from memory.
- Never mark an unsupported case as done. Report PARTIAL with the exact exception.
- No process-killing loops to hide stock UI.
- **The user's PC runs without Explorer** (`dock.without_explorer = true`: the dock closes it once
  after it starts). Never start it as the shell; only the dock's "Bring Windows' desktop back" and
  Quit do. Without it `ms-settings:` links and UWP activation do not work: do not add any.
- **No attribution lines** (Co-Authored-By, "Generated with") in commits or pull requests.
- **Never start Explorer** unless the user asked for Windows' desktop (`shell::start_explorer`).
  Open everything with `crow_win32::shell` (`open`, `run`, `open_app`): when Explorer is not the
  shell it sends folders, and whatever else would start Explorer, to Files.

## Code rules

- `unsafe` only in `crow-win32` and `crow-render`. Every block has a `// SAFETY:` comment
  (`clippy::undocumented_unsafe_blocks` is on). Apps use `#![forbid(unsafe_code)]`.
- Handles live in RAII types. Window-thread objects are `!Send`.
- **Window handlers are not re-entrant.** A message caused synchronously by the handler itself
  goes to `DefWindowProcW`. Read state at paint time; close windows with `Win::close()`
  (posted `WM_CLOSE`), never a synchronous `DestroyWindow`.
- **Every `WM_PAINT` path must call `Win::paint`** (BeginPaint/EndPaint), or the window
  repaints forever.
- No timers or polling for UI state. Use WinEvents, change notifications and invalidation.
  One-shot timers are allowed for bounded work and must be killed. Standing exceptions: the
  dock clock (a one-shot timer re-armed at each minute boundary), the dock's PC info card
  (every 2 s, only while `dock.pc_info` is on; the user asked for it), and Tasks, which samples
  once a second only while its window is visible (on-demand tool, spec §2), and the supervisor,
  which asks the dock every 10 s whether it still answers (`CrowShell.Ping`) and starts it again
  when it is stuck.
- **Never wait on other apps from a UI thread**: no `SendMessage` to them, no `HWND_BROADCAST`
  that waits, no `SPIF_SENDCHANGE` (use `sysparam`). One suspended app froze the dock for good.
- No modal loops inside a handler (`TrackPopupMenu`, `DoDragDrop`, `MessageBox`): nested
  messages fall through to `DefWindowProcW`, which swallows posted notifications such as the
  WinEvent queue's, and the queue then stalls. Menus need a non-modal design first.
- WinEvent hook ranges stay narrow; never include `EVENT_OBJECT_LOCATIONCHANGE` (0x800B)
  unless that is the event you need.
- Distinguish "access denied" or "unavailable" from zero or absent in anything shown to users.
- `panic = "abort"` everywhere: panics in callbacks abort anyway, so they abort uniformly.

## Performance evidence

Performance-sensitive changes include numbers: machine, build, driver, mode, runs, median and
range. Record them in `docs/measurements/`. Reference machine: Ryzen 7 9800X3D, RTX 4090,
Windows 11 Pro 25H2 build 26200.
