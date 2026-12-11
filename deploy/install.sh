#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release

mkdir -p "$HOME/.local/bin" \
         "$HOME/.local/share/applications" \
         "$HOME/.local/share/icons/hicolor/scalable/apps" \
         "$HOME/.config/systemd/user"

ln -sf "$ROOT/target/release/mymail" "$HOME/.local/bin/mymail"
install -Dm644 "$ROOT/deploy/mymail.svg" "$HOME/.local/share/icons/hicolor/scalable/apps/mymail.svg"
sed "s|/home/shake/.local/bin/mymail|$HOME/.local/bin/mymail|g" "$ROOT/deploy/mymail.desktop" \
  > "$HOME/.local/share/applications/mymail.desktop"
install -Dm644 "$ROOT/deploy/mymail-daemon.service" "$HOME/.config/systemd/user/mymail-daemon.service"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$HOME/.local/share/applications" >/dev/null 2>&1 || true
fi

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user daemon-reload >/dev/null 2>&1 || true
  systemctl --user enable --now mymail-daemon.service >/dev/null 2>&1 || true
  systemctl --user restart mymail-daemon.service >/dev/null 2>&1 || true
fi

echo "Installed mymail -> $HOME/.local/bin/mymail"
echo "Desktop entry -> $HOME/.local/share/applications/mymail.desktop"
echo "User service -> $HOME/.config/systemd/user/mymail-daemon.service"
