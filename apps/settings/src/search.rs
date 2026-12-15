//! Settings' search: what can be found, and where it is.

use crate::*;

/// Title, other words people may type for it, section.
#[rustfmt::skip]
const THINGS: &[(&str, &str, usize)] = &[
    ("Windows version", "build edition winver os", SEC_SYSTEM),
    ("Processor", "cpu cores threads", SEC_SYSTEM),
    ("Installed memory", "ram", SEC_SYSTEM),
    ("Graphics cards", "gpu video vram nvidia amd", SEC_SYSTEM),
    ("PC specs", "specifications hardware copy", SEC_SYSTEM),
    ("Motherboard and BIOS", "mainboard firmware", SEC_SYSTEM),
    ("Rename this PC", "computer name sysdm hostname description", SEC_COMPUTER),
    ("Workgroup or domain", "join network sysdm", SEC_COMPUTER),
    ("Activation", "product key license id genuine slui activate", SEC_COMPUTER),
    ("Visual effects", "performance options animations shadows best look speed", SEC_COMPUTER),
    ("Submenus open after", "menu show delay speed tweak ui faster cascading hover", SEC_COMPUTER),
    ("Processor scheduling", "programs background services priority", SEC_COMPUTER),
    ("Virtual memory", "page file pagefile swap", SEC_COMPUTER),
    ("Boot menu", "msconfig default operating system seconds startup", SEC_COMPUTER),
    ("Blue screen", "crash dump bsod restart minidump", SEC_COMPUTER),
    ("Environment variables", "path temp", SEC_COMPUTER),
    ("User profiles", "users folder size", SEC_COMPUTER),
    ("System report", "msinfo32 information export save file", SEC_COMPUTER),
    ("System Restore", "restore point rstrui protection undo go back", SEC_RECOVERY),
    ("Safe mode", "msconfig safe boot normal start", SEC_RECOVERY),
    ("Advanced startup", "recovery options winre repair usb", SEC_RECOVERY),
    ("UEFI firmware settings", "bios setup", SEC_RECOVERY),
    ("Reset this PC", "reinstall fresh refresh factory wipe", SEC_RECOVERY),
    ("Recovery drive", "usb stick rescue", SEC_RECOVERY),
    ("Memory test", "ram diagnostic mdsched", SEC_RECOVERY),
    ("No internet", "network troubleshoot fix connection connected", SEC_TROUBLE),
    ("No sound", "troubleshoot fix audio", SEC_TROUBLE),
    ("Nothing is printed", "printer doesn't print troubleshoot fix queue spooler stuck", SEC_TROUBLE),
    ("Damaged Windows files", "repair sfc scannow dism restorehealth", SEC_TROUBLE),
    ("Check a drive", "chkdsk scan errors disk", SEC_TROUBLE),
    ("Icon cache", "thumbnails wrong broken", SEC_TROUBLE),
    ("Slow PC", "performance troubleshoot fast speed up faster lag", SEC_TROUBLE),
    ("PC helper", "ai assistant llama local chat help ask agent bot copilot question chatgpt", SEC_AGENTS),
    ("AI model", "llm llama qwen gemma download install language local gpu", SEC_AGENTS),
    ("AI on another PC", "ollama lm studio server network remote address find", SEC_AGENTS),
    ("Rate this PC", "wei winsat score benchmark performance windows experience index", SEC_RATING),
    ("Back up files", "copy save documents history versions sdclt", SEC_BACKUP),
    ("Restore files", "backup old version deleted get back", SEC_BACKUP),
    ("File History", "backup versions", SEC_BACKUP),
    ("Monitors", "displays screens", SEC_DISPLAY),
    ("USB screens", "thermalright trofeo vision bar lcd aida64 sensor panel display usb gadgets case screen", SEC_USBSCREEN),
    ("Gadgets on it", "usb screen strip clock meter cpu gpu order layout trcc", SEC_USBSCREEN),
    ("Turn the picture", "usb screen upside down rotate rotation 180 flip", SEC_USBSCREEN),
    ("Picture height 462, as Thermalright's app", "usb screen flicker wraps cut 480 rows", SEC_USBSCREEN),
    ("Test picture", "usb screen which way up send", SEC_USBSCREEN),
    ("Resolution", "screen size pixels desk", SEC_DISPLAY),
    ("Refresh rate", "hz hertz 60hz 120hz 144hz 165hz 240hz fps", SEC_DISPLAY),
    ("HDR", "high dynamic range auto", SEC_DISPLAY),
    ("Main display", "primary monitor screen", SEC_DISPLAY),
    ("Orientation", "rotate portrait landscape flip screen", SEC_DISPLAY),
    ("Arrange displays", "monitors multiple second extend screens", SEC_DISPLAY),
    ("Scale", "dpi text bigger zoom scaling screen", SEC_DISPLAY),
    ("One scale for all displays", "custom scaling dpi logpixels windows 7 size of text percent", SEC_DISPLAY),
    ("Project", "duplicate mirror extend second screen tv win+p cast wireless", SEC_DISPLAY),
    ("Sharper text", "cleartype blurry", SEC_DISPLAY),
    ("Color profiles", "icc calibrate management", SEC_DISPLAY),
    ("Brightness of the display", "dim monitor ddc contrast backlight darker lighter screen monitor", SEC_DISPLAY),
    ("Calibrate the colors", "gamma contrast red green blue dccw calibration", SEC_DISPLAY),
    ("Identify displays", "which monitor number detect find", SEC_DISPLAY),
    ("About the display", "edid size inches connection nits", SEC_DISPLAY),
    ("When a display is unplugged", "monitor disconnected minimize windows remember location dock undock", SEC_DESKTOP),
    ("Pointer between displays", "cursor corners edges ease movement monitors deadzone", SEC_DESKTOP),
    ("Night light", "blue warm eyes evening mode filter", SEC_NIGHT),
    ("Warmth", "color temperature", SEC_NIGHT),
    ("Uninstall a program", "remove installed apps software add appwiz delete programs", SEC_APPS),
    ("Store apps", "microsoft uwp packages remove", SEC_APPS),
    ("Modify or reset an app", "change repair msi store close end", SEC_APPS),
    ("Turn Windows features on or off", "optional hyper-v sandbox wsl linux telnet smb net framework 3.5 iis .net smb1 optionalfeatures", SEC_FEATURES),
    ("Optional features", "capabilities rsat openssh language pack add tools", SEC_FEATURES),
    ("Game Mode", "games fps xbox", SEC_GAMING),
    ("Graphics card of an app", "gpu preference high performance power saving", SEC_GAMING),
    ("Hardware-accelerated GPU scheduling", "hags graphics", SEC_GAMING),
    ("Game Bar", "xbox dvr recording clips capture background", SEC_GAMING),
    ("Variable refresh rate", "vrr gsync freesync games g-sync", SEC_GAMING),
    ("Auto HDR", "games windowed optimizations", SEC_GAMING),
    ("Older programs", "compatibility mode previous versions run as administrator xp vista windows 7 blurry dpi", SEC_OLD),
    ("Fullscreen optimizations", "borderless games compatibility", SEC_GAMING),
    ("Game recordings", "captures clips 60 fps audio voice mouse", SEC_GAMING),
    ("Video playback", "films enhance hdr stream lower resolution", SEC_GAMING),
    ("Add a startup program", "run sign-in delay", SEC_STARTUP),
    ("Startup apps", "sign-in boot login autostart start by itself programs", SEC_STARTUP),
    ("Default browser", "web http https link chrome firefox edge brave", SEC_DEFAULTS),
    ("Default apps", "file type association open with pdf music photo", SEC_DEFAULTS),
    ("File types", "extension ending open with kind", SEC_DEFAULTS),
    ("Default terminal", "console programs open cmd powershell bat conhost windows", SEC_DEFAULTS),
    ("Terminal colors", "scheme theme dracula solarized campbell console", SEC_TERMINAL),
    ("Terminal font", "text size cascadia ligatures console", SEC_TERMINAL),
    ("Terminal profiles", "shell powershell cmd command prompt git bash wsl start folder", SEC_TERMINAL),
    ("Terminal that slides down", "quake win+` drop down console", SEC_TERMINAL),
    ("Terminal's cursor, bell and pasting", "blink copy on select right click restore tabs scrollback", SEC_TERMINAL),
    ("Open folders in Files", "show in folder explorer other programs", SEC_DEFAULTS),
    ("Volume", "loud mute speakers headphones", SEC_SOUND),
    ("Output device", "speakers headphones audio", SEC_SOUND),
    ("Microphone", "input device recording mic", SEC_SOUND),
    ("Volume mixer", "app volume mmsys", SEC_SOUND),
    ("Device for calls", "communications headset chat", SEC_SOUND),
    ("Sound format", "bit khz quality balance enhancements", SEC_SOUND),
    ("Balance", "left right speakers sound pan", SEC_SOUND),
    ("Test the speakers", "sound tone left right", SEC_SOUND),
    ("Microphone level", "boost louder test meter volume mic", SEC_SOUND),
    ("Rename a sound device", "name speakers microphone disable turn off", SEC_SOUND),
    ("Sounds during calls", "communications ducking lower other", SEC_SOUND),
    ("Spatial sound", "sonic atmos surround", SEC_SOUND),
    ("Themes", "aero luna glass look windows 7 xp save wallpaper sounds", SEC_THEMES),
    ("Screen saver", "idle bubbles ribbons pipes aurora starfield password resume screensaver", SEC_SAVER),
    ("3D text", "clock flying time screen saver", SEC_SAVER),
    ("Sound scheme", "windows sounds beep events chimes mute mmsys", SEC_SOUNDS),
    ("Sign-in sound", "startup logon welcome music", SEC_SOUNDS),
    ("Notification sound", "banner ding", SEC_SOUNDS),
    ("Do not disturb", "focus quiet silence banners", SEC_NOTES),
    ("Quiet hours", "do not disturb schedule evening games fullscreen", SEC_NOTES),
    ("Notification duration", "how long banners stay", SEC_NOTES),
    ("Low disk space", "drive almost full room warning banner", SEC_NOTES),
    ("Notifications of an app", "banners mute allow", SEC_NOTES),
    ("Mice and keyboards", "devices logitech mchose ajazz configure dpi polling report rate buttons battery actuation rapid trigger haptics superstrike profiles firmware", SEC_INPUT),
    ("Reverse the wheel", "mouse scroll direction inverted natural", SEC_INPUT),
    ("Touchpad", "gestures taps touch pen stylus screen precision", SEC_INPUT),
    ("Spelling", "autocorrect misspelled words dictionary typing check", SEC_TYPING),
    ("Text suggestions", "predict words multilingual hardware keyboard insights", SEC_TYPING),
    ("Touch keyboard", "tablet sounds capital letter space", SEC_TYPING),
    ("Num Lock", "numlock caps lock number pad start boot sign-in", SEC_TYPING),
    ("Keys that change the keyboard", "alt+shift ctrl+shift hotkey input language switch advanced", SEC_TYPING),
    ("Clipboard history", "copy paste win+v forget clear remember sync devices", SEC_TYPING),
    ("Emoji", "win+. symbols kaomoji", SEC_TYPING),
    ("Pointer speed", "mouse sensitivity dpi cursor main", SEC_INPUT),
    ("Rapid trigger", "keyboard mchose actuation snap tap socd dead zone hall magnetic", SEC_KEYBOARD),
    ("What keys do", "keyboard mchose remap rebind key fn layer", SEC_KEYBOARD),
    ("Mouse acceleration", "enhance pointer precision", SEC_INPUT),
    ("Primary mouse button", "left right handed swap", SEC_INPUT),
    ("Wheel lines", "mouse scroll", SEC_INPUT),
    ("Double-click speed", "mouse", SEC_INPUT),
    ("Key repeat", "keyboard delay rate", SEC_INPUT),
    ("Cursor blinking", "caret text line width thickness", SEC_INPUT),
    ("ClickLock", "mouse drag select without holding", SEC_INPUT),
    ("Snap to the default button", "mouse pointer dialog", SEC_INPUT),
    ("Sideways scrolling", "horizontal wheel tilt", SEC_INPUT),
    ("Hover time", "mouse rest pointer", SEC_INPUT),
    ("Mouse pointer", "cursor size scheme inverted black color arrow hand", SEC_POINTERS),
    ("Pointer trail", "mouse tail shadow find ctrl hide typing", SEC_POINTERS),
    ("Bluetooth", "radio on off", SEC_BLUETOOTH),
    ("Add a device", "pair pairing pin connect headset controller airpods earbuds headphones", SEC_BLUETOOTH),
    ("Remove a device", "unpair forget", SEC_BLUETOOTH),
    ("Printers", "print scanner queue default", SEC_PRINTERS),
    ("Add a printer", "network address shared driver install", SEC_PRINTERS),
    ("What is printing", "print queue document cancel pause spooler", SEC_PRINTERS),
    ("Turn on printing", "print spooler service", SEC_PRINTERS),
    ("Scan", "scanner page picture pdf copy feeder", SEC_PRINTERS),
    ("Devices", "connected hardware not working monitor keyboard usb", SEC_PRINTERS),
    ("Cameras", "webcam picture video device", SEC_CAMERAS),
    ("USB trouble", "notify errors connection weak charger slow charging", SEC_CAMERAS),
    ("Files by Bluetooth", "send receive fsquirt transfer phone", SEC_BLUETOOTH),
    ("Swift Pair", "bluetooth notification nearby connect offer devices near", SEC_BLUETOOTH),
    ("Test a game controller", "gamepad joystick xbox vibration buttons joy.cpl", SEC_GAMEPADS),
    ("AutoPlay", "usb drive card disc plugged in insert banner cd dvd flash external stick", SEC_AUTOPLAY),
    ("Eject a drive", "safely remove hardware usb take out unplug flash external stick", SEC_AUTOPLAY),
    ("Wi-Fi networks", "wireless internet connect wlan", SEC_WIFI),
    ("Forget a network", "wifi password saved known", SEC_WIFI),
    ("Hidden network", "wifi wireless name ssid join", SEC_WIFI),
    ("Wi-Fi password", "show saved key wireless", SEC_WIFI),
    ("Made-up hardware address", "random mac wifi privacy", SEC_WIFI),
    ("Metered connection", "wifi data limit hold back cost", SEC_WIFI),
    ("Connect by itself", "wifi automatically join auto", SEC_WIFI),
    ("IP address", "ipv4 ipv6 mac adapter ethernet", SEC_NETWORK),
    ("Network adapters", "ethernet lan cable", SEC_NETWORK),
    ("DNS servers", "cloudflare google quad9 1.1.1.1 resolver", SEC_NETWORK),
    ("Renew the address", "ip dhcp flush dns internet doesn't work", SEC_NETWORK),
    ("Private or public network", "profile category sharing center", SEC_NETWORK),
    ("Fixed IP address", "static manual gateway mask ipv4 ipv6", SEC_NETWORK),
    ("DNS over HTTPS", "doh private encrypted secure", SEC_NETWORK),
    ("Turn an adapter off", "disable enable rename ncpa connections", SEC_NETWORK),
    ("MTU", "largest packet jumbo", SEC_NETWORK),
    ("Airplane mode", "flight radio wireless off", SEC_NETWORK),
    ("Mobile hotspot", "share internet wifi tethering", SEC_NETWORK),
    ("Data usage", "traffic how much internet used", SEC_NETWORK),
    ("Find what is wrong", "network internet doesn't work troubleshoot diagnose", SEC_NETWORK),
    ("Reset the network", "winsock tcp ip stack", SEC_NETWORK),
    ("Shared folders", "share smb nas files fsmgmt public folder homegroup", SEC_SHARING),
    ("Network discovery", "found by other pcs visible file sharing", SEC_SHARING),
    ("Network drive", "map connect letter disconnect nas smb", SEC_SHARING),
    ("Other computers", "network neighborhood pcs lan", SEC_SHARING),
    ("Who is connected", "sessions open files", SEC_SHARING),
    ("Use this PC from others", "rdp remote desktop allow nla port", SEC_REMOTE),
    ("Use another PC", "rdp remote desktop connect mstsc saved", SEC_REMOTE),
    ("Remote Assistance", "help somebody sees screen msra", SEC_REMOTE),
    ("VPN", "private network tunnel connect add l2tp ikev2 sstp", SEC_VPN),
    ("Proxy", "server http", SEC_VPN),
    ("Proxy script", "pac automatic exceptions bypass", SEC_VPN),
    ("Broadband", "pppoe dial-up modem dsl isp phone book", SEC_VPN),
    ("Clear cookies", "internet options cache history web inetcpl", SEC_VPN),
    ("Power mode", "best performance efficiency balanced overlay faster", SEC_POWER),
    ("Power plan", "balanced high performance ultimate powercfg", SEC_POWER),
    ("Sleep", "screen off timeout hibernate never awake hibernation", SEC_POWER),
    ("Shut down or restart", "power off reboot sign out lock shutdown", SEC_POWER),
    ("Battery", "saver charge", SEC_POWER),
    ("Energy saver", "battery saver eco low power", SEC_POWER),
    ("Power button", "sleep key lid closing press", SEC_POWER),
    ("USB sleep", "selective suspend idle saving", SEC_POWER),
    ("Processor at most", "cpu speed limit boost cooler", SEC_POWER),
    ("Wake from sleep", "timers alarm", SEC_POWER),
    ("Advanced power settings", "every plan setting processor state hidden", SEC_POWER),
    ("Power plan maker", "powersettingsexplorer compare plans boost mode core parking epp hidden gaming quiet preset", SEC_PLANS),
    ("Power plan by itself", "automatic switch plan game full screen app battery time", SEC_PLANS),
    ("Make a power plan", "copy rename delete import export ultimate performance", SEC_PLANS),
    ("Hibernation", "hiberfil fast startup hiberboot", SEC_POWER),
    ("What keeps the PC awake", "powercfg requests sleep prevents", SEC_POWER),
    ("What woke the PC", "last wake mouse keyboard network", SEC_POWER),
    ("Battery report", "wear health capacity cycles", SEC_POWER),
    ("Clear the Temp folder", "temporary files clean tmp", SEC_STORAGE),
    ("Clear the graphics driver cache", "gpu nvidia amd shader dxcache clean", SEC_STORAGE),
    ("Free up space", "clean temporary files disk cleanup", SEC_STORAGE),
    ("Disk Cleanup", "cleanmgr old updates windows.old leftovers shader cache", SEC_STORAGE),
    ("Clean up by itself", "storage sense automatic weekly low space", SEC_STORAGE),
    ("Optimize drives", "defrag trim ssd defragment", SEC_STORAGE),
    ("Rename a drive", "label volume name", SEC_STORAGE),
    ("Format a drive", "partition disk management resize extend shrink vhd iso mount", SEC_STORAGE),
    ("Where files are saved", "documents downloads pictures folder move location", SEC_STORAGE),
    ("Compress Windows", "compact os smaller", SEC_STORAGE),
    ("Drives", "disk space usage ssd", SEC_STORAGE),
    ("Recycle Bin", "trash empty", SEC_STORAGE),
    ("Wallpaper", "background desktop picture image", SEC_PERSONAL),
    ("Wallpaper folders", "background pictures pick", SEC_PERSONAL),
    ("Change wallpaper automatically", "rotate slideshow seconds minutes shuffle", SEC_PERSONAL),
    ("Wallpaper fit", "fill stretch tile center span picture placed background", SEC_DESKTOP),
    ("A picture for each display", "wallpaper monitor different background", SEC_DESKTOP),
    ("Solid color", "wallpaper background plain desktop", SEC_DESKTOP),
    ("Desktop icons", "this pc computer recycle bin network control panel user files show hide", SEC_DESKTOP),
    ("Title bars", "accent color borders windows colorprevalence", SEC_DESKTOP),
    ("Windows' accent color", "theme colour other programs", SEC_DESKTOP),
    ("Scroll bars", "always show hide", SEC_DESKTOP),
    ("Lock screen picture", "background spotlight sign-in wallpaper", SEC_LOCK),
    ("Notifications on the lock screen", "privacy hide tips fun facts widgets", SEC_LOCK),
    ("Dark mode", "light theme app color", SEC_PERSONAL),
    ("Accent color", "theme colour", SEC_THEMES),
    ("Transparency effects", "see-through acrylic mica", SEC_PERSONAL),
    ("RGB lighting", "lights led color keyboard motherboard fans strip argb graphics card gpu", SEC_LIGHTING),
    ("Lighting effect", "rgb breathing rainbow wave solid brightness", SEC_LIGHTING),
    ("Fan speed", "fans cooling rpm noise loud quiet control cooler pump case overheating hot", SEC_FANS),
    ("Fan curve", "temperature fans heat hysteresis points graph", SEC_FANS),
    ("Fan groups", "front intake exhaust name rename fans", SEC_FANS),
    ("Aero-glass", "transparent glass blur clear frosted see-through windows 7", SEC_GLASS),
    ("Glass tint", "dark light transparency opacity color strength", SEC_GLASS),
    ("Fonts", "typeface installed", SEC_FONTS),
    ("Add fonts", "install remove ttf otf", SEC_FONTS),
    ("Sticky Keys", "shift accessibility ease", SEC_ACCESS),
    ("Filter Keys", "accessibility keyboard", SEC_ACCESS),
    ("Toggle Keys", "caps lock sound", SEC_ACCESS),
    ("Animations", "motion effects", SEC_ACCESS),
    ("Text size", "bigger larger letters small", SEC_ACCESS),
    ("Text of title bars and menus", "change only the text size advanced appearance window color metrics font caption message box tooltip icon bold", SEC_ACCESS),
    ("Magnifier", "zoom larger screen", SEC_ACCESS),
    ("Narrator", "screen reader speak read aloud", SEC_ACCESS),
    ("On-screen keyboard", "touch type mouse osk", SEC_ACCESS),
    ("Mouse Keys", "number pad move pointer keyboard", SEC_ACCESS),
    ("Live captions", "subtitles speech deaf transcribe", SEC_ACCESS),
    ("Captions", "subtitles closed caption color size style", SEC_ACCESS),
    ("Voice access", "speak control commands dictation hands free", SEC_ACCESS),
    ("Narrator's voice and keys", "verbosity speed echo type hints cursor mouse ctrl+win+enter", SEC_ACCESS),
    ("Text cursor indicator", "mark color caret", SEC_ACCESS),
    ("Contrast themes", "high contrast aquatic desert dusk", SEC_ACCESS),
    ("Color filter", "grayscale inverted color blind red green blue yellow daltonism", SEC_ACCESS),
    ("Text cursor", "caret thick width blink", SEC_ACCESS),
    ("Focus border", "frame keyboard visible", SEC_ACCESS),
    ("Flash instead of a sound", "visual bell sound sentry deaf hearing captions", SEC_ACCESS),
    ("Print Screen", "screenshot key snipping snip tool", SEC_ACCESS),
    ("Show the screenshot afterwards", "snip card editor crop draw thumbnail snipping tool", SEC_ACCESS),
    ("Character map", "special characters symbols charmap", SEC_ACCESS),
    ("Voices", "text to speech read aloud narrator david zira", SEC_SPEECH),
    ("Speech recognition", "dictation voice typing languages", SEC_SPEECH),
    ("PIN", "sign-in password hello number", SEC_ACCOUNT),
    ("Your account", "user profile name picture", SEC_ACCOUNT),
    ("Change password", "sign-in options pin hello password login", SEC_ACCOUNT),
    ("Account picture", "photo avatar user tile", SEC_ACCOUNT),
    ("Restart apps after signing in", "open again reopen", SEC_ACCOUNT),
    ("Dynamic lock", "walk away phone leave bluetooth", SEC_ACCOUNT),
    ("Sign in automatically", "without a password autologon", SEC_ACCOUNT),
    ("Windows Hello", "face fingerprint pin biometrics security key picture password", SEC_ACCOUNT),
    ("Work or school", "azure entra mdm join organization", SEC_ACCOUNT),
    ("Lock, switch user or sign out", "log off logout wake password", SEC_ACCOUNT),
    ("Other people", "users add family groups netplwiz lusrmgr accounts administrator admin parental kids children guest", SEC_USERS),
    ("Add a user", "account new person standard administrator remove admin guest", SEC_USERS),
    ("Credential manager", "saved passwords keymgr server network drive", SEC_PASSWORDS),
    ("Passkeys", "fido webauthn hello websites sign in without password", SEC_PASSWORDS),
    ("Certificates", "trusted root authorities certmgr", SEC_PASSWORDS),
    ("Time zone", "clock region", SEC_TIME),
    ("Daylight saving", "summer time clock", SEC_TIME),
    ("Set the time zone by itself", "automatically location travel tzautoupdate", SEC_TIME),
    ("Set the clock", "time date change sync internet timedate", SEC_TIME),
    ("Time server", "ntp internet synchronize clock automatically", SEC_TIME),
    ("Language", "display locale intl translate", SEC_REGION),
    ("Region", "country locale", SEC_REGION),
    ("Keyboard layout", "language input add qwerty qwertz azerty", SEC_REGION),
    ("Date format", "short long day month year order", SEC_REGION),
    ("Time format", "12 24 hour clock am pm timedate", SEC_REGION),
    ("First day of the week", "monday sunday calendar", SEC_REGION),
    ("Number format", "decimal comma point thousands metric", SEC_REGION),
    ("Currency", "money symbol dollar euro negative", SEC_REGION),
    ("Country", "location where geo", SEC_REGION),
    ("Paper size", "a4 letter", SEC_REGION),
    ("Non-Unicode programs", "system locale code page old", SEC_REGION),
    ("Antivirus", "defender virus scan malware security", SEC_DEFENDER),
    ("Quarantine", "threats found virus history restore", SEC_DEFENDER),
    ("Virus exclusions", "leave out of scans defender allow", SEC_DEFENDER),
    ("Ransomware protection", "controlled folder access tamper real-time cloud", SEC_DEFENDER),
    ("Guarded folders", "ransomware controlled folder access allow app program protected", SEC_DEFENDER),
    ("Exploit protection", "aslr dep cfg mitigation attacks", SEC_PRIVACY),
    ("SmartScreen", "reputation downloads unwanted apps phishing check", SEC_PRIVACY),
    ("Security at a glance", "action center secure boot tpm core isolation memory integrity smartscreen", SEC_PRIVACY),
    ("Firewall", "security rules block", SEC_FIREWALL),
    ("Allow an app through the firewall", "let in reach program blocked", SEC_FIREWALL),
    ("Open a port", "firewall rule tcp udp incoming outgoing", SEC_FIREWALL),
    ("Asking before changes", "uac user account control administrator", SEC_PRIVACY),
    ("Advertising ID", "ads tracking", SEC_PRIVACY),
    ("Speech and typing", "inking voice recognition microsoft", SEC_PRIVACY),
    ("Tips and suggestions", "ads tailored experiences personalized offers welcome finish setup", SEC_PRIVACY),
    ("Inking and typing", "improve recognition dictionary personalization", SEC_PRIVACY),
    ("Nearby sharing", "cross device resume phone link continue send", SEC_PRIVACY),
    ("Recent files", "forget history opened", SEC_PRIVACY),
    ("Remember files you open", "recently opened items jump lists recent documents track start", SEC_PRIVACY),
    ("Diagnostics", "reports telemetry activity history clipboard sync find my device", SEC_PRIVACY),
    ("Camera access", "webcam which apps may use permission", SEC_PERMISSIONS),
    ("Microphone access", "which apps listen hear use permission", SEC_PERMISSIONS),
    ("Location access", "gps where which apps permission", SEC_PERMISSIONS),
    ("BitLocker", "encrypt drive recovery key unlock device encryption", SEC_ENCRYPTION),
    ("Check for updates", "windows update install history", SEC_UPDATE),
    ("Uninstall an update", "remove kb installed updates hotfix", SEC_UPDATE),
    ("Optional updates", "drivers preview", SEC_UPDATE),
    ("Microsoft's other products", "office update", SEC_UPDATE),
    ("Pause updates", "active hours restart policy", SEC_UPDATE),
    ("Point-in-time restore", "go back earlier copy three days 72 hours snapshot", SEC_RECOVERY),
    ("Quick machine recovery", "cloud remediation startup repair doesn't start boot", SEC_RECOVERY),
    ("Background services", "turn off disable memory bloat", SEC_BACKGROUND),
    ("Folders that are indexed", "indexing options exclude include rebuild search windows", SEC_INDEX),
    ("Developer mode", "sideload unlock apps unsigned", SEC_DEVELOPER),
    ("Long paths", "260 max_path characters", SEC_DEVELOPER),
    ("sudo", "administrator elevate command", SEC_DEVELOPER),
    ("Default terminal", "console host command prompt powershell windows terminal", SEC_DEVELOPER),
    ("PowerShell scripts", "execution policy remotesigned ps1 unsigned", SEC_DEVELOPER),
    ("File endings", "extensions hidden files show explorer open save folder options", SEC_DEVELOPER),
    ("End task", "kill app dock taskbar right-click not responding", SEC_DEVELOPER),
    ("Control Panel", "administrative tools all tasks god mode", SEC_TOOLS),
    ("Device Manager", "hardware drivers devmgmt", SEC_TOOLS),
    ("Task Manager", "processes taskmgr", SEC_TOOLS),
    ("Registry", "regedit", SEC_TOOLS),
    ("Event viewer", "eventvwr logs crashes reliability history problem reports", SEC_TOOLS),
    ("Task scheduler", "taskschd scheduled", SEC_TOOLS),
    ("All services", "services.msc", SEC_TOOLS),
    ("Disk management", "partitions diskmgmt volumes", SEC_TOOLS),
    ("Maintenance", "automatic idle mschedexe", SEC_TOOLS),
    ("Performance Monitor", "perfmon health report counters", SEC_TOOLS),
    ("Group policy", "gpedit secpol local security policy", SEC_TOOLS),
    ("ODBC", "data sources odbcad32 database", SEC_TOOLS),
    ("iSCSI", "initiator storage network", SEC_TOOLS),
    ("Phone and modem", "dialing rules telephon", SEC_TOOLS),
    ("Disk for a forgotten password", "reset usb rescue", SEC_TOOLS),
    ("Encrypted files", "efs certificate rekeywiz backup keys", SEC_TOOLS),
    ("Offline files", "sync center work folders mobsync", SEC_TOOLS),
    ("Steps recorder", "psr problem record", SEC_TOOLS),
    ("Edition of Windows", "upgrade home pro changepk anytime", SEC_TOOLS),
    ("Private characters", "eudcedit own", SEC_TOOLS),
    ("DirectX", "dxdiag diagnostics", SEC_TOOLS),
    ("Windows Search", "wsearch indexing service", SEC_BACKGROUND),
    ("SysMain", "superfetch prefetch service", SEC_BACKGROUND),
    ("Delivery Optimization", "dosvc download service", SEC_BACKGROUND),
    ("Telemetry", "diagtrack reports diagnostics data service", SEC_BACKGROUND),
    ("Xbox services", "live game save", SEC_BACKGROUND),
    ("Print Spooler", "printing service", SEC_BACKGROUND),
    ("Geolocation", "location service maps", SEC_BACKGROUND),
    ("Error reporting", "wer crash service", SEC_BACKGROUND),
    ("Start at sign-in", "startup crowshell boot", SEC_DOCK),
    ("Taskbar", "dock replace stock hide", SEC_DOCK),
    ("Run without Explorer", "shell windows desktop", SEC_DOCK),
    ("Replace Windows' shell", "ctrl alt del task manager explorer hide old desktop", SEC_DOCK),
    ("Color picker", "eyedropper colour hex rgb pick from screen win shift c powertoys", SEC_DOCK),
    ("Dock display", "which monitor all displays", SEC_DOCK),
    ("Dock position", "taskbar edge top left right bottom side move", SEC_DOCK),
    ("Start CrowShell when I sign in", "startup boot power on faster instantly shell explorer logon", SEC_DOCK),
    ("Dock size", "small large icons bigger taskbar", SEC_DOCK),
    ("Search the web from Start", "google bing browser internet launcher", SEC_DOCK),
    ("Microphone and camera in use", "sign dock privacy recording listening", SEC_DOCK),
    ("Battery levels on the dock", "mouse keyboard headset controller taskbar percent", SEC_DOCK),
    ("Network speed on the dock", "download upload taskbar internet meter bandwidth", SEC_DOCK),
    ("App names on the dock", "taskbar labels text beside icons", SEC_DOCK),
    ("PC info on the dock", "cpu gpu ram vram disk temperature fan graph taskbar meter", SEC_DOCK),
    ("Show on the dock", "taskbar cards order move hide icons volume hdr date uptime caps lock focus timer", SEC_DOCK),
    ("Clock on the dock", "format date one line 24 hours taskbar", SEC_DOCK),
    ("Search on the dock", "taskbar search box field start button", SEC_DOCK),
    ("Hide the dock", "autohide auto-hide taskbar", SEC_DOCK),
    ("Window titles in the dock", "labels never combine taskbar buttons", SEC_DOCK),
    ("Classic start menu", "windows 7 xp two columns all programs", SEC_DOCK),
    ("Seconds on the clock", "time zones world clocks week numbers", SEC_DOCK),
    ("Aero Shake", "minimize others shaking peek flip 3d", SEC_DOCK),
    ("Always on top", "roll up transparent window tricks", SEC_DOCK),
    ("Run window", "win+r command", SEC_DOCK),
    ("Window previews", "dock thumbnails hover", SEC_DOCK),
    ("Tooltips", "dock hover", SEC_DOCK),
    ("PC info in the dock", "cpu ram gpu load monitor", SEC_DOCK),
    ("Windows key", "start launcher hotkeys shortcuts", SEC_DOCK),
    ("Windows key off in games", "game mode lock disable win fullscreen", SEC_DOCK),
    (
        "Progress and badges on icons",
        "taskbar download copying unread overlay thumbnail buttons",
        SEC_DOCK,
    ),
    (
        "Flashing apps",
        "taskbar attention blink orange amber",
        SEC_DOCK,
    ),
    (
        "Icons beside the clock",
        "system tray notification area always show corner overflow",
        SEC_DOCK,
    ),
    (
        "Quick settings tiles",
        "airplane mode hotspot vpn magnifier panel win+a",
        SEC_DOCK,
    ),
    (
        "Keyboard language on the dock",
        "input indicator language bar layout",
        SEC_DOCK,
    ),
    ("Virtual desktops", "several desktops win+ctrl+d workspaces task view", SEC_MULTITASK),
    ("Alt+Tab", "switcher windows of all desktops", SEC_MULTITASK),
    ("Snap windows", "split half side by side win+arrows edges quarters tile", SEC_MULTITASK),
    ("Snap layouts", "win+z arrange windows top bar", SEC_MULTITASK),
    ("Snap assist", "offer other windows fill rest", SEC_MULTITASK),
    ("Places for windows", "zones fancyzones powertoys shift drag custom layout", SEC_MULTITASK),
    ("Remember window locations", "monitor unplugged back display positions", SEC_MULTITASK),
    ("Title bar drag", "shake arrange windows maximize docking", SEC_MULTITASK),
    ("CrowShell version", "about", SEC_ABOUT),
    (
        "Update CrowShell",
        "check for updates new version github release download install upgrade",
        SEC_ABOUT,
    ),
    ("Check for CrowShell updates daily", "once a day automatic pre-releases beta", SEC_ABOUT),
    ("Report an issue", "bug problem feedback github about", SEC_ABOUT),
    ("Support CrowShell", "ko-fi kofi donate author copyright license", SEC_ABOUT),
];

