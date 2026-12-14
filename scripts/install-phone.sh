#!/bin/sh
# Build TapoCtrl for the phone here, then install it into the phone user's ~/.local
# (no root needed): binary, app-grid entry and icon.
#   PHONE=user@172.16.42.1 scripts/install-phone.sh
set -eu
cd "$(dirname "$0")/.."
PHONE="${PHONE:-user@172.16.42.1}"
SSH_OPTS="${SSH_OPTS:-}"
PROFILE="${PROFILE:-release}"
sh scripts/build-phone.sh --profile "$PROFILE"
tar -cf - -C target/aarch64-unknown-linux-musl/"$PROFILE" tapoctrl -C "$PWD/data" com.vknxworks.TapoCtrl.desktop -C "$PWD/data/icons" com.vknxworks.TapoCtrl.png |
ssh $SSH_OPTS "$PHONE" 'set -e
  d=$(mktemp -d); tar -xf - -C "$d"
  mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
  install -m 755 "$d/tapoctrl" ~/.local/bin/tapoctrl
  sed "s#^Exec=tapoctrl#Exec=$HOME/.local/bin/tapoctrl#" "$d/com.vknxworks.TapoCtrl.desktop" > ~/.local/share/applications/com.vknxworks.TapoCtrl.desktop
  install -m 644 "$d/com.vknxworks.TapoCtrl.png" ~/.local/share/icons/hicolor/256x256/apps/
  # A running instance keeps the old binary: close it.
  pkill -x tapoctrl 2>/dev/null || true
  rm -rf "$d"
  gtk4-update-icon-cache -q -t -f ~/.local/share/icons/hicolor 2>/dev/null || true
  update-desktop-database -q ~/.local/share/applications 2>/dev/null || true
  echo "installed: ~/.local/bin/tapoctrl"'
