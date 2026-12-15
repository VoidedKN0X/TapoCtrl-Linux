# TapoCtrl for Linux phones: development

Building, testing and the test hooks. What the app does and how to install it: [README.md](README.md).

Test hooks (every `*_TEST*` variable, screen hooks, test-only options, frame measurements,
`CTRL_BLUR*`) exist only in builds with the `testhooks` cargo feature, which is off by default and
never used by `scripts/build-phone.sh --release` or `scripts/make-release.sh`:
`scripts/build-phone.sh --profile phonetest --features testhooks`, `cargo test --features testhooks`.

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

`CTRL_FONT_SCALE=1.25` (testhooks) scales every text like the phone's text size setting, to check layouts.

### Long runs and large text (test builds)

`TAPOCTRL_TEST_SOAK=5` goes back to the first screen and opens the next screen every 5 s, round and round
(`TAPOCTRL_TEST_SOAK_ONLY=a,b` only those steps; `blank` is a plain page to compare with), to watch memory,
threads and file descriptors over 10 minutes. `TAPOCTRL_TEST_FONT=1.25` or `CTRL_FONT_SCALE=1.25` scales text
like the system's text size and prints `TEST overflow` lines for anything wider than the window.
`CTRL_TEST_RELEASE=1` reports whether closed screens are freed (release.rs; `=0` keeps their handlers).
`TAPOCTRL_TEST_CLOSE=<secs>` closes the window after that long (to measure the app hidden or quitting).
`TAPOCTRL_TEST_FRAMES=12` scrolls the longest visible list for 4 s after 12 s and prints the frame times.
Run these in a private headless phoc (WLR_BACKENDS=headless, temp HOME/XDG, private D-Bus, throwaway keyring).

## Releases

Releases are built by GitHub Actions, not on the PC (`.github/workflows/ci.yml`): bump `version` in
`Cargo.toml`, write the release note as the commit message's body, push to main. The tests run first;
then `scripts/make-release.sh` builds the tarball natively on aarch64 in Alpine edge, and the release is
published with the tarball, its SHA-256 and a build attestation.
