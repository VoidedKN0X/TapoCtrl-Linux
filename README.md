# TapoCtrl for Linux phones

[![Tests](https://github.com/VoidedKN0X/TapoCtrl-Linux/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/VoidedKN0X/TapoCtrl-Linux/actions/workflows/ci.yml) [![Latest release](https://img.shields.io/github/v/release/VoidedKN0X/TapoCtrl-Linux?label=release)](https://github.com/VoidedKN0X/TapoCtrl-Linux/releases/latest) [![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

A native GTK4/libadwaita version of [TapoCtrl](https://github.com/VoidedKN0X/TapoCtrl): control your
TP-Link Tapo plugs, bulbs and cameras on your home network, without the Tapo app and without TP-Link's
cloud, on Linux phones (postmarketOS/Alpine, Phosh). Written in Rust with the same local protocols as
the Android app (KLAP, the older securePassthrough, and HTTPS logins for cameras), with the Ctrl series
look. No Android runtime, no emulation, no web view. TapoCtrl talks only to your own devices on your
network, never to TP-Link or any other server, and has no telemetry.

## Screenshots

<p><img src="data/screenshots/1-devices.png" width="200" alt="Your Tapo devices"> <img src="data/screenshots/2-bulb.png" width="200" alt="A colour bulb"> <img src="data/screenshots/3-plug.png" width="200" alt="A plug with energy monitoring"></p>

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
  **Scan a network range** scans a range you type (such as `192.168.0.0/24`, at most a /22, private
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
  camera's own certificate after you confirmed its fingerprint.
- **Live picture** on a camera's page: from the camera's own stream port (8800, the one the Tapo app
  uses), so it needs no separate "camera account" and nothing passes through a cloud. HD or SD, video
  only (no sound), full screen with a tap (pinch to zoom in). It plays only while the page is on screen and TapoCtrl is in front, and stops when
  you leave, so the camera isn't kept streaming for nobody; with privacy mode on, nothing is connected.
  After adding a camera, its picture is shown once with *Keep it* / *Not this one, remove it*. The
  video is decrypted on the phone and fed straight into its player (GStreamer; the phone's hardware
  decoder when it works, software otherwise): nothing is saved, and nothing is offered on any address. **Checked against a stand-in camera only** (H.264 and H.265 test pictures, both
  password forms, a wrong password, a stream that drops): no real camera has been tested yet. Cameras
  that ask for the password built into every camera are not supported on purpose.
- **Older firmware:** plugs and bulbs without KLAP are reached with securePassthrough, picked by
  itself, but a device that has answered with KLAP is never switched to the older protocol.
- **Power strips** (P300) with a switch per socket, **wall switches and dimmers** (S500, S500D), and
  **hub sensors** read-only (temperature and humidity with a graph of the last 24 hours, contact, motion,
  buttons) with low-battery and offline marks.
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
  optional fingerprint unlock through fprintd; the device list is encrypted at rest, and with the lock
  on the saved Tapo account values are encrypted a second time with the lock's key, so they can't be
  read while TapoCtrl is locked. "Forgot PIN?" asks for the phone's own password and removes your
  account and devices before the lock goes off.
- **Ctrl Tonal look**, as in TapoCtrl for Android: every screen built from deep tones of one colour
  family (soft light ones in light mode), cards and settings lists as solid rounded blocks one tone above
  the background with icons in small tiles, how many devices are on in a glowing ring on Home, and the
  phone's own fonts (its monospace font for addresses, labels and figures). System, Light, Dark and Pure
  black themes. **Colour from wallpaper** (on by default) takes the tones from the phone's accent colour,
  otherwise from TapoCtrl's mint; **Reduce transparency** makes floating layers solid.
- English, Dutch, French and German following the phone's language.
- **Short vibrations** when you flip a switch or type your PIN; a firmer one after a wrong PIN. They
  follow the phone's own feedback setting (feedbackd): on silent nothing vibrates. The app has no switch
  of its own for them.
- **A hidden easter egg**: switch the same device on and off five times within four seconds.

## Install on your phone (postmarketOS / Alpine, aarch64)

**With apk (recommended).** Add the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk) to the phone once (three commands, in its README), then:

```sh
sudo apk add tapoctrl
```

It installs in `/usr` with everything it needs, and updates with the rest of the system (`sudo apk upgrade`, or GNOME Software's updates).

**Or by hand, from a release:**

Download `TapoCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/TapoCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita gnome-keyring libssl3 gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav gst-plugins-rs-gtk4
tar xzf TapoCtrl-Linux-*-aarch64-alpine.tar.gz && cd TapoCtrl-Linux-*-aarch64-alpine
sh install.sh
```

Open TapoCtrl, tap the card at the top and enter the email and password of the Tapo account your
devices were set up with (they're turned into hashes on the phone right away). Then tap **+** and
**Scan network**, and **Add** next to each device, or type a device's address. For a camera, TapoCtrl
first shows the fingerprint of the camera's certificate; tap **Trust and add** only on your own
network. Fingerprint unlock needs `fprintd`.

## Built by GitHub

**Built by GitHub, not on a personal computer.** Releases are built by [GitHub Actions](.github/workflows/ci.yml)
from the code in this repository, natively on aarch64 in Alpine edge, after the tests pass; the job that
builds has no secrets and the job that publishes runs none of the app's code.

**Check a download.** Compare `sha256sum TapoCtrl-Linux-<version>-aarch64-alpine.tar.gz` with the SHA-256 in
the release notes, and check where it was built with the [GitHub CLI](https://cli.github.com/):
`gh attestation verify TapoCtrl-Linux-<version>-aarch64-alpine.tar.gz -R VoidedKN0X/TapoCtrl-Linux --signer-workflow VoidedKN0X/ctrl-apk/.github/workflows/app-release.yml`
(the release workflow is shared by all Ctrl apps and lives in the Ctrl apk repository).

## Privacy

TapoCtrl has no server of its own and no analytics. It only talks to:

- **your own devices**, on your network

TP-Link's servers are never contacted. The links on the You page open in your browser, only when you tap
them.

## Security

Found a security problem? Please don't open a public issue: [report it privately](https://github.com/VoidedKN0X/TapoCtrl-Linux/security/advisories/new). [SECURITY.md](SECURITY.md) says what counts, which versions get fixes and how releases are built and protected.

## Not possible on Phosh

**Hide in screenshots** and **Hide in recent apps** (apps can't hide themselves
from screenshots or the app switcher there; the switches are kept for exported settings files),
hiding other apps' floating windows over the PIN and account screens,
the Android per-app language setting (TapoCtrl follows the session's language), and the Android
Keystore (keys live in the keyring instead). The CSV and settings files are saved through
the file chooser instead of Android's document picker. **Colour from wallpaper**: Phosh offers apps no wallpaper
colours (Material You), so TapoCtrl works its tones out from the accent colour chosen in the phone's
settings (libadwaita's system accent) the same way Android does from its own colour. **The app icon** is
the Android one on its dark tile: a desktop icon can't switch between the light and dark tile with the
theme, and Phosh has no themed (monochrome) icons.

## Development

Building from source and testing: [DEVELOPMENT.md](DEVELOPMENT.md).

## Support the project

TapoCtrl is free and open source. If it's useful to you, you can support development on [GitHub Sponsors](https://github.com/sponsors/VoidedKN0X). Bugs and ideas are welcome in the [issue tracker](https://github.com/VoidedKN0X/TapoCtrl-Linux/issues). Starring the repo helps too.

## The Ctrl series

Native apps for self-hosted services and everyday tools, all with the same design. Most of them exist for Android and for Linux phones (postmarketOS / Phosh). The Android apps install from their Releases page or the [CtrlF-Droid](https://github.com/VoidedKN0X/CtrlF-Droid) F-Droid repo, the Linux apps with apk from the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk).

| App | What it's for | Android | Linux |
| --- | --- | --- | --- |
| AdCtrl | Control your AdGuard Home DNS server | [AdCtrl](https://github.com/VoidedKN0X/AdCtrl) | [AdCtrl-Linux](https://github.com/VoidedKN0X/AdCtrl-Linux) |
| ArrCtrl | Radarr, Sonarr, Prowlarr, Bazarr, qBittorrent, autobrr and Cleanuparr in one app | [ArrCtrl](https://github.com/VoidedKN0X/ArrCtrl) | [ArrCtrl-Linux](https://github.com/VoidedKN0X/ArrCtrl-Linux) |
| AskCtrl | Chat with Claude, OpenAI and your own AI servers, with your own keys | [AskCtrl](https://github.com/VoidedKN0X/AskCtrl) | [AskCtrl-Linux](https://github.com/VoidedKN0X/AskCtrl-Linux) |
| AuthCtrl | Offline two-factor authenticator with an encrypted vault | [AuthCtrl](https://github.com/VoidedKN0X/AuthCtrl) | [AuthCtrl-Linux](https://github.com/VoidedKN0X/AuthCtrl-Linux) |
| BeamCtrl | TV remote for phones with an IR blaster | [BeamCtrl](https://github.com/VoidedKN0X/BeamCtrl) | – |
| BinCtrl | Waste collection calendar for Belgium, with reminders | [BinCtrl](https://github.com/VoidedKN0X/BinCtrl) | [BinCtrl-Linux](https://github.com/VoidedKN0X/BinCtrl-Linux) |
| CallCtrl | Phone app: dialer, call history and in-call screen | [CallCtrl](https://github.com/VoidedKN0X/CallCtrl) | – |
| CameraCtrl | Private camera with RAW (DNG) on every lens | [CameraCtrl](https://github.com/VoidedKN0X/CameraCtrl) | [CameraCtrl-Linux](https://github.com/VoidedKN0X/CameraCtrl-Linux) |
| ChatCtrl | Matrix chat client for matrix.org and self-hosted Synapse | [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl) | [ChatCtrl-Linux](https://github.com/VoidedKN0X/ChatCtrl-Linux) |
| ClockCtrl | Alarms, timers, stopwatch and world clock | [ClockCtrl](https://github.com/VoidedKN0X/ClockCtrl) | [ClockCtrl-Linux](https://github.com/VoidedKN0X/ClockCtrl-Linux) |
| ContactCtrl | Contacts: browse, edit, import and export | [ContactCtrl](https://github.com/VoidedKN0X/ContactCtrl) | – |
| CordCtrl | Unofficial, native Discord client | [CordCtrl](https://github.com/VoidedKN0X/CordCtrl) | [CordCtrl-Linux](https://github.com/VoidedKN0X/CordCtrl-Linux) |
| CraftyCtrl | Manage Minecraft servers on Crafty Controller | [CraftyCtrl](https://github.com/VoidedKN0X/CraftyCtrl) | [CraftyCtrl-Linux](https://github.com/VoidedKN0X/CraftyCtrl-Linux) |
| DateCtrl | Calendar for the calendars on your phone and your accounts | [DateCtrl](https://github.com/VoidedKN0X/DateCtrl) | [DateCtrl-Linux](https://github.com/VoidedKN0X/DateCtrl-Linux) |
| DiagCtrl | Offline phone tests and reports | [DiagCtrl](https://github.com/VoidedKN0X/DiagCtrl) | – |
| DocCtrl | Private, offline viewer for PDFs, e-books and comics | [DocCtrl](https://github.com/VoidedKN0X/DocCtrl) | [DocCtrl-Linux](https://github.com/VoidedKN0X/DocCtrl-Linux) |
| FilesCtrl | File manager with NFS, SMB, SFTP, FTP and WebDAV | [FilesCtrl](https://github.com/VoidedKN0X/FilesCtrl) | [FilesCtrl-Linux](https://github.com/VoidedKN0X/FilesCtrl-Linux) |
| FluxCtrl | Native Fluxer chat client with voice and video calls | [FluxCtrl](https://github.com/VoidedKN0X/FluxCtrl) | [FluxCtrl-Linux](https://github.com/VoidedKN0X/FluxCtrl-Linux) |
| FrigateCtrl | Watch and review your Frigate NVR cameras | [FrigateCtrl](https://github.com/VoidedKN0X/FrigateCtrl) | [FrigateCtrl-Linux](https://github.com/VoidedKN0X/FrigateCtrl-Linux) |
| GalleryCtrl | Private, offline gallery with an encrypted vault | [GalleryCtrl](https://github.com/VoidedKN0X/GalleryCtrl) | [GalleryCtrl-Linux](https://github.com/VoidedKN0X/GalleryCtrl-Linux) |
| HomeCtrl | Native app for your Home Assistant | [HomeCtrl](https://github.com/VoidedKN0X/HomeCtrl) | [HomeCtrl-Linux](https://github.com/VoidedKN0X/HomeCtrl-Linux) |
| ImmichCtrl | Photos and backup for your Immich server | [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl) | [ImmichCtrl-Linux](https://github.com/VoidedKN0X/ImmichCtrl-Linux) |
| JellyCtrl | Movies, shows, music and Live TV from Jellyfin | [JellyCtrl](https://github.com/VoidedKN0X/JellyCtrl) | [JellyCtrl-Linux](https://github.com/VoidedKN0X/JellyCtrl-Linux) |
| LijnCtrl | Live De Lijn bus and tram departures | [LijnCtrl](https://github.com/VoidedKN0X/LijnCtrl) | [LijnCtrl-Linux](https://github.com/VoidedKN0X/LijnCtrl-Linux) |
| LinkCtrl | Connect your phone and computer (KDE Connect) | [LinkCtrl](https://github.com/VoidedKN0X/LinkCtrl) | [LinkCtrl-Linux](https://github.com/VoidedKN0X/LinkCtrl-Linux) |
| LumenCtrl | Private, offline photo and video editor | [LumenCtrl](https://github.com/VoidedKN0X/LumenCtrl) | [LumenCtrl-Linux](https://github.com/VoidedKN0X/LumenCtrl-Linux) |
| MailCtrl | Email for Gmail and Proton Mail | [MailCtrl](https://github.com/VoidedKN0X/MailCtrl) | [MailCtrl-Linux](https://github.com/VoidedKN0X/MailCtrl-Linux) |
| MapsCtrl | Private, offline maps and navigation | [MapsCtrl](https://github.com/VoidedKN0X/MapsCtrl) | [MapsCtrl-Linux](https://github.com/VoidedKN0X/MapsCtrl-Linux) |
| MemoCtrl | Notes on your Memos server | [MemoCtrl](https://github.com/VoidedKN0X/MemoCtrl) | [MemoCtrl-Linux](https://github.com/VoidedKN0X/MemoCtrl-Linux) |
| NaviCtrl | Music player for Navidrome servers | [NaviCtrl](https://github.com/VoidedKN0X/NaviCtrl) | [NaviCtrl-Linux](https://github.com/VoidedKN0X/NaviCtrl-Linux) |
| NtfyCtrl | Shared ntfy push service for the Ctrl apps, with topics and history | – | [NtfyCtrl-Linux](https://github.com/VoidedKN0X/NtfyCtrl-Linux) |
| PaperCtrl | Scan and browse documents on Paperless-ngx | [PaperCtrl](https://github.com/VoidedKN0X/PaperCtrl) | [PaperCtrl-Linux](https://github.com/VoidedKN0X/PaperCtrl-Linux) |
| PrintCtrl | Bambu Lab printers through Bambuddy, and Spoolman spools | [PrintCtrl](https://github.com/VoidedKN0X/PrintCtrl) | [PrintCtrl-Linux](https://github.com/VoidedKN0X/PrintCtrl-Linux) |
| ProxCtrl | Manage your Proxmox VE server | [ProxCtrl](https://github.com/VoidedKN0X/ProxCtrl) | [ProxCtrl-Linux](https://github.com/VoidedKN0X/ProxCtrl-Linux) |
| RecorderCtrl | Private, offline voice recorder | [RecorderCtrl](https://github.com/VoidedKN0X/RecorderCtrl) | [RecorderCtrl-Linux](https://github.com/VoidedKN0X/RecorderCtrl-Linux) |
| ReelCtrl | Video and music player for the files on your phone and network streams | [ReelCtrl](https://github.com/VoidedKN0X/ReelCtrl) | [ReelCtrl-Linux](https://github.com/VoidedKN0X/ReelCtrl-Linux) |
| RideCtrl | Offline maintenance, fuel and mod log for your vehicles | [RideCtrl](https://github.com/VoidedKN0X/RideCtrl) | [RideCtrl-Linux](https://github.com/VoidedKN0X/RideCtrl-Linux) |
| SeerrCtrl | Request movies and shows on Seerr / Jellyseerr | [SeerrCtrl](https://github.com/VoidedKN0X/SeerrCtrl) | [SeerrCtrl-Linux](https://github.com/VoidedKN0X/SeerrCtrl-Linux) |
| SendCtrl | Send files and text to nearby devices with LocalSend | [SendCtrl](https://github.com/VoidedKN0X/SendCtrl) | [SendCtrl-Linux](https://github.com/VoidedKN0X/SendCtrl-Linux) |
| ShutterCtrl | Remote control and photo transfer for Canon cameras | [ShutterCtrl](https://github.com/VoidedKN0X/ShutterCtrl) | – |
| SkyCtrl | Weather, air quality, pollen and warnings for your places | [SkyCtrl](https://github.com/VoidedKN0X/SkyCtrl) | [SkyCtrl-Linux](https://github.com/VoidedKN0X/SkyCtrl-Linux) |
| SoundCtrl | JBL headphones and speakers, without the account | [SoundCtrl](https://github.com/VoidedKN0X/SoundCtrl) | – |
| SumCtrl | Offline calculator, unit converter and work tools | [SumCtrl](https://github.com/VoidedKN0X/SumCtrl) | [SumCtrl-Linux](https://github.com/VoidedKN0X/SumCtrl-Linux) |
| SynapseCtrl | Administer your Matrix Synapse server | [SynapseCtrl](https://github.com/VoidedKN0X/SynapseCtrl) | [SynapseCtrl-Linux](https://github.com/VoidedKN0X/SynapseCtrl-Linux) |
| TalkCtrl | Cardo intercom settings, radio and updates | [TalkCtrl](https://github.com/VoidedKN0X/TalkCtrl) | – |
| **TapoCtrl** (this app) | Tapo plugs, bulbs and cameras on your home network | [TapoCtrl](https://github.com/VoidedKN0X/TapoCtrl) | [TapoCtrl-Linux](https://github.com/VoidedKN0X/TapoCtrl-Linux) |
| TextCtrl | Private SMS and MMS messaging | [TextCtrl](https://github.com/VoidedKN0X/TextCtrl) | – |
| TrueCtrl | Monitor and manage your TrueNAS server | [TrueCtrl](https://github.com/VoidedKN0X/TrueCtrl) | [TrueCtrl-Linux](https://github.com/VoidedKN0X/TrueCtrl-Linux) |
| TubeCtrl | YouTube without ads, with SponsorBlock, Return YouTube Dislike and DeArrow | [TubeCtrl](https://github.com/VoidedKN0X/TubeCtrl) | [TubeCtrl-Linux](https://github.com/VoidedKN0X/TubeCtrl-Linux) |
| VaultCtrl | Bitwarden and Vaultwarden password manager | [VaultCtrl](https://github.com/VoidedKN0X/VaultCtrl) | [VaultCtrl-Linux](https://github.com/VoidedKN0X/VaultCtrl-Linux) |
| WakeCtrl | Keep the screen awake, per app or while charging | [WakeCtrl](https://github.com/VoidedKN0X/WakeCtrl) | – |
| WrtCtrl | Manage your OpenWrt router | [WrtCtrl](https://github.com/VoidedKN0X/WrtCtrl) | [WrtCtrl-Linux](https://github.com/VoidedKN0X/WrtCtrl-Linux) |

## License

GPL-3.0-only, like TapoCtrl. Tapo is a trademark of TP-Link; TapoCtrl isn't made by or
affiliated with TP-Link.
