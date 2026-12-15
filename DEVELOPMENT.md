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
