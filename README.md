# DeskHopper

DeskHopper is a lightweight, background utility for Windows 10/11 that enhances your virtual desktop workflow. It allows you to quickly jump to a specific virtual desktop and move your active windows to another desktop using global hotkeys. It also remembers the last active window on each desktop and attempts to focus it upon switching. It lives in the system tray next to the clock.

## ✨ Features

* **Switch Virtual Desktops**: Instantly switch to virtual desktops 1 through 10.
    * `Right Ctrl + 1` to `Right Ctrl + 9` for desktops 1-9.
    * `Right Ctrl + 0` for desktop 10.
* **Move Active Window to Virtual Desktop**: Seamlessly move your currently focused window to a specific virtual desktop.
    * `Right Ctrl + Shift + 1` to `Right Ctrl + Shift + 9` to move the window to desktops 1-9.
    * `Right Ctrl + Shift + 0` to move the window to desktop 10.
* **Pin / Unpin Window (on all desktops)**: `Ctrl + Alt + Up` (or `Ctrl + Alt + W`) toggles the focused window so it stays visible on every virtual desktop.
* **Smart Focus**: Remembers the last active window on each desktop and attempts to restore focus to it when you switch back.
* **System Tray**: Runs in the background with a tray icon next to the clock. Left-click it (or use the menu) to open Settings, or use the menu to open **About** or **Quit**.
* **Instant Switch**: Windows has no setting for "desktop switch only", so when jumping with `Ctrl + <Number>` DeskHopper briefly turns off the *Animate controls and elements inside windows* flag around the switch and restores it immediately. The slide animation is skipped while every other animation (including web/UI) stays on, and your Performance Options setting is never changed permanently.
* **Headless Background Operation**: Runs silently in the background with no main window and minimal memory footprint.
* **Move Window to Previous / Next Desktop**: `Ctrl + Alt + Left/Right` moves the focused window one desktop left/right (wraps around).
* **Next / Previous Desktop**: `Ctrl + Win + Left/Right` switches instantly (no slide animation) and wraps around. The shell reserves this combination, so it is handled by a low-level keyboard hook rather than `RegisterHotKey`.
* **Single Instance**: Launching a second copy just reports that DeskHopper is already running.
* **Desktop Creation**: If a target desktop for switching or moving a window doesn't exist, DeskHopper will create the necessary desktops up to the target number.

## 🚀 Getting Started

### Prerequisites

