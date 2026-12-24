[English](README.md) | [Español](README.es.md)

# DualZoom

**Trackpad pinch-to-zoom for your mouse**

DualZoom is an open-source Windows desktop utility that replicates the smooth optical pinch-to-zoom gesture of a Windows Precision Touchpad using a conventional mouse wheel, without interfering with native `Ctrl + Wheel` (discrete zoom) or `Shift + Wheel` (horizontal scrolling).

---

## Features

* **Default trigger:** `Left Alt + Mouse Wheel` (excludes `AltGr` so international keyboard layouts continue to work normally, and suppresses menu-bar activation when releasing `Alt` using the unassigned virtual key `0xE8`).
* **Optional triggers:** Side buttons (`xbutton1`, `xbutton2`), right mouse button (`rmb`, preserving normal right-click and right-drag), and `ctrl_shift`.
* **Smooth continuous zoom:** Logarithmic zoom scaling (`sensitivity`), frame-rate-independent exponential smoothing (`smoothing_ms`), configurable release timeout (`gesture_timeout_ms`), optional zoom inversion (`invert_zoom`), and automatic re-pinch for continuous travel.
* **Automatic backend selection (`backend = auto`):**
  * On **Windows 11 24H2+**, DualZoom uses `CreateSyntheticPointerDevice2` (`PT_TOUCHPAD` with `SDCO_TOUCHPAD_GESTURE_ONLY`), emulating a real Precision Touchpad.
  * On **Windows 10 (1809+) and Windows 11 < 24H2**, DualZoom automatically falls back to `CreateSyntheticPointerDevice` (`PT_TOUCH`).
* **Application exclusions (`excluded_apps`):** Disables capture automatically when hovering over listed executables (defaults include `acad.exe, blender.exe, sketchup.exe`).
* **System tray, OSD & native settings:** Runs quietly in the system tray with light/dark theme-aware and DPI-aware icons (showing active vs. paused state), optional click-through on-screen indicator (OSD) when pausing or resuming, right-click menu, double-click to open native settings, middle-click to pause/resume, hot-reloadable configuration, autostart (`HKCU\...\Run`), and embedded English/Spanish UI with automatic OS language detection.
* **Diagnostic mode (`--diagnose`):** Reports Windows version, storage mode (`installed` / `portable`), process integrity/UIPI state, active monitor DPI, backend availability, and effective configuration.

---

## Installation

DualZoom installs **per user** into `%LocalAppData%\Programs\DualZoom` without requiring Administrator privileges.

