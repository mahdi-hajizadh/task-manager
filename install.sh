#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
AUTOSTART_DIR="$HOME/.config/autostart"
EXT_UUID="task-manager-panel@mahdi-hajizadh"
EXT_DST="$HOME/.local/share/gnome-shell/extensions/$EXT_UUID"

export PATH="$HOME/.cargo/bin:$PATH"

if ! command -v npm >/dev/null 2>&1; then
    echo "Error: npm (Node.js 20+) is required. Install Node.js first." >&2
    exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
    echo "Error: cargo (Rust toolchain) is required. Install Rust via https://rustup.rs/." >&2
    exit 1
fi

if [ ! -d "$SCRIPT_DIR/node_modules" ]; then
    echo "==> Installing frontend dependencies..."
    (cd "$SCRIPT_DIR" && npm ci --legacy-peer-deps)
fi

echo "==> Building React/Tailwind UI & Tauri v2 release binary + .deb package..."
(cd "$SCRIPT_DIR" && npm run build && npx tauri build --bundles deb)

echo "==> Installing binary to $BIN_DIR/rust-task-manager..."
mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"
install -m 755 "$SCRIPT_DIR/src-tauri/target/release/rust-task-manager" "$BIN_DIR/rust-task-manager"

echo "==> Installing icons and desktop launcher..."
install -m 644 "$SCRIPT_DIR/assets/rust-task-manager.svg" "$ICON_DIR/rust-task-manager.svg"
install -m 644 "$SCRIPT_DIR/assets/rust-task-manager-symbolic.svg" "$ICON_DIR/rust-task-manager-symbolic.svg"

sed "s|%h|$HOME|g" "$SCRIPT_DIR/assets/rust-task-manager.desktop" > "$APP_DIR/rust-task-manager.desktop"
chmod 644 "$APP_DIR/rust-task-manager.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi

if command -v gnome-shell >/dev/null 2>&1; then
    echo "==> Installing native GNOME Shell top-bar Control Center extension ($EXT_UUID)..."
    mkdir -p "$EXT_DST/icons"
    install -m 644 "$SCRIPT_DIR/gnome-extension/$EXT_UUID/metadata.json" "$EXT_DST/metadata.json"
    install -m 644 "$SCRIPT_DIR/gnome-extension/$EXT_UUID/stylesheet.css" "$EXT_DST/stylesheet.css"
    install -m 644 "$SCRIPT_DIR/gnome-extension/$EXT_UUID/extension.js" "$EXT_DST/extension.js"
    install -m 644 "$SCRIPT_DIR/gnome-extension/$EXT_UUID/icons/task-manager-symbolic.svg" "$EXT_DST/icons/task-manager-symbolic.svg"

    if command -v gnome-extensions >/dev/null 2>&1; then
        gnome-extensions enable "$EXT_UUID" >/dev/null 2>&1 || true
    fi
else
    echo "==> Enabling System Tray autostart ($AUTOSTART_DIR)..."
    mkdir -p "$AUTOSTART_DIR"
    cat > "$AUTOSTART_DIR/rust-task-manager-tray.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=System Control Center Tray
Exec=$BIN_DIR/rust-task-manager --tray
Icon=rust-task-manager
X-GNOME-Autostart-enabled=true
EOF
fi

DEB_FILE="$(ls -1 "$SCRIPT_DIR"/src-tauri/target/release/bundle/deb/*.deb 2>/dev/null | head -n 1 || true)"

echo ""
echo "Installation complete!"
echo "  • App launcher:      System Task Manager (Ubuntu Applications menu)"
echo "  • Control Center:    $BIN_DIR/rust-task-manager --panel"
echo "  • Full Monitor:      $BIN_DIR/rust-task-manager"
echo "  • Top-bar Tray now:  $BIN_DIR/rust-task-manager --tray &"
if [ -n "$DEB_FILE" ]; then
    echo "  • Ubuntu .deb pkg:   $DEB_FILE"
fi
if command -v gnome-shell >/dev/null 2>&1; then
    echo "  • GNOME Top-Bar Popover installed at: $EXT_DST"
    echo "    (On Wayland, log out & log back in once, then run: gnome-extensions enable $EXT_UUID)"
fi
