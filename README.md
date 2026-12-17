# Rust System Task Manager & Hardware Monitor (Linux)

[![CI](https://github.com/mahdi-hajizadh/task-manager/actions/workflows/ci.yml/badge.svg)](https://github.com/mahdi-hajizadh/task-manager/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Platform: Linux](https://img.shields.io/badge/Platform-Linux-orange.svg)](#requirements-linux)

A lightweight, open-source, Linux-native desktop **Task Manager, Hardware Monitor & Control Center** written in **Rust + Tauri v2** with a **React / TypeScript / Tailwind CSS** glassmorphic interface, native **GNOME Shell** top-bar extension, and direct Linux `sysfs`/`procfs` telemetry (plus the legacy [`eframe` / `egui`](https://github.com/emilk/egui) frontend in `src/`).

---

## Screenshots

### Full Task Manager — Performance & Multi-GPU Charts
![System Monitor Performance View](docs/screenshots/performance.png)

### Temperatures & Fan Speed Control
![Temperatures and Fan Control View](docs/screenshots/sensors.png)

### Compact Control Center (`--panel`)
<p align="center">
  <img src="docs/screenshots/control-center.png" alt="Compact Control Center View" width="380" />
</p>

---

## Features

- **Live Summary Cards (Top Bar):**
  - **CPU:** Total utilization %, average/max frequency (MHz), and package/Tctl temperature (°C).
  - **Multi-GPU Support (NVIDIA + Intel + AMD Hybrid):** Dedicated summary card and live charts for **every** detected GPU:
    - **NVIDIA:** Usage %, temperature, VRAM used/total, core/max clock (MHz), fan %, and power draw (W) via `nvidia-smi`.
    - **Intel (`i915` / `xe`):** Live utilization % from `/sys/class/drm/card*/gt/gt0/rc6_residency_ms` (no root required) plus live & max core clock (`gt_act_freq_mhz` / `gt_RP0_freq_mhz`).
    - **AMD (`amdgpu`):** Busy %, VRAM, temperature, fan %, power draw, and DPM clock via DRM + `hwmon` sysfs.
  - **RAM & Swap:** Used/total capacity and live utilization %.
  - **Storage / ROM:** Root disk capacity %, live active/busy % and real Read/Write throughput (MB/s) directly from `/proc/diskstats`, plus drive temperatures (`nvme` / `drivetemp`).
  - **Network:** Live Download / Upload speeds and cumulative totals.
  - **Battery:** Charge level %, health % (`full / design`), power draw (W), charge limit threshold, cycle count, manufacturer, and model via `/sys/class/power_supply`.

- **Interactive Process Manager (`Processes` tab):**
  - Real-time search by process name, PID, or status.
  - Click-to-sort columns (PID, Name, CPU %, Memory, Disk I/O rate in B/s–MB/s, Status).
  - Selected process inspector showing executable path, command line, uptime, and cumulative Disk R/W.
  - Safe two-step **End Task (`SIGTERM`)** and **Force Kill (`SIGKILL`)** controls (works even while paused).

- **Real-Time Performance Graphs (`Performance` tab):**
  - 60-sample rolling line charts for CPU usage & temperature, **every GPU** (Usage/VRAM + Temperature or Core Clock), RAM, Disk I/O throughput, Storage Active Busy %, and Network throughput.
  - Per-core CPU utilization bars.
  - Missing sensors render cleanly as `N/A` instead of flat `0.0` lines.

- **Temperatures & Fan Speed Control (`Temperatures & Fans` tab):**
  - Direct Linux `/sys/class/hwmon` temperature sensor table with chip names, category filters (CPU, GPU, Storage, Motherboard/Wi-Fi, Other), thermal gauges, and Max/Critical limits.
  - **Interactive Fan Speed Slider:**
    - Continuous **0–100% PWM slider** + Auto/Max buttons on systems exposing writable `pwm<N>` channels.
    - Unified **discrete firmware speed slider** (`Quiet → Balanced → Performance → Full Speed 100%`) combining `/sys/class/platform-profile` and `hwmon` `pwm<N>_enable` on laptops whose EC/BIOS exposes discrete fan levels (e.g. ASUS Vivobook).
    - Uses Ubuntu/Linux native Polkit (`pkexec`) privilege elevation when not running as root, with strict sysfs path & value validation.

- **Detailed Hardware Info (`Hardware Info` tab):**
  - Copyable monospace reports across 8 sub-tabs: **OS**, **CPU**, **RAM**, **GPU**, **Disk / ROM**, **Network**, **Battery**, and **Users**.

- **macOS-Style Control Center & Top-Bar Integration:**
  - **Native GNOME Shell Top-Bar Popover Extension** (`gnome-extension/task-manager-panel@mahdi-hajizadh`, GNOME 45–50): places an icon in the top bar; left-clicking opens a Control Center popover anchored directly beneath the icon with live CPU, Dual-GPU, RAM, Storage/ROM, Battery, Fan Speed Slider, and launch buttons.
  - **Built-in System Tray Icon (`--tray`):** cross-desktop StatusNotifierItem (`ksni`) top-bar icon with live metrics, quick Fan Speed submenu, and 1-click Control Center / Full View launch (works on Ubuntu AppIndicators, KDE Plasma, Fedora, Arch).
  - **Compact Control Center Mode (`--panel`):** sleek macOS-style dark rounded tile view with 1-click toggle to the Full Task Manager.
  - **One-Command Desktop Installer (`./install.sh`):** installs the binary, app icon, Ubuntu Applications menu launcher, and GNOME Shell extension.

- **UI Controls & Themes:**
  - 3 built-in macOS-inspired themes (**Midnight**, **Obsidian**, **Light**) persisted in `localStorage`.
  - Adjustable refresh interval (`1s`, `2s`, `5s`), Pause/Resume toggle, manual Hardware Refresh, explicit **Hide to Tray**, and single-instance window activation.

---

## Project Structure

```text
.
├── package.json       # React 18, TypeScript, Tailwind CSS, Vite, Tauri v2 CLI
├── ui/                # React + Tailwind macOS-style UI (Control Center & Full Monitor)
├── src-tauri/         # Tauri v2 Rust backend (IPC commands, async fan control, single-instance, tray)
│   └── src/
│       ├── main.rs        # CLI flags (--panel, --tray, --set-fan) & entry point
│       ├── lib.rs         # Tauri commands, dynamic AppIndicator tray, Unix socket single-instance
│       ├── models.rs      # Data models, multi-GPU rolling history, formatters
│       ├── hardware.rs    # Direct Linux telemetry (hwmon, DRM, nvidia-smi, diskstats, lsblk, pkexec fan control)
│       └── collector.rs   # Background telemetry thread with non-blocking fan worker & hide-pause
├── gnome-extension/   # Native GNOME Shell 45–50 macOS-style top-bar Control Center popover
├── assets/            # App SVG icon, monochrome top-bar icon, and .desktop launcher
├── install.sh         # Installs Tauri binary, icons, .desktop launcher, and GNOME Shell extension
├── uninstall.sh       # Cleanly removes all installed files
├── Cargo.toml & src/  # Legacy standalone eframe/egui + ksni build target
└── README.md
```

---

## Requirements (Linux)

### System Packages (Ubuntu / Debian)
```bash
sudo apt update
sudo apt install -y curl build-essential pkg-config \
  libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
  librsvg2-dev libssl-dev patchelf
```

### Node.js & Rust Toolchain
- **Node.js 20+** (`npm`) for the React/Tailwind UI and Tauri v2 CLI.
- **Rust stable** via [`rustup`](https://rustup.rs/):
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

### Optional Runtime Utilities
- `nvidia-smi` (NVIDIA proprietary driver) — NVIDIA GPU metrics.
- `lspci` (`pciutils`) & `lsblk` (`util-linux`) — GPU names and physical storage drive metadata.
- `pkexec` (`polkit`) — graphical administrator prompt for fan/thermal profile changes.
- `dmidecode` (requires root) — physical RAM stick slot/part details.

---

## Install as a Desktop App + Top-Bar Control Center

```bash
# Build & install binary, app icon, desktop launcher, and GNOME top-bar extension
./install.sh

# Uninstall everything cleanly
./uninstall.sh
```

After running `./install.sh`:
- **Try the top-bar tray icon immediately** (no logout needed):
  ```bash
  ~/.local/bin/rust-task-manager --tray &
  ```
- **Or open the macOS-style Control Center directly:**
  ```bash
  ~/.local/bin/rust-task-manager --panel
  ```
- **Native GNOME Shell Top-Bar Popover (anchored under the top-bar icon):** log out and log back in once on Wayland, then enable it with:
  ```bash
  gnome-extensions enable task-manager-panel@mahdi-hajizadh
  ```

---

## Build, Test & Run

```bash
# Install frontend dependencies & build UI
npm ci --legacy-peer-deps
npm run build

# Run Rust backend unit tests & Clippy lints (Tauri v2)
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

# Run Tauri v2 app in development mode
npx tauri dev

# Build release binary & Ubuntu .deb package
npx tauri build --bundles deb
```

---

## Notes on Fan Control

Linux exposes fan control capabilities based on what your motherboard or laptop Embedded Controller (EC) / BIOS provides:
- **Motherboards / laptops with writable `hwmon` `pwm<N>` files:** Full manual **0–100%** PWM slider control is enabled automatically.
- **Laptops with firmware-managed curves (e.g. ASUS Vivobook via `asus-nb-wmi`):** The slider snaps to the hardware-supported speed levels (`Quiet`, `Balanced`, `Performance`, `Full Speed 100%`) and updates both `pwm1_enable` and `platform-profile` atomically.

---

## Contributing

Contributions, bug reports, and hardware compatibility feedback are very welcome! Please see [CONTRIBUTING.md](CONTRIBUTING.md) for setup and PR guidelines.

## License

This project is licensed under the **MIT License** — see the [LICENSE](LICENSE) file for details.