1. Download `DualZoom-<version>-x64-setup.exe` (or `arm64-setup.exe`) from [GitHub Releases](https://github.com/billorean/DualZoom/releases).
2. Run the installer. Your settings are stored in `%APPDATA%\DualZoom\config.ini`.
3. Uninstalling removes the binary, Start Menu shortcut, and autostart registry entry cleanly.

Portable archives (`DualZoom-<version>-x64-portable.zip` and `arm64-portable.zip`) are also published alongside `SHA256SUMS.txt`. They include a `portable` marker file next to `dualzoom.exe` so `config.ini` is stored in the same folder instead of `%APPDATA%\DualZoom` (extract to a writable user folder; the Registry is not modified unless you explicitly enable *Start with Windows*).

---

## Configuration

You can configure DualZoom either from the tray menu (**Settings...**) or by editing `config.ini` (`%APPDATA%\DualZoom\config.ini`, or next to `dualzoom.exe` in portable mode) directly and clicking **Reload configuration**.

```ini
[general]
language = auto                # auto | es | en
autostart = false
pause_hotkey = Ctrl+Alt+Z      # leave empty to disable
show_osd = true                # on-screen indicator on pause/resume

[zoom]
trigger = alt                  # alt (Left Alt) | xbutton1 | xbutton2 | rmb | ctrl_shift
backend = auto                 # auto | touchpad | touch
sensitivity = 1.00             # 0.1 to 5.0
smoothing_ms = 80              # 0 to 500
gesture_timeout_ms = 250       # 50 to 2000
invert_zoom = false

[apps]
excluded_apps = acad.exe, blender.exe, sketchup.exe
fallback_apps =                # reserved for v1.x (Ctrl + micro-delta WM_MOUSEWHEEL)

[updates]
check_updates = false          # planned for v1.x (passive WinHTTP check)
```

### Command-line options

```text
dualzoom [options]
  --minimized                       Start quietly in the system tray (used by autostart)
  --diagnose                        Print environment, DPI, UIPI, backend, and config diagnostics
  --backend <auto|touchpad|touch>   Temporarily override the injection backend
  --verbose, -v                     Log worker state transitions to the parent console
  --version, -V                     Show version
  --help, -h                        Show help
```

---

## Known Limitations

DualZoom operates strictly in user mode using documented Win32 APIs and has concrete platform boundaries that are worth knowing up front:

1. **Windows 11 24H2+ (`PT_TOUCHPAD`) vs. Windows 10 / Windows 11 < 24H2 (`PT_TOUCH`):**
   * `CreateSyntheticPointerDevice2` (`PT_TOUCHPAD`) was introduced in Windows 11 24H2. On supported systems, gestures go through the Precision Touchpad pipeline and work cleanly even over web video players and PWAs.
   * On Windows 10 and Windows 11 versions prior to 24H2, DualZoom falls back to `PT_TOUCH` (synthetic touchscreen input). Because browsers deliver `PT_TOUCH` as DOM touchscreen events (`touchstart` / `touchend`), web apps with custom touch handlers can intercept them—for example, zooming directly over the YouTube `<video>` container may be blocked or trigger ±10 s double-tap seek, and YouTube Music PWA thumbnails may interpret quick gestures as play/pause taps.
2. **Elevated windows (UIPI):**
   * Because DualZoom installs per user without a commercial code-signing certificate (`uiAccess="true"`), Windows User Interface Privilege Isolation (UIPI) prevents zoom injection into windows running as Administrator (e.g., Task Manager, elevated terminals, or elevated CAD sessions).
   * DualZoom automatically detects and bypasses elevated/protected windows in the mouse hook so normal clicks, right-drag, and scrolling continue to work undisturbed.
   * Running `dualzoom --diagnose` explicitly reports if the foreground or hovered window is blocked by UIPI.
   * If you explicitly need zoom over elevated windows, you can create an elevated task in Windows **Task Scheduler** (*Run with highest privileges*) pointing to `%LocalAppData%\Programs\DualZoom\dualzoom.exe --minimized`. DualZoom never requests elevation automatically.
3. **Mouse button triggers and push-to-talk:**
   * When using `trigger = xbutton1`, `xbutton2`, or `rmb`, DualZoom suppresses the button-down event until release or wheel rotation to prevent unintended back/forward navigation or context menus. This breaks hold-to-activate actions such as *push-to-talk* in Discord, VoIP apps, or games.
   * Add affected programs to `excluded_apps` or use a keyboard modifier trigger (`alt` or `ctrl_shift`) instead.
4. **Antivirus and SmartScreen warnings:**
   * Unsigned executables that install a low-level mouse hook (`WH_MOUSE_LL`) and synthesize pointer input can occasionally trigger heuristic warnings in Windows SmartScreen or third-party antivirus software.
   * To minimize false positives, DualZoom does **not** install a global keyboard hook (`WH_KEYBOARD_LL`), does **not** use executable packers (such as UPX), and does **not** download or overwrite binaries automatically. Official release installers and portable zips are compiled transparently in GitHub Actions with published `SHA256SUMS.txt` hashes.
5. **Classic Win32 applications without gesture support:**
   * Applications that ignore Windows touch/touchpad gestures (such as SumatraPDF or older Win32 tools) only respond to classic `Ctrl + WM_MOUSEWHEEL`. Per-app micro-delta fallback (`fallback_apps`) is planned for v1.x.

---

## Technical Overview & Building from Source

DualZoom is written in Rust (`edition = "2024"`) with `windows-sys` as its sole crate dependency (no async runtimes, HTTP frameworks, serialization libraries, or external GUI toolkits). Platform-independent logic (state machine, logarithmic physics, `.ini` parser, app filters, and i18n) lives in `src/core/`, separated from Win32 hooks, injection, and tray UI in `src/platform/windows/`.

```powershell
# Run unit and Win32 RAII lifecycle tests
cargo test

# Build optimized release binary
cargo build --release
```

To build the per-user installer locally (requires [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```powershell
iscc /DMyAppVersion=1.1.0 /DMyArch=x64 installer\dualzoom.iss
```

---

## Development Note

DualZoom was conceived and tested to solve a daily desktop workflow need and developed with AI assistance. All releases are built transparently from source via GitHub Actions with automated tests; code reviews, bug reports, and pull requests—especially around Win32 FFI and ARM64 testing—are welcome.

---

## License

DualZoom is free software licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE) for full terms.