* **Windows 10/11**
* **Rust Toolchain**: Install from [rustup.rs](https://rustup.rs/).
* **Visual Studio Build Tools**: Required for compiling. Ensure the "Desktop development with C++" workload is installed. You can install it via the Visual Studio Installer or using Winget:
    ```powershell
    winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.NativeDesktop --includeRecommended"
    ```
    (If you are on an ARM64 Windows device, ensure the ARM64 C++ tools are included).

### Building from Source

1.  **Clone the repository** (replace with your actual repository URL if you have one):
    ```bash
    git clone <your-repository-url>
    cd deskhopper 
    ```
    If you don't have a repository yet, simply navigate to the directory where you have the source code.

2.  **Build the application**:
    ```bash
    cargo build --release
    ```

3.  **Locate the executable**:
    The compiled executable will be found at `target/release/deskhopper.exe`.

### Running DeskHopper

1.  Navigate to the `target/release/` directory.
2.  Run `deskhopper.exe` — it starts in the background with a **tray icon** next to the clock. Hotkeys are active immediately. Left-click the tray icon to open Settings, or right-click for **Settings / About / Quit**.

### Settings

The Settings window opens from the tray icon (left-click, or **Settings** in the right-click menu). It shows the hotkeys and offers an optional Windows tweak:

* **Cycle windows on `Win+Number`** (instead of the preview popup): the window shows the exact command, lets you **copy** it, and has **Enable** / **Disable** buttons that apply it directly.
* **About**: shows the version and hotkey summary.
* The registry change (`LastActiveClick`) takes effect after restarting Explorer or logging off/back on — no automatic restart is performed.

### Hotkeys

* **Go to Desktop X**: `Ctrl + <Number>` (where `0` maps to desktop 10)
* **Move Active Window to Desktop X**: `Ctrl + Shift + <Number>` (where `0` maps to desktop 10)
* **Move Window to Previous / Next Desktop**: `Ctrl + Alt + Left/Right` (wraps around)
* **Next / Previous Desktop**: `Ctrl + Win + Left/Right` (wraps around, instant — no slide animation)
* **Toggle Window on All Desktops (pin/unpin)**: `Ctrl + Alt + Up` (or `Ctrl + Alt + W`)

`Ctrl + Win + Left/Right` uses a low-level keyboard hook. The other hotkeys use `RegisterHotKey` and therefore keep working even when an elevated window (e.g. Task Manager) has focus; the arrow switch cannot, and falls back to Windows' animated switch in that case.

### Restarting DeskHopper

DeskHopper runs headless in the tray, so to restart it after an update, use this PowerShell one-liner (it detects the running binary's location automatically):

```powershell
$p = Get-Process deskhopper -ErrorAction SilentlyContinue
if ($p) { $exe = $p.Path; $p | Stop-Process -Force; Start-Sleep 1; Start-Process $exe }
```

### Running at Startup

To have DeskHopper start automatically when Windows boots up:

1.  Press `Win + R` to open the Run dialog.
2.  Type `shell:startup` and press Enter. This will open your Startup folder.
3.  Create a shortcut to `deskhopper.exe` (from your `target/release/` folder). No arguments are needed.
4.  Place this shortcut into the Startup folder.

### No Administrator / UAC Required

DeskHopper does **not** need elevation. `Ctrl + <Number>`, `Ctrl + Shift + <Number>`, `Ctrl + Alt + Left/Right` and `Ctrl + Alt + Up/W` are registered through the standard `RegisterHotKey` API, which the system delivers regardless of which window has focus — including elevated windows — with no UAC prompt and no scheduled task to be removed by antivirus or policy.

The single exception is the instant desktop switch on `Ctrl + Win + Left/Right`: that combination is reserved by the shell, so it needs the low-level keyboard hook. Because of User Interface Privilege Isolation (UIPI), a non-elevated hook cannot see keys while an **elevated** window (e.g. Task Manager) has focus; while such a window is focused, Windows' own animated switch takes over. Smart Focus therefore never brings an elevated window to the foreground, so switching to a desktop containing Task Manager does not silently disable the arrow hotkeys.

## ⚙️ Configuration

* **Icon**: Place `icon.ico` in the project root before building — it is embedded as the executable's icon.
* **Hotkeys**: Hotkey combinations are defined in `src/main.rs` in `register_hotkeys`. Modify the source and recompile to change them.
* **Tray icon**: Loaded from `icon.ico` (embedded in the executable). Clicking the tray icon opens Settings.

## 🐛 Troubleshooting

* **Linker Errors during build (`link.exe` not found)**: This usually means the Visual Studio Build Tools (Desktop development with C++) are not installed correctly or not found in your PATH. Ensure they are installed and try restarting your terminal or computer.
* **Hotkeys Not Working**:
    * Ensure DeskHopper is running (check the tray icon next to the clock, or Task Manager for `deskhopper.exe`).
    * Check for conflicts with other applications that might be using the same global hotkeys. A conflict is logged and does not crash the app.
    * `Ctrl + Win + Left/Right` cannot override an **elevated** focused window while DeskHopper runs non-elevated (Windows UIPI limitation); the `RegisterHotKey` hotkeys are unaffected.
* **Tray icon missing**: Explorer sometimes hides new tray icons; click the little `^` arrow in the taskbar to find DeskHopper and optionally pin it.

## 🤝 Contributing

Contributions are welcome! If you'd like to contribute, please feel free to fork the repository, make your changes, and submit a pull request. You can also open issues for bugs or feature requests.

