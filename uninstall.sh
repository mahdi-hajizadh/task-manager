#!/usr/bin/env bash
set -euo pipefail

EXT_UUID="task-manager-panel@mahdi-hajizadh"

if command -v gnome-extensions >/dev/null 2>&1; then
    gnome-extensions disable "$EXT_UUID" >/dev/null 2>&1 || true
fi

rm -f "$HOME/.local/bin/rust-task-manager"
rm -f "$HOME/.local/share/applications/rust-task-manager.desktop"
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/rust-task-manager.svg"
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/rust-task-manager-symbolic.svg"
rm -f "$HOME/.config/autostart/rust-task-manager-tray.desktop"
rm -rf "$HOME/.local/share/gnome-shell/extensions/$EXT_UUID"

echo "Uninstalled System Task Manager and its GNOME top-bar extension."