/// So many of Windows' names of things are shown at most.
const MOST_OF_WINDOWS: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Found {
    pub title: &'static str,
    pub section: usize,
}

/// What a page calls a thing of [`THINGS`], where that isn't its title: a row's or a group's,
/// the first that is there. (Section, the thing, what it is called there.)
#[rustfmt::skip]
const THERE: &[(usize, &str, &[&str])] = &[
    (SEC_ABOUT, "Update CrowShell", &["Updates"]),
    (SEC_ABOUT, "Check for CrowShell updates daily", &["Check once a day"]),
    (SEC_DOCK, "Start at sign-in", &["Start CrowShell when I sign in"]),
    (SEC_DOCK, "Taskbar", &["Replace the Windows taskbar"]),
    (SEC_DOCK, "Replace Windows' shell", &["Replace all of Windows' shell"]),
    (SEC_DOCK, "Dock display", &["Display"]),
    (SEC_DOCK, "Dock position", &["Edge of the screen"]),
    (SEC_DOCK, "Dock size", &["Size"]),
    (SEC_DOCK, "Battery levels on the dock", &["Battery levels"]),
    (SEC_DOCK, "Network speed on the dock", &["Network speed"]),
    (SEC_DOCK, "App names on the dock", &["Beside the icons"]),
    (SEC_DOCK, "PC info on the dock", &["PC info"]),
    (SEC_DOCK, "Clock on the dock", &["The clock shows"]),
    (SEC_DOCK, "Window titles in the dock", &["Beside the icons"]),
    (SEC_DOCK, "Aero Shake", &["Shake to minimize the others"]),
    (SEC_DOCK, "Always on top", &["Window tricks"]),
    (SEC_DOCK, "PC info in the dock", &["PC info"]),
    (SEC_DOCK, "Windows key", &["Windows key opens Start"]),
    (SEC_DOCK, "Flashing apps", &["Apps that want attention flash"]),
    (SEC_DOCK, "Icons beside the clock", &["Icons of background apps"]),
    (SEC_DOCK, "Quick settings tiles", &["Quick settings"]),
    (SEC_DOCK, "Keyboard language on the dock", &["Keyboard language"]),
    (SEC_COMPUTER, "Rename this PC", &["Name"]),
    (SEC_COMPUTER, "Workgroup or domain", &["Workgroup", "Domain"]),
    (SEC_COMPUTER, "Activation", &["Windows"]),
    (SEC_COMPUTER, "Processor scheduling", &["Processor time"]),
    (SEC_COMPUTER, "Blue screen", &["Restart after a blue screen"]),
    (SEC_COMPUTER, "User profiles", &["Users' folders"]),
    (SEC_COMPUTER, "System report", &["All about this PC, in a file"]),
    (SEC_RECOVERY, "Advanced startup", &["Recovery options"]),
    (SEC_RECOVERY, "UEFI firmware settings", &["Firmware settings"]),
    (SEC_RECOVERY, "Quick machine recovery", &["Windows' recovery tools"]),
    (SEC_TROUBLE, "No internet", &["The internet doesn't work"]),
    (SEC_TROUBLE, "No sound", &["There is no sound"]),
    (SEC_TROUBLE, "Damaged Windows files", &["Windows' own files"]),
    (SEC_TROUBLE, "Check a drive", &["Drives"]),
    (SEC_TROUBLE, "Icon cache", &["Icons or thumbnails are wrong"]),
    (SEC_TROUBLE, "Slow PC", &["This PC is slow"]),
    (SEC_AGENTS, "AI model", &["Where it runs"]),
    (SEC_AGENTS, "AI on another PC", &["Connect to another PC"]),
    (SEC_BACKUP, "Back up files", &["Back up"]),
    (SEC_BACKUP, "Restore files", &["Look into the backup"]),
    (SEC_BACKUP, "File History", &["Windows' File History"]),
    (SEC_DISPLAY, "Sharper text", &["Text"]),
    (SEC_DISPLAY, "Color profiles", &["Color profile"]),
    (SEC_DISPLAY, "Brightness of the display", &["Brightness", "This display"]),
    (SEC_DISPLAY, "Calibrate the colors", &["Colors"]),
    (SEC_DISPLAY, "Identify displays", &["Which is which"]),
    (SEC_DISPLAY, "About the display", &["About this display"]),
    (SEC_DESKTOP, "When a display is unplugged", &["When a display comes and goes"]),
    (SEC_DESKTOP, "Pointer between displays", &["The pointer passes the corners"]),
    (SEC_DESKTOP, "Wallpaper fit", &["Fit"]),
    (SEC_DESKTOP, "A picture for each display", &["Picture"]),
    (SEC_DESKTOP, "Solid color", &["Color"]),
    (SEC_DESKTOP, "Desktop icons", &["Icons on the desktop"]),
    (SEC_DESKTOP, "Title bars", &["Accent color on title bars and borders"]),
    (SEC_DESKTOP, "Windows' accent color", &["Their accent color"]),
    (SEC_DESKTOP, "Scroll bars", &["Always show scroll bars"]),
    (SEC_GAMING, "Graphics card of an app", &["Apps"]),
    (SEC_GAMING, "Hardware-accelerated GPU scheduling", &["Hardware-accelerated scheduling"]),
    (SEC_GAMING, "Game Bar", &["Clips and recordings"]),
    (SEC_GAMING, "Variable refresh rate", &["Variable refresh rate for all games"]),
    (SEC_GAMING, "Fullscreen optimizations", &["Better games in a window"]),
    (SEC_GAMING, "Game recordings", &["Recording"]),
    (SEC_GAMING, "Video playback", &["Films in Windows' apps"]),
    (SEC_STARTUP, "Add a startup program", &["Add a program"]),
    (SEC_DEFAULTS, "Default browser", &["Web links (http)"]),
    (SEC_DEFAULTS, "File types", &["Other kinds of files"]),
    (SEC_DEFAULTS, "Default terminal", &["Console programs"]),
    (SEC_DEFAULTS, "Open folders in Files", &["Folders"]),
    (SEC_TERMINAL, "Terminal colors", &["Colors"]),
    (SEC_TERMINAL, "Terminal font", &["Font"]),
    (SEC_TERMINAL, "Terminal profiles", &["What runs in it"]),
    (SEC_TERMINAL, "Terminal that slides down", &["Slide down with Win and the key left of 1"]),
    (SEC_TERMINAL, "Terminal's cursor, bell and pasting", &["Cursor"]),
    (SEC_SOUND, "Sound format", &["Devices in detail"]),
    (SEC_SOUND, "Balance", &["Devices in detail"]),
    (SEC_SOUND, "Test the speakers", &["Devices in detail"]),
    (SEC_SOUND, "Microphone level", &["Devices in detail"]),
    (SEC_SOUND, "Rename a sound device", &["Devices in detail"]),
    (SEC_SOUND, "Spatial sound", &["Devices in detail"]),
    (SEC_SOUND, "Sounds during calls", &["During a call, other sounds"]),
    (SEC_SOUNDS, "Sign-in sound", &["When I sign in"]),
    (SEC_SOUNDS, "Notification sound", &["Notifications"]),
    (SEC_NOTES, "Quiet hours", &["Do not disturb by itself"]),
    (SEC_NOTES, "Notification duration", &["A banner stays for"]),
    (SEC_NOTES, "Low disk space", &["When a drive is almost full"]),
    (SEC_NOTES, "Notifications of an app", &["Apps"]),
    (SEC_INPUT, "Mice and keyboards", &["Your devices"]),
    (SEC_INPUT, "Touchpad", &["Touchpad, touch screen and pen"]),
    (SEC_INPUT, "Pointer speed", &["Mouse pointer speed"]),
    (SEC_INPUT, "Mouse acceleration", &["Enhance pointer precision"]),
    (SEC_INPUT, "Wheel lines", &["Lines to scroll at a time"]),
    (SEC_INPUT, "Key repeat", &["Repeat delay"]),
    (SEC_INPUT, "Snap to the default button", &["Move the pointer to the default button"]),
    (SEC_INPUT, "Sideways scrolling", &["Characters to scroll sideways"]),
    (SEC_TYPING, "Spelling", &["Underline misspelled words"]),
    (SEC_TYPING, "Text suggestions", &["Suggest words"]),
    (SEC_TYPING, "Num Lock", &["Num Lock is on from the start"]),
    (SEC_TYPING, "Keys that change the keyboard", &["Change the keyboard with"]),
    (SEC_TYPING, "Clipboard history", &["Clipboard"]),
    (SEC_POINTERS, "Pointer trail", &["Trail"]),
    (SEC_BLUETOOTH, "Remove a device", &["Paired devices"]),
    (SEC_BLUETOOTH, "Swift Pair", &["Offer devices that are near"]),
    (SEC_PRINTERS, "Add a printer", &["Add a printer", "Add and use"]),
    (SEC_PRINTERS, "Turn on printing", &["Printing is off"]),
    (SEC_CAMERAS, "USB trouble", &["Say when a USB device has trouble"]),
    (SEC_AUTOPLAY, "Eject a drive", &["Take out safely"]),
    (SEC_WIFI, "Wi-Fi networks", &["Networks in range"]),
    (SEC_WIFI, "Forget a network", &["Saved networks"]),
    (SEC_NETWORK, "IP address", &["Adapters"]),
    (SEC_NETWORK, "Network adapters", &["Adapters"]),
    (SEC_NETWORK, "DNS servers", &["Who knows the addresses of websites (DNS)"]),
    (SEC_NETWORK, "Renew the address", &["Get the addresses again"]),
    (SEC_NETWORK, "Private or public network", &["Network"]),
    (SEC_NETWORK, "Fixed IP address", &["Adapters"]),
    (SEC_NETWORK, "DNS over HTTPS", &["Adapters"]),
    (SEC_NETWORK, "Turn an adapter off", &["Adapters"]),
    (SEC_NETWORK, "MTU", &["Adapters"]),
    (SEC_NETWORK, "Data usage", &["What went through in the last 30 days"]),
    (SEC_NETWORK, "Reset the network", &["Reset Windows' network"]),
    (SEC_SHARING, "Shared folders", &["Folders of this PC"]),
    (SEC_SHARING, "Network discovery", &["Found by other PCs"]),
    (SEC_SHARING, "Network drive", &["Network drives"]),
    (SEC_VPN, "VPN", &["Add a VPN"]),
    (SEC_VPN, "Proxy script", &["Set by a script"]),
    (SEC_VPN, "Broadband", &["Add a broadband connection"]),
    (SEC_VPN, "Clear cookies", &["What programs kept of the web"]),
    (SEC_POWER, "Sleep", &["Screen and sleep"]),
    (SEC_POWER, "Power button", &["The power button"]),
    (SEC_POWER, "USB sleep", &["USB sleeps when idle"]),
    (SEC_POWER, "Advanced power settings", &["Every setting"]),
    (SEC_POWER, "What keeps the PC awake", &["What keeps it awake now"]),
    (SEC_POWER, "What woke the PC", &["What woke it last"]),
    (SEC_STORAGE, "Disk Cleanup", &["What Windows leaves behind"]),
    (SEC_STORAGE, "Optimize drives", &["Looking after the drives"]),
    (SEC_STORAGE, "Rename a drive", &["Looking after the drives"]),
    (SEC_STORAGE, "Format a drive", &["Format, partitions, how the disks are"]),
    (SEC_STORAGE, "Where files are saved", &["Where your files are"]),
    (SEC_STORAGE, "Compress Windows", &["Windows' own files"]),
    (SEC_LOCK, "Lock screen picture", &["Picture"]),
    (SEC_LOCK, "Notifications on the lock screen", &["Notifications"]),
    (SEC_FANS, "Fan speed", &["Fans"]),
    (SEC_FANS, "Fan curve", &["Fans"]),
    (SEC_FANS, "Fan groups", &["Fans"]),
    (SEC_ACCESS, "Animations", &["Animation effects"]),
    (SEC_ACCESS, "Captions", &["Captions in films"]),
    (SEC_ACCESS, "Text cursor indicator", &["A mark at the text cursor"]),
    (SEC_ACCESS, "Contrast themes", &["Contrast theme"]),
    (SEC_ACCESS, "Print Screen", &["Print Screen takes a screenshot"]),
    (SEC_SPEECH, "Voices", &["Voices of Windows"]),
    (SEC_SPEECH, "Speech recognition", &["Languages it understands"]),
    (SEC_ACCOUNT, "PIN", &["Password"]),
    (SEC_ACCOUNT, "Your account", &["Name shown"]),
    (SEC_ACCOUNT, "Change password", &["Password"]),
    (SEC_ACCOUNT, "Account picture", &["Picture"]),
    (SEC_ACCOUNT, "Restart apps after signing in", &["Open apps again after signing in"]),
    (SEC_ACCOUNT, "Dynamic lock", &["Lock when you walk away"]),
    (SEC_ACCOUNT, "Sign in automatically", &["Signing in without a password"]),
    (SEC_ACCOUNT, "Lock, switch user or sign out", &["Signed in"]),
    (SEC_USERS, "Other people", &["Who may sign in"]),
    (SEC_USERS, "Add a user", &["Add somebody"]),
    (SEC_PASSWORDS, "Credential manager", &["Servers and network drives"]),
    (SEC_TIME, "Set the clock", &["Set the clock by itself"]),
    (SEC_REGION, "Keyboard layout", &["Keyboards"]),
    (SEC_REGION, "Date format", &["Short date"]),
    (SEC_REGION, "Time format", &["Short time"]),
    (SEC_REGION, "First day of the week", &["A week starts on"]),
    (SEC_REGION, "Number format", &["Numbers and money"]),
    (SEC_REGION, "Currency", &["The currency"]),
    (SEC_REGION, "Paper size", &["Paper"]),
    (SEC_REGION, "Non-Unicode programs", &["Programs that know nothing of Unicode"]),
    (SEC_DEFENDER, "Quarantine", &["What was found"]),
    (SEC_DEFENDER, "Virus exclusions", &["Left out of scans"]),
    (SEC_DEFENDER, "Guarded folders", &["Guarded folders and trusted programs"]),
    (SEC_PRIVACY, "Exploit protection", &["Protection against attacks on programs"]),
    (SEC_PRIVACY, "SmartScreen", &["Checking programs from the internet (SmartScreen)"]),
    (SEC_PRIVACY, "Asking before changes", &["Asking before a program changes Windows"]),
    (SEC_PRIVACY, "Speech and typing", &["Speech"]),
    (SEC_PRIVACY, "Tips and suggestions", &["What Windows may suggest"]),
    (SEC_PRIVACY, "Inking and typing", &["Typing and writing"]),
    (SEC_PRIVACY, "Recent files", &["Files opened lately"]),
    (SEC_PRIVACY, "Remember files you open", &["Files you open"]),
    (SEC_PRIVACY, "Diagnostics", &["What Windows sends"]),
    (SEC_PERMISSIONS, "Camera access", &["Camera"]),
    (SEC_PERMISSIONS, "Microphone access", &["Microphone"]),
    (SEC_PERMISSIONS, "Location access", &["Location"]),
    (SEC_UPDATE, "Check for updates", &["Windows Update"]),
    (SEC_UPDATE, "Uninstall an update", &["Installed updates"]),
    (SEC_UPDATE, "Pause updates", &["How it is set up"]),
    (SEC_DEVELOPER, "Default terminal", &["Console programs"]),
    (SEC_DEVELOPER, "File endings", &["Endings of files in other programs"]),
    (SEC_DEVELOPER, "End task", &["End task on the dock"]),
    (SEC_TOOLS, "Maintenance", &["Maintenance, now"]),
    (SEC_TOOLS, "Group policy", &["Group policies"]),
    (SEC_TOOLS, "ODBC", &["Data sources (ODBC)"]),
    (SEC_TOOLS, "Disk for a forgotten password", &["Password reset disk"]),
    (SEC_TOOLS, "Encrypted files", &["Back up encrypted files' keys"]),
    (SEC_TOOLS, "Edition of Windows", &["Another edition of Windows"]),
    (SEC_TOOLS, "Private characters", &["Your own characters"]),
    (SEC_BACKGROUND, "Geolocation", &["Geolocation Service"]),
    (SEC_BACKGROUND, "Telemetry", &["Reports about this PC"]),
    (SEC_MULTITASK, "Virtual desktops", &["Desktops"]),
    (SEC_MULTITASK, "Alt+Tab", &["Alt+Tab shows windows of"]),
    (SEC_MULTITASK, "Snap layouts", &["Layouts with Win+Z"]),
    (SEC_MULTITASK, "Snap assist", &["Offer the other windows"]),
    (SEC_MULTITASK, "Places for windows", &["Places of your own"]),
    (SEC_MULTITASK, "Remember window locations", &["Back to their display"]),
    (SEC_MULTITASK, "Title bar drag", &["Windows' own"]),
    (SEC_FIREWALL, "Allow an app through the firewall", &["What it lets through"]),
    (SEC_FIREWALL, "Open a port", &["Rules"]),
    (SEC_ACCOUNT, "Windows Hello", &["Password"]),
    (SEC_POWER, "Battery", &["Plugged in"]),
    (SEC_REGION, "Region", &["Country"]),
    (SEC_TOOLS, "Control Panel", &["CrowShell's own"]),
    (SEC_TOOLS, "Device Manager", &["CrowShell's own"]),
    (SEC_TOOLS, "Task Manager", &["CrowShell's own"]),
    (SEC_TOOLS, "Registry", &["CrowShell's own"]),
    (SEC_TOOLS, "Event viewer", &["CrowShell's own"]),
    (SEC_TOOLS, "Task scheduler", &["CrowShell's own"]),
    (SEC_TOOLS, "All services", &["CrowShell's own"]),
    (SEC_TOOLS, "Disk management", &["CrowShell's own"]),
];

