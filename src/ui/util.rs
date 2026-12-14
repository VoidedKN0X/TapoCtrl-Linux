// SPDX-License-Identifier: GPL-3.0-only
//! Words and small pieces every screen shares (DeviceUi.kt): what went wrong in a sentence, a tile's
//! status, each kind's icon, and numbers in the phone's language.

use crate::data::devices::DeviceState;
use crate::i18n::{f, t};
use crate::tapo::TapoError;
use crate::tapo::model::DeviceKind;

/// A sentence for the user about what went wrong.
pub fn error_message(e: &TapoError) -> String {
    match e {
        TapoError::NotLocal => t("That isn't an address on your home network. TapoCtrl only connects to private addresses such as 192.168.x.x or 10.x.x.x.").into(),
        TapoError::Unreachable(_) => t("No answer. Is the device on, and is this phone on its network (at home, or through a VPN such as Tailscale with a route to it)?").into(),
        TapoError::WrongAccount => t("This device doesn't accept your Tapo account; check the email and password under Tapo account.").into(),
        TapoError::NoAccount => t("Enter your Tapo account first, so TapoCtrl can talk to this device.").into(),
        TapoError::LegacyFirmware => t("TapoCtrl couldn't talk to this device's older firmware. Updating its firmware with the Tapo app may help.").into(),
        TapoError::DeviceError(code, Some(step)) => f("The camera refused the login (error {a0} at {a1}).", &[("a0", code), ("a1", step)]),
        TapoError::DeviceError(code, None) => f("The device refused the request (error {a0}).", &[("a0", code)]),
        TapoError::AccountIncomplete => t("Enter your Tapo account again: it was saved before TapoCtrl supported cameras and older firmware, so the values they check are missing.").into(),
        TapoError::NeedsPassword => t("This device's older firmware checks your password itself. Turn on \"Keep the password for older firmware\" under Tapo account and enter the account again.").into(),
        TapoError::Locked(Some(s)) => f("The camera refuses logins for about {a0} min after too many wrong ones. Try again later.", &[("a0", &((s + 59) / 60))]),
        TapoError::Locked(None) => t("The camera refuses logins for a while after too many wrong ones. Try again later.").into(),
        TapoError::CertificateChanged => t("TapoCtrl doesn't trust this camera's certificate: it isn't the one you confirmed, or none was confirmed on this phone. Nothing was sent. Remove the camera and add it again to check its certificate.").into(),
        TapoError::ProtocolChanged => t("TapoCtrl talked to this device with its newer protocol (KLAP) before, but now something at its address answers like older firmware. To keep your account safe, TapoCtrl doesn't switch to the older protocol and sent nothing. If you really put older firmware on it, remove the device and add it again.").into(),
        TapoError::Unsupported(what) => f("This camera asks for a login TapoCtrl can't do yet. Nothing derived from your password was sent. Details: {a0}", &[("a0", what)]),
        TapoError::WriteRefused(_) => t("The device refused the request (error {a0}).").replace("{a0}", "-"),
    }
}

/// Short status for a tile: ON, OFF, or why it can't be reached; and whether it's "active" (accent).
pub fn status_text(s: Option<&DeviceState>) -> (String, bool) {
    let Some(s) = s else { return (t("Connecting").into(), false) };
    match &s.error {
        Some(TapoError::LegacyFirmware) => return (t("Older firmware").into(), false),
        Some(e) if e.is_account() => return (t("Check account").into(), false),
        Some(TapoError::CertificateChanged) => return (t("Check certificate").into(), false),
        Some(TapoError::ProtocolChanged) => return (t("Protocol changed").into(), false),
        Some(_) => return (t("No answer").into(), false),
        None => {}
    }
    // Cameras: privacy mode on means the lens is covered; off means the camera is watching.
    if let Some(c) = &s.camera {
        return match c.privacy {
            Some(true) => (t("Privacy on").into(), false),
            Some(false) => (t("Camera on").into(), true),
            None => (t("Connecting").into(), false),
        };
    }
    match s.info.as_ref().and_then(|i| i.on) {
        Some(true) => (t("On").into(), true),
        Some(false) => (t("Off").into(), false),
        None => (t("Connecting").into(), false),
    }
}

pub fn kind_icon(k: DeviceKind) -> &'static str {
    match k {
        DeviceKind::Plug => "tapo-plug-symbolic",
        DeviceKind::Bulb => "emoji-objects-symbolic",
        DeviceKind::Strip => "display-brightness-symbolic",
        DeviceKind::Switch => "tapo-toggle-symbolic",
        DeviceKind::Dimmer => "preferences-other-symbolic",
        DeviceKind::Hub => "network-wireless-hotspot-symbolic",
        DeviceKind::Camera => "camera-video-symbolic",
        DeviceKind::Other => "applications-system-symbolic",
    }
}

/// The decimal mark of the phone's language.
fn comma() -> bool {
    matches!(crate::i18n::language(), "nl" | "fr" | "de")
}

/// `v` with `decimals` places, in the phone's language.
pub fn num(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    if comma() { s.replace('.', ",") } else { s }
}

/// "1:05 h" for minutes.
pub fn hm(m: Option<i64>) -> String {
    m.map(|m| format!("{}:{:02} h", m / 60, m % 60)).unwrap_or_else(|| "–".into())
}

/// Shows `e` as a toast, when there is one.
pub fn toast_err(win: &crate::ui::window::Window, e: Option<TapoError>) {
    if let Some(e) = e {
        win.toast(&error_message(&e));
    }
}
