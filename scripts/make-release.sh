#!/bin/sh
# Builds the phone release tarball: TapoCtrl-Linux-<version>-aarch64-alpine.tar.gz
# (tapoctrl, icon, desktop entry, install.sh).
set -eu
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sh scripts/build-phone.sh --release
R=target/release-pkg/TapoCtrl-Linux-$V-aarch64-alpine
rm -rf "$R"; mkdir -p "$R"
cp target/aarch64-unknown-linux-musl/release/tapoctrl "$R/"
cp data/com.vknxworks.TapoCtrl.desktop data/com.vknxworks.TapoCtrl.metainfo.xml data/icons/com.vknxworks.TapoCtrl.png LICENSE "$R/"
cat > "$R/install.sh" <<'INST'
#!/bin/sh
# Installs TapoCtrl for the current user (no root). Run on the phone:  sh install.sh
# Needs: gtk4.0 libadwaita gnome-keyring libssl3 gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav gst-plugins-rs-gtk4
#   sudo apk add gtk4.0 libadwaita gnome-keyring libssl3 gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav gst-plugins-rs-gtk4
set -eu
cd "$(dirname "$0")"
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
install -m 755 tapoctrl ~/.local/bin/
sed "s#^Exec=tapoctrl#Exec=$HOME/.local/bin/tapoctrl#" com.vknxworks.TapoCtrl.desktop > ~/.local/share/applications/com.vknxworks.TapoCtrl.desktop
install -m 644 com.vknxworks.TapoCtrl.png ~/.local/share/icons/hicolor/256x256/apps/
pkill -x tapoctrl 2>/dev/null || true
gtk4-update-icon-cache -q -t -f ~/.local/share/icons/hicolor 2>/dev/null || true
update-desktop-database -q ~/.local/share/applications 2>/dev/null || true
echo "TapoCtrl installed. Open it from the app grid."
INST
chmod +x "$R/install.sh"
tar -czf "$R.tar.gz" -C target/release-pkg "$(basename "$R")"
sha256sum "$R.tar.gz" | sed 's# .*/#  #' > "$R.tar.gz.sha256"
echo "$R.tar.gz"