impl Found {
    /// What its row or group may be called on its page.
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        let there = THERE
            .iter()
            .find(|(s, t, _)| *s == self.section && *t == self.title);
        let there = there.map_or(&[][..], |t| t.2);
        there.iter().copied().chain([self.title])
    }
}

/// Found inside a word, not at its start.
const INSIDE: usize = 10;

/// How well `word` fits `text` (lowercase): 0 is best; `None` not at all.
fn fit(text: &str, word: &str) -> Option<usize> {
    if text.starts_with(word) {
        return Some(0);
    }
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    // "wifi" is Wi-Fi.
    if words.any(|w| w.starts_with(word)) || text.replace('-', "").starts_with(word) {
        return Some(1);
    }
    // Inside a word only when there is enough of it to mean something: "ram" is no program.
    (word.chars().count() >= 4 && text.contains(word)).then_some(INSIDE)
}

/// How well `word` fits a thing of so many names: its title, other words for it, its section.
fn score(title: &str, more: &str, section: &str, word: &str) -> Option<usize> {
    let others = || match more.split(' ').any(|w| w == word) {
        true => Some(2), // it is what people call it
        false => fit(more, word).map(|n| n + 4),
    };
    fit(title, word)
        .or_else(others)
        .or_else(|| fit(section, word).map(|n| n + 8))
}

