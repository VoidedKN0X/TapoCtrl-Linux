# TapoCtrl for Linux phones

A native GTK4/libadwaita version of [TapoCtrl](https://github.com/VoidedKN0X/TapoCtrl): control your
TP-Link Tapo plugs, bulbs and cameras on your home network, without the Tapo app and without TP-Link's
cloud, on Linux phones (postmarketOS/Alpine, Phosh). Written in Rust with the same local protocols as
the Android app (KLAP, the older securePassthrough, and HTTPS logins for cameras), with the Ctrl series
look. No Android runtime, no emulation, no web view. TapoCtrl talks only to your own devices on your
network, never to TP-Link or any other server, and has no telemetry.

## Install on your phone (postmarketOS / Alpine, aarch64)

Download `TapoCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/TapoCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita gnome-keyring libssl3
tar xzf TapoCtrl-Linux-*-aarch64-alpine.tar.gz && cd TapoCtrl-Linux-*-aarch64-alpine
sh install.sh
```

Open TapoCtrl, tap the card at the top and enter the email and password of the Tapo account your
devices were set up with (they're turned into hashes on the phone right away). Then tap **+** and
**Scan network**, and **Add** next to each device, or type a device's address. For a camera, TapoCtrl
first shows the fingerprint of the camera's certificate; tap **Trust and add** only on your own
network. Fingerprint unlock needs `fprintd`.

## Features

Everything TapoCtrl for Android does, on a Linux phone:

- **Your devices at a glance:** a grid or a list of every plug, bulb, strip, switch, hub and camera
  with its state and a big on/off button, and how many are on as one ring. It asks every device again
  when TapoCtrl opens or comes back, and when you pull down at the top.
- **Add by address or scan:** type a device's IP address, or scan your Wi-Fi subnet (TP-Link's local
  discovery broadcast plus a quick check of every address). Devices that change address are found
  again by their MAC address; a plug or bulb only moves to its new address after it proves there, with
  your account over KLAP, that it is the same device (cameras are checked by their certificate).
- **Works with Tailscale and other VPNs:** **Scan network** still finds your Wi-Fi with a VPN on, and
  **Scan a network range** scans a range you type (such as `192.168.1.0/24`, at most a /22, private
  ranges only) address by address through the VPN, with progress and **Stop**.
- **Lights:** brightness, colour temperature, hue and saturation on colour bulbs and light strips, the
  presets saved on the light, a strip's 17 built-in effects and a colour bulb's Party and Relax.
- **Energy** on plugs that measure it (P110, P115): power now, today's and this month's energy, time
  on today, and an estimated cost from the electricity price and currency you set.
- **Energy graphs:** today by the hour, the last 7 and 30 days by the day and the last 12 months by the
  month, from the plug's own memory, with the total, the highest bar and the cost. Tap a bar for its
  value; export the graph as a CSV file. Reading the history never changes anything on the plug.
- **Cameras** (C100, C200, C210 and others): privacy mode on or off, pan and tilt step by step and the
  positions saved on the camera, the camera's details and restart. All three camera logins of the
  Android app (TPAP/SPAKE2+, encrypt_type 3 and the older hashed login), over HTTPS trusting only the
  camera's own certificate after you confirmed its fingerprint. No live video, as on Android.
- **Older firmware:** plugs and bulbs without KLAP are reached with securePassthrough, picked by
  itself, but a device that has answered with KLAP is never switched to the older protocol.
- **Power strips** (P300) with a switch per socket, **wall switches and dimmers** (S500, S500D), and
  **hub sensors** read-only (temperature and humidity, contact, motion, buttons) with low-battery and
  offline marks.
- **Settings on the device:** the status light and auto-off (on or off, after how many minutes), what
  it does after a power cut (shown only), and **time on** today, in 7 and in 30 days.
- **Rooms and your own order:** put devices in rooms, show one room at a time, and arrange the list
  (kept on this phone only).
- **Rename** a device (saved on the device), **device info** (model, firmware, hardware, MAC, Wi-Fi
  network and signal, connection), and **firmware updates** the device fetches from TP-Link itself,
  with the download, install and restart followed on screen.
- **Never switches anything on its own:** opening, refreshing, scanning and adding only read. A device
  changes only when you tap its own control or confirm a firmware update or camera restart.
- **Your account stays on the phone:** only the hashes the devices check are kept, encrypted with a
  key in the keyring (gnome-keyring); the email is never stored, and the password only with "Keep the
  password for older firmware".
- **Settings file:** export the settings and device list and import them on another phone, in the
  Android app's file format (never your Tapo account, and never a camera certificate).
- **App lock** with its own PIN (PBKDF2 with a key in the keyring, growing waits after wrong PINs) and
  optional fingerprint unlock through fprintd; the device list is encrypted at rest.
- **Ctrl Tonal look**, as in TapoCtrl 0.14 for Android: every screen built from deep tones of one colour
  family (soft light ones in light mode), cards and settings lists as solid rounded blocks one tone above
  the background with icons in small tiles, how many devices are on in a glowing ring on Home, and the
  phone's own fonts (its monospace font for addresses, labels and figures). System, Light, Dark and Pure
  black themes. **Colour from wallpaper** (on by default) takes the tones from the phone's accent colour,
  otherwise from TapoCtrl's mint; **Reduce transparency** makes floating layers solid. Switches tick
  through feedbackd.
- English, Dutch, French and German following the phone's language.
- **A hidden easter egg**: switch the same device on and off five times within four seconds.

## Build

```sh
scripts/make-sysroot.sh                          # once: the phone's libraries (Alpine aarch64)
scripts/build-phone.sh --release                 # cross-build for the phone
PHONE=user@172.16.42.1 scripts/install-phone.sh  # build and install into the phone's ~/.local
scripts/make-release.sh                          # the release tarball
cargo build && cargo test                        # a quick check on a computer
```

All cryptography comes from the system's OpenSSL. The protocol code is checked by unit tests against
the known answers of the Android app's tests (RFC 9383, python-kasa, pytapo and the tapo crate).
`tools/mock-tapo` simulates a set of devices on 127.0.0.x (every protocol, both camera logins,
discovery, energy history, firmware updates) for testing without real devices: run it, then start
TapoCtrl with `TAPOCTRL_TEST_LOOPBACK=1 TAPOCTRL_TEST_HTTP_PORT=8080 TAPOCTRL_TEST_HTTPS_PORT=8443
TAPOCTRL_TEST_UDP_PORT=20002` (without that variable loopback addresses are refused like any other
non-private address; add `TAPOCTRL_TEST=1` so the test instance gets its own app id and keyring items and
never talks to a running TapoCtrl), or run `cargo test against_mock -- --ignored` with the mock on ports 18080,
18443 and 20002.

Translations come from the Android app's strings: `python3 -I scripts/i18n.py table . <TapoCtrl>/app/src/main/res`
(with `data/i18n/manual-*.json` for the Linux-only wording).

License: GPL-3.0-only, like TapoCtrl. Tapo is a trademark of TP-Link; TapoCtrl isn't made by or
affiliated with TP-Link.

Not possible on Phosh: **Hide in screenshots** and **Hide in recent apps** (apps can't hide themselves
from screenshots or the app switcher there; the switches are kept for exported settings files),
hiding other apps' floating windows over the PIN and account screens, confirming "Forgot PIN?" with
the phone's screen lock (TapoCtrl asks for a fingerprint through fprintd instead when one is enrolled),
the Android per-app language setting (TapoCtrl follows the session's language), and the Android
Keystore/StrongBox (keys live in the keyring instead). The CSV and settings files are saved through
the file chooser instead of Android's document picker. **Colour from wallpaper**: Phosh offers apps no wallpaper
colours (Material You), so TapoCtrl works its tones out from the accent colour chosen in the phone's
settings (libadwaita's system accent) the same way Android does from its own colour. **The app icon** is
the Android one on its dark tile: a desktop icon can't switch between the light and dark tile with the
theme, and Phosh has no themed (monochrome) icons. **The ring's glow** is drawn as soft wide strokes, as
GTK has no blur for drawn shapes.
