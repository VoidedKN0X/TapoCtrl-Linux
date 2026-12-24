// SPDX-License-Identifier: GPL-3.0-only
//! Keys kept in the keyring (gnome-keyring through org.freedesktop.secrets), the Linux stand-in for the
//! Android Keystore: the account key that encrypts the Tapo account's hashes (AccountVault.kt), the data
//! key for the device list (DataKeyStore.kt), and the app lock's pepper and fingerprint keys
//! (LockVault.kt). Each is 32 random bytes, made the first time and never replaced.
//!
//! A new key is only made when the keyring answered and has none; when it can't be reached (or is
//! locked) there is no key for now and nothing is overwritten. One look-up at a time, so two stores
//! loading together can't each make a key.

use std::collections::HashMap;
use std::sync::Mutex;

use openssl::symm::{Cipher, decrypt_aead, encrypt_aead};

use crate::tapo::crypto;

static CACHE: Mutex<Option<HashMap<&'static str, [u8; 32]>>> = Mutex::new(None);
/// Held across the cache check, the keyring look-up and making a key.
static GETTING: Mutex<()> = Mutex::new(());

pub const ACCOUNT: &str = "account-key";
pub const DATA: &str = "data-key";
pub const LOCK_PEPPER: &str = "lock-pepper";
pub const LOCK_BIOMETRIC: &str = "lock-biometric";

fn attrs(kind: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", crate::app_id()), ("kind", kind)])
}

fn label(kind: &str) -> String {
    format!("TapoCtrl {kind}")
}

fn no_keyring() -> bool {
    crate::test_env_os("TAPOCTRL_NO_KEYRING").is_some()
}

/// The keyring, unlocked; None when it can't be opened within 15 s (no Secret Service, an unlock
/// prompt nobody answers), so nothing waits on it for ever.
async fn keyring() -> Option<oo7::Keyring> {
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        let kr = oo7::Keyring::new().await.ok()?;
        kr.unlock().await.ok()?;
        Some(kr)
    })
    .await
    .ok()
    .flatten()
}

/// Runs `fut` to completion from any thread, on a private current-thread runtime: the shared one may
/// have every worker waiting on the keyring.
fn block<T: Send + 'static>(fut: impl std::future::Future<Output = T> + Send + 'static) -> T {
    std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(fut)).join().expect("keyring thread")
}

enum Found {
    Key([u8; 32]),
    None,
    Error,
}

async fn fetch(kind: &'static str) -> Found {
    let Some(kr) = keyring().await else { return Found::Error };
    let Ok(items) = kr.search_items(&attrs(kind)).await else { return Found::Error };
    let Some(item) = items.first() else { return Found::None };
    match item.secret().await {
        Ok(s) => crypto::unb64(std::str::from_utf8(&s).unwrap_or("")).and_then(|b| <[u8; 32]>::try_from(&b[..]).ok()).map(Found::Key).unwrap_or(Found::Error),
        Err(_) => Found::Error,
    }
}

async fn store(kind: &'static str, key: [u8; 32]) -> bool {
    let Some(kr) = keyring().await else { return false };
    kr.create_item(&label(kind), &attrs(kind), crypto::b64(&key).into_bytes(), true).await.is_ok()
}

/// The key `kind`, made (and stored) the first time when `create`. None when the keyring can't be used.
/// Call off the main thread when it may have to ask the keyring.
pub fn get(kind: &'static str, create: bool) -> Option<[u8; 32]> {
    find(kind, create).ok().flatten()
}

/// Like [get], but a keyring that didn't answer (Err) isn't the same as one that has no such key (None).
pub fn find(kind: &'static str, create: bool) -> Result<Option<[u8; 32]>, ()> {
    if no_keyring() {
        return Err(());
    }
    let _one_at_a_time = GETTING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = CACHE.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(kind).copied())) {
        return Ok(Some(k));
    }
    let key = match block(fetch(kind)) {
        Found::Key(k) => k,
        Found::None if create => {
            let k: [u8; 32] = crypto::random(32).try_into().unwrap();
            // Only used once it's safely in the keyring.
            if block(store(kind, k)) && matches!(block(fetch(kind)), Found::Key(x) if x == k) { k } else { return Err(()) }
        }
        Found::None => return Ok(None),
        Found::Error => return Err(()),
    };
    if let Ok(mut c) = CACHE.lock() {
        c.get_or_insert_with(HashMap::new).insert(kind, key);
    }
    Ok(Some(key))
}

/// Whether the key is already in memory (so [get] won't touch the keyring).
pub fn cached(kind: &'static str) -> bool {
    CACHE.lock().ok().is_some_and(|c| c.as_ref().is_some_and(|m| m.contains_key(kind)))
}

/// Forgets the key `kind` in memory only (it is asked from the keyring again next time).
pub fn forget(kind: &'static str) {
    if let Ok(mut c) = CACHE.lock() {
        if let Some(m) = c.as_mut() {
            m.remove(kind);
        }
    }
}

/// Deletes the key `kind` from the keyring.
pub fn delete(kind: &'static str) {
    let _one_at_a_time = GETTING.lock().unwrap_or_else(|e| e.into_inner());
    forget(kind);
    if no_keyring() {
        return;
    }
    block(async move {
        if let Some(kr) = keyring().await {
            let _ = kr.delete(&attrs(kind)).await;
        }
    });
}

/// AES-256-GCM with a random 12-byte nonce in front and the 16-byte tag at the end.
pub fn seal(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let iv = crypto::random(12);
    let mut tag = [0u8; 16];
    let ct = encrypt_aead(Cipher::aes_256_gcm(), key, Some(&iv), &[], plain, &mut tag).expect("aes-gcm");
    let mut out = iv;
    out.extend(ct);
    out.extend(tag);
    out
}

pub fn open(key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 + 16 {
        return None;
    }
    let (iv, rest) = data.split_at(12);
    let (ct, tag) = rest.split_at(rest.len() - 16);
    decrypt_aead(Cipher::aes_256_gcm(), key, Some(iv), &[], ct, tag).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open() {
        let k = [7u8; 32];
        let s = seal(&k, b"hello");
        assert_eq!(open(&k, &s).unwrap(), b"hello");
        assert!(open(&[8u8; 32], &s).is_none());
        let mut bad = s.clone();
        let n = bad.len() - 1;
        bad[n] ^= 1;
        assert!(open(&k, &bad).is_none());
    }
}