/// As [`score`], for a word that fits nothing as it is: "monitors", "bluetoth".
fn roughly(title: &str, more: &str, section: &str, word: &str) -> Option<usize> {
    if let Some(n) = score(title, more, section, word) {
        return Some(n);
    }
    if let Some(one) = word.strip_suffix('s').filter(|w| w.len() > 2) {
        return score(title, more, section, one);
    }
    let near = |text: &str| {
        let mut words = text.split(|c: char| !c.is_alphanumeric());
        word.chars().count() >= 5 && words.any(|w| misspelled(w, word))
    };
    if near(title) {
        return Some(INSIDE);
    }
    (near(more) || near(section)).then_some(2 * INSIDE)
}

/// Whether `word` is how one types `right` with one letter wrong, missing, too many or in
/// another's place.
fn misspelled(right: &str, word: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (right.chars().collect(), word.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    let rest = |x: &[char], n: usize| x.get(n..).unwrap_or_default().to_vec();
    rest(a, 1) == rest(b, 1)
        || rest(a, 1) == b
        || rest(b, 1) == a
        || a.len() > 1 && b.len() > 1 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..]
}

/// What fits every word of `query`, best first; where nothing does, what fits some.
pub fn find(query: &str) -> Vec<Found> {
    let query = query.to_lowercase();
    // "ncpa.cpl" and "devmgmt.msc" are known by their names.
    let words: Vec<&str> = query
        .split_whitespace()
        .map(|w| {
            let end = [".cpl", ".msc", ".exe"]
                .iter()
                .find_map(|e| w.strip_suffix(e));
            end.filter(|w| !w.is_empty()).unwrap_or(w)
        })
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let found = matching(query.trim(), |title, more, section| {
        let each = |w: &&str| score(title, more, section, w);
        words.iter().map(each).sum()
    });
    if !found.is_empty() {
        return found;
    }
    // Words that say little are not worth a find of their own.
    const LITTLE: [&str; 24] = [
        "the", "my", "to", "of", "is", "in", "on", "off", "it", "do", "how", "too", "for", "and",
        "can", "turn", "change", "set", "make", "get", "why", "not", "want", "pc",
    ];
    let words: Vec<&str> = words
        .into_iter()
        .filter(|w| w.chars().count() > 1 && !LITTLE.contains(w))
        .collect();
    let best = |all: bool| {
        let mut f = matching(query.trim(), |title, more, section| {
            let fits: Vec<_> = words
                .iter()
                .filter_map(|w| roughly(title, more, section, w))
                // One of several has to be what it is about.
                .filter(|n| all || *n < 5)
                .collect();
            let missing = words.len() - fits.len();
            let some = !fits.is_empty() && (missing == 0 || !all);
            some.then(|| missing * 100 + fits.iter().sum::<usize>())
        });
        f.truncate(MOST_OF_WINDOWS);
        f
    };
    Some(best(true))
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| best(false))
}

