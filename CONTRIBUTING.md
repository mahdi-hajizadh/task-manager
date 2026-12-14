# Contributing to Rust System Task Manager

Thank you for your interest in contributing! Bug reports, hardware compatibility notes (especially for different Linux laptops, GPUs, and `hwmon` chips), and pull requests are all welcome.

## Development Setup (Linux)

1. Install the required system packages (Ubuntu/Debian):
   ```bash
   sudo apt update
   sudo apt install -y build-essential pkg-config \
     libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
     libxkbcommon-dev libgtk-3-dev
   ```
2. Install Rust via [rustup](https://rustup.rs/).
3. Fork and clone the repository, then create a feature branch from `dev` (or `main`):
   ```bash
   git checkout -b feat/my-improvement
   ```

## Checks Before Opening a Pull Request

Please make sure the following commands pass with zero errors or warnings:

```bash
cargo fmt --check
cargo test
cargo build --release
```

## Reporting Hardware Telemetry Issues

If a sensor, GPU, or fan control does not show up on your Linux system, please include the following read-only outputs in your issue (no personal data):
- Kernel version (`uname -r`) and distribution
- GPU list (`lspci -D | grep -Ei 'vga|3d|display'`)
- `hwmon` chip names (`for d in /sys/class/hwmon/hwmon*; do echo "$d: $(cat $d/name)"; done`)
