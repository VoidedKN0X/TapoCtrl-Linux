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
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use openssl::symm::{Cipher, decrypt_aead, encrypt_aead};

use super::guard::Secret;
use crate::tapo::crypto;

static CACHE: Mutex<Option<HashMap<&'static str, [u8; 32]>>> = Mutex::new(None);
/// Held across the cache check, the keyring look-up and making a key.
static GETTING: Mutex<()> = Mutex::new(());

pub const ACCOUNT: &str = "account-key";
pub const DATA: &str = "data-key";
pub const LOCK_PEPPER: &str = "lock-pepper";
pub const LOCK_BIOMETRIC: &str = "lock-biometric";

fn label(kind: &str) -> String {
    format!("TapoCtrl {kind}")
}

fn no_keyring() -> bool {
    crate::test_env_os("TAPOCTRL_NO_KEYRING").is_some()
}

/// The keyring item of this app with that kind, through the series' one keyring function. None: the
/// keyring didn't answer or refused.
async fn keyring(kind: &str, what: Secret) -> Option<Option<Vec<u8>>> {
    super::guard::keyring(crate::app_id(), kind, what).await.ok()
}

/// When a request has to give up. Every step of one has its own limit in guard.rs (15 s for an answer, two minutes
/// for the question about the keyring's password, so there is time to type it), and other threads need no more than
/// that (None). The window's own thread stands still meanwhile: never longer than 15 s.
fn limit() -> Option<Instant> {
    (std::thread::current().name() == Some("main")).then(|| Instant::now() + Duration::from_secs(15))
}

/// Runs `fut` to completion from any thread, on a private current-thread runtime: the shared one may
/// have every worker waiting on the keyring. None: not in time.
fn block<T: Send + 'static>(until: Option<Instant>, fut: impl std::future::Future<Output = T> + Send + 'static) -> Option<T> {
    let fut = async move {
        match until {
            Some(t) => tokio::time::timeout(t.saturating_duration_since(Instant::now()), fut).await.ok(),
            None => Some(fut.await),
        }
    };
    std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(fut)).join().expect("keyring thread")
}

/// The turn for a lookup. Another one may have it as long as the keyring's question is up. None: not in time.
fn turn(until: Option<Instant>) -> Option<MutexGuard<'static, ()>> {
    let Some(t) = until else { return Some(GETTING.lock().unwrap_or_else(|e| e.into_inner())) };
    loop {
        match GETTING.try_lock() {
            Ok(g) => return Some(g),
            Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= t => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

enum Found {
    Key([u8; 32]),
    None,
    NotAKey,
    Error,
}

/// Why [find] can't say whether there is such a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAnswer {
    /// The keyring didn't answer or refused, or there is none: asking again can help.
    Silent,
    /// It answered, but what it keeps there isn't a key of ours: asking again doesn't change that.
    NotAKey,
}

async fn fetch(kind: &'static str) -> Found {
    match keyring(kind, Secret::GetKey).await {
        Some(Some(s)) => crypto::unb64(std::str::from_utf8(&s).unwrap_or("")).and_then(|b| <[u8; 32]>::try_from(&b[..]).ok()).map(Found::Key).unwrap_or(Found::NotAKey),
        Some(None) => Found::None,
        None => Found::Error,
    }
}

/// Never in the place of a key that is there (the caller reads it back).
async fn store(kind: &'static str, key: [u8; 32]) -> bool {
    keyring(kind, Secret::PutNew { label: label(kind), value: crypto::b64(&key).into_bytes() }).await.is_some()
}

/// The key `kind`, made (and stored) the first time when `create`. None when the keyring can't be used.
/// Call off the main thread when it may have to ask the keyring.
pub fn get(kind: &'static str, create: bool) -> Option<[u8; 32]> {
    find(kind, create).ok().flatten()
}

/// Like [get], but a keyring that didn't answer (Err) isn't the same as one that has no such key (None).
pub fn find(kind: &'static str, create: bool) -> Result<Option<[u8; 32]>, NoAnswer> {
    if no_keyring() {
        return Err(NoAnswer::Silent);
    }
    if let Some(k) = in_memory(kind) {
        return Ok(Some(k));
    }
    let until = limit();
    let _one_at_a_time = turn(until).ok_or(NoAnswer::Silent)?;
    // (Found by the one before, perhaps.)
    if let Some(k) = in_memory(kind) {
        return Ok(Some(k));
    }
    let key = match block(until, fetch(kind)).unwrap_or(Found::Error) {
        Found::Key(k) => k,
        Found::None if create => {
            let k: [u8; 32] = crypto::random(32).try_into().unwrap();
            // Only used once it's safely in the keyring.
            if block(until, store(kind, k)) == Some(true) && matches!(block(until, fetch(kind)), Some(Found::Key(x)) if x == k) { k } else { return Err(NoAnswer::Silent) }
        }
        Found::None => return Ok(None),
        Found::NotAKey => return Err(NoAnswer::NotAKey),
        Found::Error => return Err(NoAnswer::Silent),
    };
    if let Ok(mut c) = CACHE.lock() {
        c.get_or_insert_with(HashMap::new).insert(kind, key);
    }
    Ok(Some(key))
}

fn in_memory(kind: &str) -> Option<[u8; 32]> {
    CACHE.lock().ok()?.as_ref()?.get(kind).copied()
}

/// Whether the key is already in memory (so [get] won't touch the keyring).
pub fn cached(kind: &'static str) -> bool {
    in_memory(kind).is_some()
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
    let until = limit();
    let one_at_a_time = turn(until);
    forget(kind);
    if no_keyring() || one_at_a_time.is_none() {
        return;
    }
    block(until, async move {
        let _ = keyring(kind, Secret::Delete).await;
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
    fn the_window_waits_for_its_turn_only_so_long() {
        let held = GETTING.lock().unwrap_or_else(|e| e.into_inner());
        let t = Instant::now();
        assert!(turn(Some(t + Duration::from_millis(200))).is_none());
        assert!(t.elapsed() < Duration::from_secs(2));
        drop(held);
        assert!(turn(Some(Instant::now() + Duration::from_secs(5))).is_some());
        assert!(turn(None).is_some());
    }

    #[test]
    fn no_answer_in_time_is_none() {
        let t = Instant::now();
        let r: Option<u8> = block(Some(t + Duration::from_millis(200)), async {
            std::future::pending::<()>().await;
            1
        });
        assert_eq!(r, None);
        assert!(t.elapsed() < Duration::from_secs(2));
        // Without a limit it's waited for.
        assert_eq!(block(None, async { tokio::time::sleep(Duration::from_millis(300)).await; 1u8 }), Some(1));
    }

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
