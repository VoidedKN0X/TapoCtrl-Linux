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
//! With the app lock on, the file is encrypted a second time with the lock's vault key (file version 3),
//! which only exists in memory while TapoCtrl is unlocked: locked, the account can't be read at all.

use std::sync::Mutex;

use crate::data::{keys, prefs};
use crate::tapo::crypto::{self, AuthHash, CameraSecret, KlapVersion, LegacySecret};
use crate::tapo::passthrough::AccountParts;

const VERSION: u8 = 2;
/// [VERSION]'s content, sealed once more with the app lock's vault key.
const VERSION_LOCKED: u8 = 3;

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
    let inner = keys::seal(&key, &plain);
    plain.fill(0);
    let blob = if crate::data::lock::enabled() {
        // Locked (no vault key): nothing is saved rather than saved without the lock.
        let Some(sealed) = crate::data::lock::with_key(|k| keys::seal(k, &inner)) else { return false };
        [vec![VERSION_LOCKED], sealed].concat()
    } else {
        [vec![VERSION], inner].concat()
    };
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
    let inner = inner_of(&blob)?;
    let key = keys::get(keys::ACCOUNT, false)?;
    let mut plain = keys::open(&key, &inner)?;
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

/// The part of the file that is sealed with the keyring's key: the file itself (version 2), or what
/// the vault key opens (version 3; None while the app is locked).
fn inner_of(blob: &[u8]) -> Option<Vec<u8>> {
    if blob.len() < 1 + 12 + 16 + 48 {
        return None;
    }
    match blob[0] {
        VERSION => Some(blob[1..].to_vec()),
        VERSION_LOCKED => crate::data::lock::with_key(|k| keys::open(k, &blob[1..])).flatten(),
        _ => None,
    }
}

/// Whether a saved login can still only be read with the lock's key.
pub fn needs_lock() -> bool {
    std::fs::read(path()).is_ok_and(|b| b.first() == Some(&VERSION_LOCKED))
}

/// Stores the account for the lock's state: sealed once more with the vault key (`locked`: call right
/// after the lock was turned on, or after unlocking, for a file from before), or without it (call just
/// BEFORE the lock is turned off, while its key is still there). The new file is written beside the old
/// one, read back and only then put in its place. False when that failed: the file is as it was.
pub fn rewrap(locked: bool) -> bool {
    let blob = match std::fs::read(path()) {
        Ok(b) => b,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    if blob.first() == Some(&(if locked { VERSION_LOCKED } else { VERSION })) {
        return true;
    }
    let Some(inner) = inner_of(&blob) else { return false };
    let new = if locked {
        let Some(sealed) = crate::data::lock::with_key(|k| keys::seal(k, &inner)) else { return false };
        [vec![VERSION_LOCKED], sealed].concat()
    } else {
        [vec![VERSION], inner.clone()].concat()
    };
    if inner_of(&new).as_deref() != Some(inner.as_slice()) {
        return false;
    }
    prefs::write_atomic(&path(), &new).is_ok()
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

/// Forgets the account: the file and its key. False: the file is still there.
pub fn clear() -> bool {
    *CACHE.lock().unwrap() = None;
    let p = path();
    // (What was kept of a damaged one holds the sign-in too.)
    let gone = super::kept_copies::delete(&p) && (std::fs::remove_file(&p).is_ok() || p.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound));
    if gone {
        keys::delete(keys::ACCOUNT);
    }
    gone
}

/// Drops the decrypted values from memory (when the app lock locks).
pub fn drop_cache() {
    *CACHE.lock().unwrap() = None;
}
