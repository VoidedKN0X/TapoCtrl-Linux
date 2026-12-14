// SPDX-License-Identifier: GPL-3.0-only
//! The Tapo account, as the devices need it (AccountVault.kt). Only values derived from the email and
//! password are stored:
//! - the two KLAP hashes (v2: SHA256(SHA1(email)+SHA1(password)), v1: MD5(MD5(email)+MD5(password)));
//! - for cameras: MD5(password) and SHA256(password);
//! - for older firmware (securePassthrough): SHA1(email) and SHA1(password);
//! - the password itself only with "Keep the password for older firmware".
//!
//! The email is never stored. Everything is encrypted (AES-256-GCM) with a key kept in the keyring, in
//! ~/.local/share/tapoctrl/account.bin; the decrypted values are dropped from memory when the app locks.

use std::sync::Mutex;

use crate::data::{keys, prefs};
use crate::tapo::crypto::{self, AuthHash, CameraSecret, KlapVersion, LegacySecret};
use crate::tapo::passthrough::AccountParts;

const VERSION: u8 = 2;

#[derive(Clone)]
struct Stored {
    klap: Vec<AuthHash>,
    camera: CameraSecret,
    legacy: LegacySecret,
}

static CACHE: Mutex<Option<Stored>> = Mutex::new(None);

fn path() -> std::path::PathBuf {
    prefs::data_dir().join("account.bin")
}

/// Whether an account is saved (the file exists; nothing is decrypted for this).
pub fn saved() -> bool {
    path().exists()
}

/// Derives and saves the values; the password is only in memory for this call (unless `keep_password`).
/// Slow-ish and may ask the keyring: call off the main thread.
pub fn save(email: &str, password: &str, keep_password: bool) -> bool {
    let e = email.trim();
    let hashes = crypto::auth_hashes(e, password);
    let camera = CameraSecret::of(password);
    let legacy = LegacySecret::of(e, password, keep_password);
    let pw = legacy.password.clone().unwrap_or_default().into_bytes();
    let mut plain = vec![];
    plain.extend(&hashes[0].hash);
    plain.extend(&hashes[1].hash);
    plain.extend(&camera.md5);
    plain.extend(&camera.sha256);
    plain.extend(&legacy.email_sha1);
    plain.extend(&legacy.password_sha1);
    plain.extend((pw.len() as u16).to_be_bytes());
    plain.extend(&pw);
    let Some(key) = keys::get(keys::ACCOUNT, true) else { return false };
    let mut blob = vec![VERSION];
    blob.extend(keys::seal(&key, &plain));
    plain.fill(0);
    if prefs::write_atomic(&path(), &blob).is_err() {
        return false;
    }
    *CACHE.lock().unwrap() = Some(Stored { klap: hashes, camera, legacy });
    true
}

fn load() -> Option<Stored> {
    if let Some(s) = CACHE.lock().unwrap().clone() {
        return Some(s);
    }
    let blob = std::fs::read(path()).ok()?;
    if blob.len() < 1 + 12 + 16 + 48 || blob[0] != VERSION {
        return None;
    }
    let key = keys::get(keys::ACCOUNT, false)?;
    let mut plain = keys::open(&key, &blob[1..])?;
    if plain.len() < 48 + 16 + 32 + 20 + 20 + 2 {
        return None;
    }
    let mut at = 0;
    let mut take = |n: usize| {
        let v = plain[at..at + n].to_vec();
        at += n;
        v
    };
    let klap = vec![AuthHash { version: KlapVersion::V2, hash: take(32) }, AuthHash { version: KlapVersion::V1, hash: take(16) }];
    let camera = CameraSecret { md5: take(16), sha256: take(32) };
    let email_sha1 = take(20);
    let password_sha1 = take(20);
    let len_b = take(2);
    let len = u16::from_be_bytes([len_b[0], len_b[1]]) as usize;
    let password = if len > 0 && at + len <= plain.len() { String::from_utf8(plain[at..at + len].to_vec()).ok() } else { None };
    plain.fill(0);
    let s = Stored { klap, camera, legacy: LegacySecret { email_sha1, password_sha1, password } };
    *CACHE.lock().unwrap() = Some(s.clone());
    Some(s)
}

/// The saved KLAP hashes, v2 first; empty when none are saved or they can't be read.
pub fn hashes() -> Vec<AuthHash> {
    load().map(|s| s.klap).unwrap_or_default()
}

/// What cameras and older firmware need; `saved` false when no account is saved.
pub fn parts() -> AccountParts {
    let s = load();
    AccountParts { saved: s.is_some(), legacy: s.as_ref().map(|s| s.legacy.clone()), camera: s.map(|s| s.camera) }
}

/// Whether the saved account keeps the password itself (reads the account; off the main thread).
pub fn keeps_password() -> bool {
    load().is_some_and(|s| s.legacy.password.is_some())
}

/// Forgets the account: the file and its key.
pub fn clear() {
    *CACHE.lock().unwrap() = None;
    let _ = std::fs::remove_file(path());
    keys::delete(keys::ACCOUNT);
}

/// Drops the decrypted values from memory (when the app lock locks).
pub fn drop_cache() {
    *CACHE.lock().unwrap() = None;
}