/// What `score` likes, best first. It is asked with a title, other words and a section, all
/// lowercase.
fn matching(query: &str, score: impl Fn(&str, &str, &str) -> Option<usize>) -> Vec<Found> {
    let sections = SECTIONS.iter().enumerate().filter_map(|(i, (_, name))| {
        let n = score(&name.to_lowercase(), "", "")?;
        // Any word of a section's name is as good as its first.
        Some((if n == 1 { 0 } else { n }, *name, i))
    });
    let things = THINGS.iter().filter_map(|(t, more, i)| {
        let section = SECTIONS[*i].1.to_lowercase();
        score(&t.to_lowercase(), more, &section).map(|n| (n, *t, *i))
    });
    let mut all: Vec<_> = sections.chain(things).collect();
    all.sort_by_key(|(n, _, _)| *n); // stable: sections first among equals
    // What Windows calls it comes last, the exact name first.
    let tasks = windows_names::TASKS
        .iter()
        .flat_map(|(section, names)| names.iter().map(move |n| (*n, "", *section)));
    let names = windows_names::names()
        .iter()
        .map(|n| (n.title.as_str(), n.words.as_str(), n.section));
    let mut windows: Vec<_> = names
        .chain(tasks)
        .filter_map(|(title, more, i)| {
            let lower = title.to_lowercase();
            let n = match lower == query {
                true => 0,
                false => 1 + score(&lower, more, "")?,
            };
            Some((n, title, i))
        })
        .collect();
    windows.sort_by_key(|(n, title, _)| (*n, title.len()));
    windows.dedup_by(|a, b| a.1.eq_ignore_ascii_case(b.1) && a.2 == b.2);
    windows.truncate(MOST_OF_WINDOWS);
    let mut out: Vec<Found> = Vec::new();
    for (_, title, section) in all.into_iter().chain(windows) {
        let f = Found { title, section };
        if !out
            .iter()
            .any(|o| o.section == section && o.title.eq_ignore_ascii_case(title))
        {
            out.push(f);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(q: &str) -> Option<(&'static str, usize)> {
        find(q).first().map(|f| (f.title, f.section))
    }

    #[test]
    fn what_is_found_is_on_the_page() {
        for (i, (section, thing, names)) in THERE.iter().enumerate() {
            let known = |t: &(&str, &str, usize)| t.0 == *thing && t.2 == *section;
            assert!(THINGS.iter().any(known), "{thing}");
            assert!(!names.is_empty(), "{thing}");
            let twice = |o: &(usize, &str, &[&str])| o.0 == *section && o.1 == *thing;
            assert!(!THERE[i + 1..].iter().any(twice), "{thing}");
        }
        // The longest page: all of it is there, whatever the settings are.
        let r = Renderer::new().unwrap();
        let p = page::ListPage::new(&r, dock_page::DockPage::new()).unwrap();
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        for &(title, _, section) in THINGS.iter().filter(|t| t.2 == SEC_DOCK) {
            let at = Found { title, section }
                .names()
                .find_map(|n| page::Page::place(&p, area, n));
            assert!(at.is_some_and(|r| r.h > 30.0), "{title}");
        }
        assert!(page::Page::place(&p, area, "Nothing").is_none());
    }

    #[test]
    fn finds_by_name_and_by_other_words() {
        assert_eq!(first("blue"), Some(("Bluetooth & devices", SEC_BLUETOOTH)));
        assert_eq!(first("hz"), Some(("Refresh rate", SEC_DISPLAY)));
        assert_eq!(first("wallp"), Some(("Wallpaper", SEC_PERSONAL)));
        assert_eq!(first("rotate wall").map(|f| f.1), Some(SEC_PERSONAL));
        assert_eq!(first("glass"), Some(("Aero-glass", SEC_GLASS)));
        assert!(find("night").iter().all(|f| f.section == SEC_NIGHT));
        // The section and its entry are the same thing: listed once.
        let named = find("night")
            .into_iter()
            .filter(|f| f.title == "Night light");
        assert_eq!(named.count(), 1);
        assert!(find("xyzzy").is_empty() && find("  ").is_empty());
    }

    #[test]
    fn finds_what_windows_settings_had() {
        for (q, section) in [
            ("vpn", SEC_VPN),
            ("proxy", SEC_VPN),
            ("hidden", SEC_WIFI),
            ("pair", SEC_BLUETOOTH),
            ("startup", SEC_STARTUP),
            ("do not disturb", SEC_NOTES),
            ("notifications", SEC_NOTES),
            ("language", SEC_REGION),
            ("keyboard layout", SEC_REGION),
            ("date format", SEC_REGION),
            ("antivirus", SEC_DEFENDER),
            ("netplwiz", SEC_USERS),
            ("credential", SEC_PASSWORDS),
            ("bitlocker", SEC_ENCRYPTION),
            ("quarantine", SEC_DEFENDER),
            ("camera", SEC_CAMERAS),
            ("camera access", SEC_PERMISSIONS),
            ("uac", SEC_PRIVACY),
            ("privacy", SEC_PRIVACY),
            ("services", SEC_BACKGROUND),
            ("windows search", SEC_BACKGROUND),
            ("sysmain", SEC_BACKGROUND),
            ("dns", SEC_NETWORK),
            ("static ip", SEC_NETWORK),
            ("hotspot", SEC_NETWORK),
            ("map network drive", SEC_SHARING),
            ("firewall", SEC_FIREWALL),
            ("port", SEC_FIREWALL),
            ("remote desktop", SEC_REMOTE),
            ("pppoe", SEC_VPN),
            ("wifi password", SEC_WIFI),
            ("change password", SEC_ACCOUNT),
            ("themes", SEC_THEMES),
            ("screen saver", SEC_SAVER),
            ("sound scheme", SEC_SOUNDS),
            ("text size", SEC_ACCESS),
            ("change only the text size", SEC_ACCESS),
            ("title bar font", SEC_ACCESS),
            ("swift pair", SEC_BLUETOOTH),
            ("custom scaling", SEC_DISPLAY),
            ("menu show delay", SEC_COMPUTER),
            ("time zone automatically", SEC_TIME),
            ("recently opened items", SEC_PRIVACY),
            ("magnifier", SEC_ACCESS),
            ("brightness", SEC_DISPLAY),
            ("calibrate", SEC_DISPLAY),
            ("cleartype", SEC_DISPLAY),
            ("hibern", SEC_POWER),
            ("advanced power", SEC_POWER),
            ("currency", SEC_REGION),
            ("time server", SEC_TIME),
            ("quiet hours", SEC_NOTES),
            ("balance", SEC_SOUND),
            ("narrator", SEC_ACCESS),
            ("rgb", SEC_LIGHTING),
            ("windows features", SEC_FEATURES),
            ("defrag", SEC_STORAGE),
            ("game mode", SEC_GAMING),
            ("uninstall an update", SEC_UPDATE),
            ("lock screen", SEC_LOCK),
            ("desktop icons", SEC_DESKTOP),
            ("num lock", SEC_TYPING),
            ("clipboard", SEC_TYPING),
            ("developer mode", SEC_DEVELOPER),
            ("sudo", SEC_DEVELOPER),
            ("cameras", SEC_CAMERAS),
            ("indexing options", SEC_INDEX),
            ("odbc", SEC_TOOLS),
            ("device manager", SEC_TOOLS),
            ("power mode", SEC_POWER),
            ("passkeys", SEC_PASSWORDS),
            ("live captions", SEC_ACCESS),
            ("reverse wheel", SEC_INPUT),
            ("change when the computer sleeps", SEC_POWER),
            ("view event logs", SEC_TOOLS),
            ("fan speed", SEC_FANS),
            ("intake", SEC_FANS),
            ("power plan maker", SEC_PLANS),
            ("core parking", SEC_PLANS),
            ("color picker", SEC_DOCK),
        ] {
            assert!(find(q).iter().any(|f| f.section == section), "{q}");
            assert_eq!(first(q).map(|f| f.1), Some(section), "{q}: {:?}", first(q));
        }
    }

    #[test]
    fn finds_what_people_type() {
        for (q, section) in [
            ("ram", SEC_SYSTEM), // not "programs"
            ("wifi", SEC_WIFI),
            ("monitor", SEC_DISPLAY),
            ("monitors", SEC_DISPLAY),
            ("2 monitors", SEC_DISPLAY),
            ("password", SEC_PASSWORDS),
            ("printer", SEC_PRINTERS),
            ("screensaver", SEC_SAVER),
            ("factory reset", SEC_RECOVERY),
            ("never sleep", SEC_POWER),
            ("text too small", SEC_ACCESS),
            ("startup programs", SEC_STARTUP),
            ("pc name", SEC_COMPUTER),
            ("pin", SEC_ACCOUNT),
            ("ncpa.cpl", SEC_NETWORK),
            ("devmgmt.msc", SEC_TOOLS),
            // Typed wrong.
            ("bluetoth", SEC_BLUETOOTH),
            ("blutooth", SEC_BLUETOOTH),
            ("wallpapper", SEC_PERSONAL),
        ] {
            assert_eq!(first(q).map(|f| f.1), Some(section), "{q}: {:?}", first(q));
        }
        assert!(find("xyzzy plugh").is_empty());
    }

    #[test]
    fn knows_what_is_misspelled() {
        for w in ["sond", "soundd", "sounf", "osund", "sound"] {
            assert!(misspelled("sound", w), "{w}");
        }
        for w in ["son", "sonud2", "ground", "", "sonnd2"] {
            assert!(!misspelled("sound", w), "{w}");
        }
    }
}
