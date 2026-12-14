// SPDX-License-Identifier: GPL-3.0-only
//! The cryptography of the Tapo local protocols, as pure functions (KlapCrypto.kt, PassthroughCrypto.kt,
//! CameraCrypto.kt, Spake2p.kt), on the system's OpenSSL. Nothing here sends anything, and nothing here
//! uses the rest of the app, so the unit tests check it on its own against known answers:
//!
//! - KLAP (current plug and bulb firmware): auth hashes v2 SHA256(SHA1(email)+SHA1(password)) and v1
//!   MD5(MD5(email)+MD5(password)), the handshake hashes, and the session (AES-128-CBC with a signature).
//! - securePassthrough (older firmware): a throwaway RSA-1024 key, AES-128-CBC, login_device parameters.
//! - Cameras: the encrypt_type 3 login (SHA-256 confirmations, AES-128-CBC with a Tapo_tag), and TPAP:
//!   SPAKE2+ (RFC 9383) on P-256 with HKDF and HMAC-SHA256, then AES-128-CCM; SHA-256-crypt and
//!   MD5-crypt for the password transforms a camera may ask for.

use base64::Engine;
use openssl::bn::{BigNum, BigNumContext};
use openssl::ec::{EcGroup, EcPoint, PointConversionForm};
use openssl::hash::{Hasher, MessageDigest};
use openssl::nid::Nid;
use openssl::pkey::{PKey, Private};
use openssl::rsa::{Padding, Rsa};
use openssl::sign::Signer;
use openssl::symm::{Cipher, Crypter, Mode};
use serde_json::{Value, json};

// ---------------------------------------------------------------- small helpers

pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    digest(MessageDigest::sha256(), parts).try_into().unwrap_or([0; 32])
}

pub fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    digest(MessageDigest::sha1(), parts).try_into().unwrap_or([0; 20])
}

pub fn md5(parts: &[&[u8]]) -> [u8; 16] {
    digest(MessageDigest::md5(), parts).try_into().unwrap_or([0; 16])
}

fn digest(md: MessageDigest, parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Hasher::new(md).expect("hasher");
    for p in parts {
        h.update(p).expect("hash");
    }
    h.finish().expect("hash").to_vec()
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn hex_upper(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

pub fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect()
}

pub fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub fn unb64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s.trim()).ok()
}

/// Random bytes from OpenSSL's generator.
pub fn random(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    openssl::rand::rand_bytes(&mut b).expect("random bytes");
    b
}

/// Compares in constant time.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && openssl::memcmp::eq(a, b)
}

/// Why decrypting failed (wrong key, a changed message, a reply to another request).
#[derive(Debug)]
pub struct CryptoError(pub &'static str);

// ---------------------------------------------------------------- AES-128-CBC with PKCS#7

pub fn cbc_encrypt(key: &[u8], iv: &[u8], plain: &[u8]) -> Vec<u8> {
    openssl::symm::encrypt(Cipher::aes_128_cbc(), key, Some(iv), plain).expect("aes-cbc")
}

pub fn cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    openssl::symm::decrypt(Cipher::aes_128_cbc(), key, Some(iv), data).map_err(|_| CryptoError("AES-CBC"))
}

/// AES-128-CBC, Base64 (securePassthrough and the camera session).
pub fn cbc_encrypt_b64(key: &[u8], iv: &[u8], plain: &[u8]) -> String {
    b64(&cbc_encrypt(key, iv, plain))
}

pub fn cbc_decrypt_b64(key: &[u8], iv: &[u8], text: &str) -> Result<Vec<u8>, CryptoError> {
    cbc_decrypt(key, iv, &unb64(text).ok_or(CryptoError("Base64"))?)
}

// ---------------------------------------------------------------- KLAP

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KlapVersion {
    V2,
    V1,
}

/// One way of logging in: a version and its 32-byte (v2) or 16-byte (v1) auth hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthHash {
    pub version: KlapVersion,
    pub hash: Vec<u8>,
}

pub fn auth_hash_v2(email: &str, password: &str) -> [u8; 32] {
    sha256(&[&sha1(&[email.as_bytes()]), &sha1(&[password.as_bytes()])])
}

pub fn auth_hash_v1(email: &str, password: &str) -> [u8; 16] {
    md5(&[&md5(&[email.as_bytes()]), &md5(&[password.as_bytes()])])
}

/// Both hashes for one account, v2 first.
pub fn auth_hashes(email: &str, password: &str) -> Vec<AuthHash> {
    vec![
        AuthHash { version: KlapVersion::V2, hash: auth_hash_v2(email, password).to_vec() },
        AuthHash { version: KlapVersion::V1, hash: auth_hash_v1(email, password).to_vec() },
    ]
}

/// What the device must send back in handshake1 if it knows the same account.
pub fn server_hash(auth: &AuthHash, local: &[u8], remote: &[u8]) -> [u8; 32] {
    match auth.version {
        KlapVersion::V2 => sha256(&[local, remote, &auth.hash]),
        KlapVersion::V1 => sha256(&[local, &auth.hash]),
    }
}

/// The body of handshake2.
pub fn client_hash(auth: &AuthHash, local: &[u8], remote: &[u8]) -> [u8; 32] {
    match auth.version {
        KlapVersion::V2 => sha256(&[remote, local, &auth.hash]),
        KlapVersion::V1 => sha256(&[remote, &auth.hash]),
    }
}

/// The first of `candidates` whose server hash matches what the device sent, or None (wrong account).
pub fn klap_match<'a>(candidates: &'a [AuthHash], local: &[u8], remote: &[u8], server: &[u8]) -> Option<&'a AuthHash> {
    candidates.iter().find(|c| same(&server_hash(c, local, remote), server))
}

/// The encryption of one KLAP session.
/// key = SHA256("lsk"+local+remote+auth)[0:16]; iv = SHA256("iv"+…)[0:12] + seq; seq starts at the
/// int32 in its last 4 bytes; sig = SHA256("ldk"+…)[0:28].
pub struct KlapSession {
    pub key: [u8; 16],
    pub iv_base: [u8; 12],
    pub seq: i32,
    pub sig: [u8; 28],
}

impl KlapSession {
    pub fn new(local: &[u8], remote: &[u8], auth: &[u8]) -> Self {
        let k = sha256(&[b"lsk", local, remote, auth]);
        let iv = sha256(&[b"iv", local, remote, auth]);
        let s = sha256(&[b"ldk", local, remote, auth]);
        Self {
            key: k[..16].try_into().unwrap(),
            iv_base: iv[..12].try_into().unwrap(),
            seq: i32::from_be_bytes(iv[28..32].try_into().unwrap()),
            sig: s[..28].try_into().unwrap(),
        }
    }

    pub fn iv(&self, seq: i32) -> [u8; 16] {
        let mut v = [0u8; 16];
        v[..12].copy_from_slice(&self.iv_base);
        v[12..].copy_from_slice(&seq.to_be_bytes());
        v
    }

    /// Encrypts the next request: its sequence number and the body (signature + ciphertext).
    pub fn encrypt(&mut self, plain: &[u8]) -> (i32, Vec<u8>) {
        // Wraps like the device's signed counter.
        self.seq = self.seq.wrapping_add(1);
        let s = self.seq;
        let ct = cbc_encrypt(&self.key, &self.iv(s), plain);
        let mut out = sha256(&[&self.sig, &s.to_be_bytes(), &ct]).to_vec();
        out.extend(ct);
        (s, out)
    }

    /// Decrypts the reply to request `seq`: the first 32 bytes are the device's signature.
    pub fn decrypt(&self, seq: i32, body: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if body.len() <= 32 {
            return Err(CryptoError("response too short"));
        }
        cbc_decrypt(&self.key, &self.iv(seq), &body[32..])
    }
}

/// "TP_SESSIONID=…;TIMEOUT=86400" (or SESSIONID on some firmware) → ("TP_SESSIONID=…", 86400).
pub fn parse_cookie(headers: &[String], also_sessionid: bool) -> (Option<String>, Option<i64>) {
    let mut id = None;
    let mut timeout = None;
    for part in headers.iter().flat_map(|h| h.split(';')).map(str::trim) {
        let (k, v) = match part.split_once('=') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => (part, ""),
        };
        let is_id = k.eq_ignore_ascii_case("TP_SESSIONID") || (also_sessionid && k.eq_ignore_ascii_case("SESSIONID"));
        if is_id && !v.is_empty() && (id.is_none() || !also_sessionid) {
            id = Some(if also_sessionid { format!("{k}={v}") } else { format!("TP_SESSIONID={v}") });
        } else if k.eq_ignore_ascii_case("TIMEOUT") {
            timeout = v.parse::<i64>().ok();
        }
    }
    (id, timeout)
}

// ---------------------------------------------------------------- securePassthrough

/// What older firmware checks: hashes of the email and password, and the password itself only when
/// the user chose to keep it.
#[derive(Clone)]
pub struct LegacySecret {
    pub email_sha1: Vec<u8>,
    pub password_sha1: Vec<u8>,
    pub password: Option<String>,
}

impl LegacySecret {
    pub fn of(email: &str, password: &str, keep_password: bool) -> Self {
        Self { email_sha1: sha1(&[email.as_bytes()]).to_vec(), password_sha1: sha1(&[password.as_bytes()]).to_vec(), password: keep_password.then(|| password.to_string()) }
    }
}

/// A fresh RSA-1024 key pair for one handshake; the private key never leaves memory.
pub fn new_rsa() -> Rsa<Private> {
    Rsa::generate(1024).expect("RSA key")
}

/// The public key as python-kasa sends it: one line of Base64 DER between the PEM markers.
pub fn public_pem_one_line(k: &Rsa<Private>) -> String {
    format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", b64(&k.public_key_to_der().expect("der")))
}

/// The public key in ordinary PEM form, 64 characters a line (TP-Link's discovery request).
pub fn public_pem_lines(k: &Rsa<Private>) -> String {
    let b = b64(&k.public_key_to_der().expect("der"));
    let lines: Vec<&str> = b.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or("")).collect();
    format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", lines.join("\n"))
}

pub fn handshake_body(k: &Rsa<Private>) -> String {
    json!({"method": "handshake", "params": {"key": public_pem_one_line(k)}}).to_string()
}

/// The session's AES key and IV from the handshake reply's key.
pub fn passthrough_session_key(k: &Rsa<Private>, key_b64: &str) -> Result<([u8; 16], [u8; 16]), CryptoError> {
    let data = unb64(key_b64).ok_or(CryptoError("Base64"))?;
    let mut out = vec![0u8; k.size() as usize];
    let n = k.private_decrypt(&data, &mut out, Padding::PKCS1).map_err(|_| CryptoError("RSA"))?;
    if n != 32 {
        return Err(CryptoError("handshake key size"));
    }
    Ok((out[..16].try_into().unwrap(), out[16..32].try_into().unwrap()))
}

/// login_device's params: version 2 sends password2 with the SHA-1 hex of the password; version 1 the
/// password itself, which only exists when the user chose to keep it (None then).
pub fn passthrough_login_params(secret: &LegacySecret, v2: bool) -> Option<Value> {
    let user = b64(hex(&secret.email_sha1).as_bytes());
    if v2 {
        Some(json!({"password2": b64(hex(&secret.password_sha1).as_bytes()), "username": user}))
    } else {
        let pw = secret.password.as_ref()?;
        Some(json!({"password": b64(pw.as_bytes()), "username": user}))
    }
}

// ---------------------------------------------------------------- cameras: encrypt_type 3

/// The two values derived from the Tapo password that cameras check: MD5 and SHA-256 of it.
#[derive(Clone)]
pub struct CameraSecret {
    pub md5: Vec<u8>,
    pub sha256: Vec<u8>,
}

impl CameraSecret {
    pub fn of(password: &str) -> Self {
        Self { md5: md5(&[password.as_bytes()]).to_vec(), sha256: sha256(&[password.as_bytes()]).to_vec() }
    }
    pub fn md5_upper(&self) -> String {
        hex_upper(&self.md5)
    }
    pub fn sha256_upper(&self) -> String {
        hex_upper(&self.sha256)
    }
}

/// Always the literal "admin": the camera's own user for logins with the Tapo account's password.
pub const CAMERA_USER: &str = "admin";

pub fn sha256_upper(s: &str) -> String {
    hex_upper(&sha256(&[s.as_bytes()]))
}

pub fn md5_lower(s: &str) -> String {
    hex(&md5(&[s.as_bytes()]))
}

/// What the camera sends as device_confirm when it knows the password with hash `pwd_hash`.
pub fn device_confirm(cnonce: &str, nonce: &str, pwd_hash: &str) -> String {
    format!("{}{nonce}{cnonce}", sha256_upper(&format!("{cnonce}{pwd_hash}{nonce}")))
}

/// The digest_passwd of the second login step.
pub fn digest_passwd(cnonce: &str, nonce: &str, pwd_hash: &str) -> String {
    format!("{}{cnonce}{nonce}", sha256_upper(&format!("{pwd_hash}{cnonce}{nonce}")))
}

/// Which of the password's hashes the camera knows (SHA-256 first, then MD5), or None: then the login
/// stops before the password's digest is ever sent.
pub fn match_confirm(secret: &CameraSecret, cnonce: &str, nonce: &str, confirm: &str) -> Option<String> {
    [secret.sha256_upper(), secret.md5_upper()].into_iter().find(|h| same(device_confirm(cnonce, nonce, h).as_bytes(), confirm.as_bytes()))
}

/// The session after an encrypt_type 3 login: AES-128-CBC with key and IV from the nonces and the
/// password hash, and a Tapo_tag header over each request with its Seq.
pub struct CameraAesSession {
    pub key: [u8; 16],
    pub iv: [u8; 16],
    tag_prefix: String,
    pub seq: i64,
}

impl CameraAesSession {
    pub fn new(cnonce: &str, nonce: &str, pwd_hash: &str, start_seq: i64) -> Self {
        let hashed_key = sha256_upper(&format!("{cnonce}{pwd_hash}{nonce}"));
        let k = sha256(&[format!("lsk{cnonce}{nonce}{hashed_key}").as_bytes()]);
        let iv = sha256(&[format!("ivb{cnonce}{nonce}{hashed_key}").as_bytes()]);
        Self { key: k[..16].try_into().unwrap(), iv: iv[..16].try_into().unwrap(), tag_prefix: sha256_upper(&format!("{pwd_hash}{cnonce}")), seq: start_seq }
    }
    pub fn next_seq(&mut self) -> i64 {
        let s = self.seq;
        self.seq += 1;
        s
    }
    pub fn tag(&self, body: &str, seq: i64) -> String {
        sha256_upper(&format!("{}{body}{seq}", self.tag_prefix))
    }
    pub fn encrypt(&self, plain: &str) -> String {
        cbc_encrypt_b64(&self.key, &self.iv, plain.as_bytes())
    }
    pub fn decrypt(&self, text: &str) -> Result<String, CryptoError> {
        String::from_utf8(cbc_decrypt_b64(&self.key, &self.iv, text)?).map_err(|_| CryptoError("UTF-8"))
    }
}

// ---------------------------------------------------------------- cameras: TPAP

/// The user name sent in pake_register: MD5 of "admin" (lower-case hex), or SHA-256 upper-case when
/// the camera says user_hash_type 1.
pub fn tpap_user(user_hash_type: Option<i64>) -> String {
    if user_hash_type == Some(1) { sha256_upper(CAMERA_USER) } else { md5_lower(CAMERA_USER) }
}

/// The passcodes the Tapo app tries, in its order: MD5 (lower-case hex), then SHA-256 (upper-case).
pub fn tpap_passcodes(secret: &CameraSecret) -> Vec<String> {
    vec![hex(&secret.md5), secret.sha256_upper()]
}

/// SHA-256-crypt rounds a camera may ask for; more than this stops the login (it could keep a core busy
/// for minutes).
pub const MAX_CRYPT_ROUNDS: i64 = 1_000_000;
/// The PBKDF2 rounds the Tapo app assumes when pake_register doesn't name them.
pub const DEFAULT_ITERATIONS: i64 = 10_000;
/// At most this many PBKDF2 rounds.
pub const MAX_ITERATIONS: i64 = 100_000;

/// A transform or field TapoCtrl can't use; the text names it, never a secret.
#[derive(Debug)]
pub struct Unsupported(pub String);

fn text_of(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// What a camera asked for in extra_crypt, for an error message: its type, passwd_id and which
/// parameters it sent (names only; salts and keys are left out).
pub fn describe_extra_crypt(extra: &Value) -> String {
    let ty: String = text_of(extra.get("type")).unwrap_or_else(|| "?".into()).chars().take(40).collect();
    let params = extra.get("params").and_then(Value::as_object);
    let mut out = ty;
    if let Some(id) = params.and_then(|p| text_of(p.get("passwd_id"))) {
        out.push_str(" passwd_id=");
        out.push_str(&id.chars().take(10).collect::<String>());
    }
    if let Some(p) = params {
        let mut names: Vec<&String> = p.keys().collect();
        names.sort();
        let joined = names.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(",");
        if !joined.is_empty() {
            out.push_str(&format!(" [{}]", joined.chars().take(120).collect::<String>()));
        }
    }
    out
}

fn check_rounds(rounds: Option<i64>, extra: &Value) -> Result<(), Unsupported> {
    if let Some(r) = rounds.filter(|r| *r > MAX_CRYPT_ROUNDS) {
        return Err(Unsupported(format!("password transform {}, rounds={r}", describe_extra_crypt(extra))));
    }
    Ok(())
}

/// Salt and rounds from a crypt prefix such as "$5$rounds=5000$salt$" or "$5$salt$". A prefix without
/// the "$n$" marker is taken as the salt itself. None when there's no salt in it.
pub fn crypt_salt(prefix: Option<&str>, marker: &str) -> Option<(String, Option<i64>)> {
    let prefix = prefix.filter(|p| !p.is_empty())?;
    if prefix.starts_with('$') && !prefix.starts_with(marker) {
        return None;
    }
    let mut rest = prefix.strip_prefix(marker).unwrap_or(prefix);
    let mut rounds = None;
    if let Some(r) = rest.strip_prefix("rounds=") {
        let end = r.find('$')?;
        rounds = Some(r[..end].parse::<i64>().ok()?);
        rest = &r[end + 1..];
    }
    let salt = rest.split('$').next().unwrap_or("");
    if salt.is_empty() { None } else { Some((salt.to_string(), rounds)) }
}

/// Reads "$5$[rounds=N$]salt$…" into (salt, rounds).
#[cfg(test)]
pub fn parse_crypt_prefix(prefix: &str) -> Option<(String, Option<i64>)> {
    if !prefix.starts_with("$5$") {
        return None;
    }
    crypt_salt(Some(prefix), "$5$")
}

/// The SPAKE2+ credential for `passcode` and the camera's extra_crypt: none: the passcode itself;
/// password_shadow 1: MD5-crypt, 2: SHA-1 hex, 5: SHA-256-crypt, each with the camera's salt.
pub fn tpap_credential(passcode: &str, extra: Option<&Value>) -> Result<String, Unsupported> {
    let Some(extra) = extra.filter(|e| e.as_object().is_some_and(|o| !o.is_empty())) else { return Ok(passcode.to_string()) };
    let ty = text_of(extra.get("type")).map(|s| s.to_lowercase());
    let empty = serde_json::Map::new();
    let params = extra.get("params").and_then(Value::as_object).unwrap_or(&empty);
    if ty.as_deref() != Some("password_shadow") {
        return Err(Unsupported(format!("password transform {}", describe_extra_crypt(extra))));
    }
    let prefix = text_of(params.get("passwd_prefix"));
    let salt_param = text_of(params.get("passwd_salt")).filter(|s| !s.is_empty());
    let no_salt = || Unsupported(format!("password transform {}, no salt", describe_extra_crypt(extra)));
    match text_of(params.get("passwd_id")).and_then(|s| s.trim().parse::<i64>().ok()) {
        Some(1) => {
            let salt = crypt_salt(prefix.as_deref(), "$1$").map(|s| s.0).or(salt_param).ok_or_else(no_salt)?;
            Ok(md5_crypt(passcode.as_bytes(), &salt))
        }
        Some(2) => Ok(hex(&sha1(&[passcode.as_bytes()]))),
        Some(5) => {
            if let Some((salt, rounds)) = crypt_salt(prefix.as_deref(), "$5$") {
                check_rounds(rounds, extra)?;
                Ok(sha256_crypt(passcode.as_bytes(), &salt, rounds, rounds.is_some()))
            } else {
                let salt = salt_param.ok_or_else(no_salt)?;
                let rounds = text_of(params.get("passwd_rounds")).and_then(|s| s.parse::<i64>().ok());
                check_rounds(rounds, extra)?;
                Ok(sha256_crypt(passcode.as_bytes(), &salt, rounds, false))
            }
        }
        _ => Err(Unsupported(format!("password transform {}", describe_extra_crypt(extra)))),
    }
}

/// What a camera answered to pake_register, checked.
pub struct TpapRegistration {
    pub salt: Vec<u8>,
    pub device_share: Vec<u8>,
    pub device_random: Vec<u8>,
    pub iterations: i64,
    pub extra_crypt: Option<Value>,
}

/// Reads a pake_register result. Nothing that depends on the password has been sent at that point.
pub fn tpap_registration(result: &serde_json::Map<String, Value>) -> Result<TpapRegistration, Unsupported> {
    let text = |k: &str| text_of(result.get(k));
    let bytes = |k: &str| -> Result<Vec<u8>, Unsupported> {
        let mut keys: Vec<&String> = result.keys().collect();
        keys.sort();
        let names: String = keys.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(",").chars().take(160).collect();
        let v = text(k).ok_or_else(|| Unsupported(format!("no {k} (fields: {names})")))?;
        unb64(&v).ok_or_else(|| Unsupported(format!("{k} isn't Base64")))
    };
    let iterations = match text("iterations") {
        None => DEFAULT_ITERATIONS,
        Some(r) => r.trim().parse::<i64>().ok().filter(|i| (1..=MAX_ITERATIONS).contains(i)).ok_or_else(|| Unsupported(format!("iterations={}", r.chars().take(20).collect::<String>())))?,
    };
    if let Some(s) = text("cipher_suites").filter(|s| s.trim() != "1") {
        return Err(Unsupported(format!("cipher_suites={}", s.chars().take(20).collect::<String>())));
    }
    if let Some(e) = text("encryption").filter(|e| !e.eq_ignore_ascii_case("aes_128_ccm")) {
        return Err(Unsupported(format!("encryption={}", e.chars().take(40).collect::<String>())));
    }
    Ok(TpapRegistration {
        salt: bytes("dev_salt")?,
        device_share: bytes("dev_share")?,
        device_random: bytes("dev_random")?,
        iterations,
        extra_crypt: result.get("extra_crypt").filter(|v| v.is_object()).cloned(),
    })
}

// ---------------------------------------------------------------- HMAC, HKDF, PBKDF2

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    // HMAC pads a short key with zero bytes, so an empty key is the same as 32 zero bytes.
    let zero = [0u8; 32];
    let k = PKey::hmac(if key.is_empty() { &zero } else { key }).expect("hmac key");
    let mut s = Signer::new(MessageDigest::sha256(), &k).expect("hmac");
    s.update(data).expect("hmac");
    s.sign_to_vec().expect("hmac").try_into().unwrap_or([0; 32])
}

/// HKDF-SHA256 (RFC 5869). An empty salt means 32 zero bytes.
pub fn hkdf(ikm: &[u8], salt: &[u8], info: &[u8], length: usize) -> Vec<u8> {
    let prk = hmac_sha256(salt, ikm);
    let mut out = vec![];
    let mut t: Vec<u8> = vec![];
    let mut i = 1u8;
    while out.len() < length {
        let mut m = t.clone();
        m.extend_from_slice(info);
        m.push(i);
        t = hmac_sha256(&prk, &m).to_vec();
        out.extend_from_slice(&t);
        i = i.wrapping_add(1);
    }
    out.truncate(length);
    out
}

pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: usize, length: usize) -> Vec<u8> {
    let mut out = vec![0u8; length];
    openssl::pkcs5::pbkdf2_hmac(password, salt, iterations.max(1), MessageDigest::sha256(), &mut out).expect("pbkdf2");
    out
}

// ---------------------------------------------------------------- SHA-256-crypt and MD5-crypt

const CRYPT_B64: &[u8] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn to64(out: &mut String, mut v: u32, n: usize) {
    for _ in 0..n {
        out.push(CRYPT_B64[(v & 0x3f) as usize] as char);
        v >>= 6;
    }
}

/// SHA-256-crypt ("$5$", Drepper's specification) of `key` with `salt` (cut to 16 characters) and
/// `rounds` (5000 when None; then the result has no "rounds=" part). The whole "$5$[rounds=N$]salt$hash".
pub fn sha256_crypt(key: &[u8], salt: &str, rounds: Option<i64>, explicit_rounds: bool) -> String {
    assert!(rounds.unwrap_or(5000) <= MAX_CRYPT_ROUNDS, "too many rounds");
    let r = rounds.unwrap_or(5000).clamp(1000, 999_999_999) as usize;
    let explicit = rounds.is_some() && (rounds != Some(5000) || explicit_rounds);
    let s: Vec<u8> = salt.chars().take(16).collect::<String>().into_bytes();
    let rep = |d: &[u8], len: usize| -> Vec<u8> { (0..len).map(|i| d[i % 32]).collect() };
    let b = sha256(&[key, &s, key]);
    let mut h = Hasher::new(MessageDigest::sha256()).unwrap();
    h.update(key).unwrap();
    h.update(&s).unwrap();
    h.update(&rep(&b, key.len())).unwrap();
    let mut n = key.len();
    while n > 0 {
        h.update(if n & 1 == 1 { &b[..] } else { key }).unwrap();
        n >>= 1;
    }
    let a = h.finish().unwrap().to_vec();
    let mut hp = Hasher::new(MessageDigest::sha256()).unwrap();
    for _ in 0..key.len() {
        hp.update(key).unwrap();
    }
    let p = rep(&hp.finish().unwrap(), key.len());
    let mut hs = Hasher::new(MessageDigest::sha256()).unwrap();
    for _ in 0..16 + a[0] as usize {
        hs.update(&s).unwrap();
    }
    let sb = rep(&hs.finish().unwrap(), s.len());
    let mut c = a;
    for i in 0..r {
        let mut m = Hasher::new(MessageDigest::sha256()).unwrap();
        m.update(if i & 1 == 1 { &p } else { &c }).unwrap();
        if i % 3 != 0 {
            m.update(&sb).unwrap();
        }
        if i % 7 != 0 {
            m.update(&p).unwrap();
        }
        m.update(if i & 1 == 1 { &c } else { &p }).unwrap();
        c = m.finish().unwrap().to_vec();
    }
    let u = |i: usize| c[i] as u32;
    let mut enc = String::new();
    for o in [[0, 10, 20], [21, 1, 11], [12, 22, 2], [3, 13, 23], [24, 4, 14], [15, 25, 5], [6, 16, 26], [27, 7, 17], [18, 28, 8], [9, 19, 29]] {
        to64(&mut enc, (u(o[0]) << 16) | (u(o[1]) << 8) | u(o[2]), 4);
    }
    to64(&mut enc, (u(31) << 8) | u(30), 3);
    let rp = if explicit { format!("rounds={r}$") } else { String::new() };
    format!("$5${rp}{}${enc}", String::from_utf8_lossy(&s))
}

/// MD5-crypt ("$1$") of `key` with `salt` (cut to 8 characters). The whole "$1$salt$hash".
pub fn md5_crypt(key: &[u8], salt: &str) -> String {
    let s: Vec<u8> = salt.chars().take(8).collect::<String>().into_bytes();
    let alt = md5(&[key, &s, key]);
    let mut ctx = Hasher::new(MessageDigest::md5()).unwrap();
    ctx.update(key).unwrap();
    ctx.update(b"$1$").unwrap();
    ctx.update(&s).unwrap();
    let mut pl = key.len() as i64;
    while pl > 0 {
        ctx.update(&alt[..(pl.min(16) as usize)]).unwrap();
        pl -= 16;
    }
    let mut i = key.len();
    while i > 0 {
        if i & 1 == 1 {
            ctx.update(&[0]).unwrap();
        } else {
            ctx.update(&key[..1.min(key.len())]).unwrap();
        }
        i >>= 1;
    }
    let mut f = ctx.finish().unwrap().to_vec();
    for n in 0..1000 {
        let mut m = Hasher::new(MessageDigest::md5()).unwrap();
        m.update(if n & 1 == 1 { key } else { &f }).unwrap();
        if n % 3 != 0 {
            m.update(&s).unwrap();
        }
        if n % 7 != 0 {
            m.update(key).unwrap();
        }
        m.update(if n & 1 == 1 { &f } else { key }).unwrap();
        f = m.finish().unwrap().to_vec();
    }
    let u = |k: usize| f[k] as u32;
    let mut enc = String::new();
    for o in [[0, 6, 12], [1, 7, 13], [2, 8, 14], [3, 9, 15], [4, 10, 5]] {
        to64(&mut enc, (u(o[0]) << 16) | (u(o[1]) << 8) | u(o[2]), 4);
    }
    to64(&mut enc, u(11), 2);
    format!("$1${}${enc}", String::from_utf8_lossy(&s))
}

// ---------------------------------------------------------------- AES-128-CCM (12-byte nonce, 16-byte tag, no AAD)

fn aes_block(key: &[u8]) -> impl Fn(&[u8]) -> [u8; 16] + '_ {
    move |block: &[u8]| {
        let mut c = Crypter::new(Cipher::aes_128_ecb(), Mode::Encrypt, key, None).expect("aes");
        c.pad(false);
        let mut out = vec![0u8; 32];
        let n = c.update(block, &mut out).expect("aes");
        let m = c.finalize(&mut out[n..]).expect("aes");
        out[..n + m].try_into().unwrap_or([0; 16])
    }
}

fn ccm_counter(nonce: &[u8], i: u32) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0] = 2;
    b[1..13].copy_from_slice(nonce);
    b[13] = (i >> 16) as u8;
    b[14] = (i >> 8) as u8;
    b[15] = i as u8;
    b
}

fn ccm_mac(e: &impl Fn(&[u8]) -> [u8; 16], nonce: &[u8], plain: &[u8]) -> [u8; 16] {
    let len = plain.len() as u32;
    let mut b0 = [0u8; 16];
    // Flags: no associated data, M' = (16 - 2) / 2 = 7, L' = 3 - 1 = 2.
    b0[0] = 0x3a;
    b0[1..13].copy_from_slice(nonce);
    b0[13] = (len >> 16) as u8;
    b0[14] = (len >> 8) as u8;
    b0[15] = len as u8;
    let mut x = e(&b0);
    for chunk in plain.chunks(16) {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        for k in 0..16 {
            block[k] ^= x[k];
        }
        x = e(&block);
    }
    x
}

fn ccm_ctr(e: &impl Fn(&[u8]) -> [u8; 16], nonce: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for (i, chunk) in data.chunks(16).enumerate() {
        let s = e(&ccm_counter(nonce, i as u32 + 1));
        out.extend(chunk.iter().zip(s.iter()).map(|(a, b)| a ^ b));
    }
    out
}

/// Ciphertext followed by its 16-byte tag.
pub fn ccm_encrypt(key: &[u8], nonce: &[u8], plain: &[u8]) -> Vec<u8> {
    let e = aes_block(key);
    let t = ccm_mac(&e, nonce, plain);
    let s0 = e(&ccm_counter(nonce, 0));
    let mut out = ccm_ctr(&e, nonce, plain);
    out.extend((0..16).map(|i| t[i] ^ s0[i]));
    out
}

/// The plaintext, or an error when the tag doesn't match.
pub fn ccm_decrypt(key: &[u8], nonce: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if data.len() < 16 {
        return Err(CryptoError("CCM: too short"));
    }
    let e = aes_block(key);
    let (ct, tag) = data.split_at(data.len() - 16);
    let plain = ccm_ctr(&e, nonce, ct);
    let t = ccm_mac(&e, nonce, &plain);
    let s0 = e(&ccm_counter(nonce, 0));
    let want: Vec<u8> = (0..16).map(|i| t[i] ^ s0[i]).collect();
    if !same(&want, tag) {
        return Err(CryptoError("CCM: tag mismatch"));
    }
    Ok(plain)
}

// ---------------------------------------------------------------- SPAKE2+ (RFC 9383) on P-256

const M_HEX: &str = "02886e2f97ace46e55ba9dd7242579f2993b64e16ef3dcab95afd497333d8fa12f";
const N_HEX: &str = "03d8bbd6c639c62937b04d997f38c3770719c629d7014d49a24b4f98baa1292b49";

pub fn p256() -> EcGroup {
    EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("P-256")
}

/// SEC1 point (uncompressed 65 bytes or compressed 33), or None when it isn't one on the curve.
pub fn decode_point(group: &EcGroup, b: &[u8]) -> Option<EcPoint> {
    let ok = (b.len() == 65 && b[0] == 4) || (b.len() == 33 && (b[0] == 2 || b[0] == 3));
    if !ok {
        return None;
    }
    let mut ctx = BigNumContext::new().ok()?;
    let p = EcPoint::from_bytes(group, b, &mut ctx).ok()?;
    if !p.is_on_curve(group, &mut ctx).ok()? || p.is_infinity(group) {
        return None;
    }
    Some(p)
}

pub fn encode_point(group: &EcGroup, p: &EcPoint) -> Vec<u8> {
    let mut ctx = BigNumContext::new().expect("bn");
    p.to_bytes(group, PointConversionForm::UNCOMPRESSED, &mut ctx).expect("point")
}

/// `k`·`p` (`p` None: the generator). None when the result is the point at infinity.
#[allow(deprecated)]
pub fn mul(group: &EcGroup, k: &BigNum, p: Option<&EcPoint>) -> Option<EcPoint> {
    let mut ctx = BigNumContext::new().ok()?;
    let mut r = EcPoint::new(group).ok()?;
    match p {
        Some(p) => r.mul(group, p, k, &ctx).ok()?,
        None => r.mul_generator(group, k, &ctx).ok()?,
    }
    let _ = &mut ctx;
    if r.is_infinity(group) { None } else { Some(r) }
}

pub fn add(group: &EcGroup, a: &EcPoint, b: &EcPoint) -> Option<EcPoint> {
    let mut ctx = BigNumContext::new().ok()?;
    let mut r = EcPoint::new(group).ok()?;
    r.add(group, a, b, &mut ctx).ok()?;
    if r.is_infinity(group) { None } else { Some(r) }
}

#[allow(deprecated)]
pub fn neg(group: &EcGroup, a: &EcPoint) -> Option<EcPoint> {
    let ctx = BigNumContext::new().ok()?;
    let mut r = openssl::ec::EcPointRef::to_owned(a, group).ok()?;
    r.invert(group, &ctx).ok()?;
    Some(r)
}

pub fn order(group: &EcGroup) -> BigNum {
    let mut ctx = BigNumContext::new().expect("bn");
    let mut n = BigNum::new().expect("bn");
    group.order(&mut n, &mut ctx).expect("order");
    n
}

/// `v` as exactly 32 big-endian bytes.
pub fn fixed(v: &BigNum) -> Vec<u8> {
    let raw = v.to_vec();
    if raw.len() >= 32 {
        raw[raw.len() - 32..].to_vec()
    } else {
        let mut out = vec![0u8; 32 - raw.len()];
        out.extend(raw);
        out
    }
}

fn reduce(bytes: &[u8], n: &BigNum) -> BigNum {
    let mut ctx = BigNumContext::new().expect("bn");
    let v = BigNum::from_slice(bytes).expect("bn");
    let mut r = BigNum::new().expect("bn");
    r.nnmod(&v, n, &mut ctx).expect("mod");
    r
}

/// w0 and w1: the two 40-byte halves of PBKDF2(credential, salt, iterations, 80), each reduced mod n.
pub fn w0w1(credential: &str, salt: &[u8], iterations: i64) -> (BigNum, BigNum) {
    let dk = pbkdf2_sha256(credential.as_bytes(), salt, iterations as usize, 80);
    let n = order(&p256());
    (reduce(&dk[..40], &n), reduce(&dk[40..], &n))
}

/// The context TPAP binds the exchange to: SHA256("PAKE V1" + user_random + dev_random).
pub fn spake_context(user_random: &[u8], device_random: &[u8]) -> [u8; 32] {
    sha256(&[b"PAKE V1", user_random, device_random])
}

/// What the client holds after one SPAKE2+ exchange.
pub struct Spake2pProof {
    pub share: Vec<u8>,
    pub confirm: [u8; 32],
    pub shared_key: Vec<u8>,
    verifier_confirm_key: Vec<u8>,
}

impl Spake2pProof {
    /// Whether the camera proved that it knows the same password.
    pub fn verify(&self, device_confirm: &[u8]) -> bool {
        same(&hmac_sha256(&self.verifier_confirm_key, &self.share), device_confirm)
    }
}

/// The SPAKE2+ transcript hash and what follows from it (both sides compute the same).
pub fn spake_keys(context: &[u8], prover_id: &[u8], verifier_id: &[u8], share: &[u8], y: &[u8], z: &[u8], v: &[u8], w0: &[u8]) -> ([u8; 32], Vec<u8>, Vec<u8>) {
    let group = p256();
    let m = encode_point(&group, &decode_point(&group, &unhex(M_HEX)).expect("M"));
    let n = encode_point(&group, &decode_point(&group, &unhex(N_HEX)).expect("N"));
    let mut tt = vec![];
    for item in [context, prover_id, verifier_id, &m, &n, share, y, z, v, w0] {
        tt.extend((item.len() as u64).to_le_bytes());
        tt.extend_from_slice(item);
    }
    let ke = sha256(&[&tt]);
    let conf = hkdf(&ke, &[], b"ConfirmationKeys", 64);
    let shared = hkdf(&ke, &[], b"SharedKey", 32);
    (ke, conf, shared)
}

pub fn spake_m() -> EcPoint {
    let g = p256();
    decode_point(&g, &unhex(M_HEX)).expect("M")
}

pub fn spake_n() -> EcPoint {
    let g = p256();
    decode_point(&g, &unhex(N_HEX)).expect("N")
}

/// One SPAKE2+ exchange (the prover's side) with the random scalar `x`. None when the device's share
/// isn't a usable point (then the login stops).
pub fn spake_prove(w0: &BigNum, w1: &BigNum, x: &BigNum, context: &[u8], prover_id: &[u8], verifier_id: &[u8], verifier_share: &[u8]) -> Option<Spake2pProof> {
    let g = p256();
    let y = decode_point(&g, verifier_share)?;
    let xg = mul(&g, x, None)?;
    let w0m = mul(&g, w0, Some(&spake_m()))?;
    let share = add(&g, &xg, &w0m)?;
    let w0n = mul(&g, w0, Some(&spake_n()))?;
    let unmasked = add(&g, &y, &neg(&g, &w0n)?)?;
    let z = mul(&g, x, Some(&unmasked))?;
    let v = mul(&g, w1, Some(&unmasked))?;
    let share_b = encode_point(&g, &share);
    let y_b = encode_point(&g, &y);
    let (_, conf, shared) = spake_keys(context, prover_id, verifier_id, &share_b, &y_b, &encode_point(&g, &z), &encode_point(&g, &v), &fixed(w0));
    Some(Spake2pProof { confirm: hmac_sha256(&conf[..32], &y_b), share: share_b, shared_key: shared, verifier_confirm_key: conf[32..].to_vec() })
}

/// A random scalar in [1, n).
pub fn random_scalar() -> BigNum {
    let n = order(&p256());
    let mut ctx = BigNumContext::new().expect("bn");
    let mut nm1 = BigNum::new().unwrap();
    nm1.checked_sub(&n, &BigNum::from_u32(1).unwrap()).unwrap();
    let v = BigNum::from_slice(&random(32)).unwrap();
    let mut r = BigNum::new().unwrap();
    r.nnmod(&v, &nm1, &mut ctx).unwrap();
    let mut out = BigNum::new().unwrap();
    out.checked_add(&r, &BigNum::from_u32(1).unwrap()).unwrap();
    out
}

/// The encrypted channel after a TPAP login: AES-128-CCM with key and base nonce from HKDF of the shared
/// key. Each request carries its 4-byte sequence number, then ciphertext and tag.
pub struct TpapSession {
    pub key: Vec<u8>,
    base_nonce: Vec<u8>,
    pub seq: i32,
}

impl TpapSession {
    pub fn new(shared_key: &[u8], start_seq: i32) -> Self {
        let key = hkdf(shared_key, b"tp-kdf-salt-aes128-key", b"tp-kdf-info-aes128-key", 32)[..16].to_vec();
        let base_nonce = hkdf(shared_key, b"tp-kdf-salt-aes128-iv", b"tp-kdf-info-aes128-iv", 32)[..12].to_vec();
        Self { key, base_nonce, seq: start_seq }
    }
    pub fn nonce(&self, seq: i32) -> Vec<u8> {
        let mut n = self.base_nonce[..8].to_vec();
        n.extend(seq.to_be_bytes());
        n
    }
    /// The next request body and its sequence number.
    pub fn encrypt(&mut self, plain: &[u8]) -> (i32, Vec<u8>) {
        let s = self.seq;
        self.seq = self.seq.wrapping_add(1);
        let mut out = s.to_be_bytes().to_vec();
        out.extend(ccm_encrypt(&self.key, &self.nonce(s), plain));
        (s, out)
    }
    /// The reply to request `seq`.
    pub fn decrypt(&self, seq: i32, body: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if body.len() < 20 {
            return Err(CryptoError("TPAP: reply too short"));
        }
        if i32::from_be_bytes(body[..4].try_into().unwrap()) != seq {
            return Err(CryptoError("TPAP: reply to another request"));
        }
        ccm_decrypt(&self.key, &self.nonce(seq), &body[4..])
    }
}

// ---------------------------------------------------------------- CRC32 (TP-Link's discovery header)

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    //! Known answers from the Android app's tests (KlapCryptoTest, CameraCryptoTest): computed independently
    //! with .NET, python-kasa, pytapo, the tapo crate and RFC 9383.
    use super::*;

    const EMAIL: &str = "user@example.com";
    const PW: &str = "hunter2";

    fn seeds() -> (Vec<u8>, Vec<u8>) {
        ((0u8..16).collect(), (16u8..32).collect())
    }

    #[test]
    fn klap_hashes_and_session() {
        assert_eq!(hex(&auth_hash_v2(EMAIL, PW)), "b49b2da16ee8155335c944a908c08fb4d18ea952ca0f73b60c8f77d08642e781");
        assert_eq!(hex(&auth_hash_v1(EMAIL, PW)), "c365c2d8159d185d19139d3d3ef3d6db");
        let (l, r) = seeds();
        let hs = auth_hashes(EMAIL, PW);
        assert_eq!(hex(&server_hash(&hs[0], &l, &r)), "f55f1932e0bebe2e755839cf79f0ac918e136ae7038f9effbe21bf1285b3a1c2");
        assert_eq!(hex(&client_hash(&hs[0], &l, &r)), "94bdb61c3b7f1fbe093dfc783d8dd91f8fb9141d0f99ccad01f0831c1c3dbcbe");
        assert_eq!(hex(&server_hash(&hs[1], &l, &r)), "f38b5a8f75dc99643ed238d557b330563c40e6f4e9381e1ea7c808781e7721e9");
        assert_eq!(hex(&client_hash(&hs[1], &l, &r)), "896a5d90b80b90f109801e2744a67c5da313fb7e1b124cf991dab8406fe4b960");
        assert_eq!(klap_match(&hs, &l, &r, &unhex("f38b5a8f75dc99643ed238d557b330563c40e6f4e9381e1ea7c808781e7721e9")).unwrap().version, KlapVersion::V1);
        assert_eq!(klap_match(&hs, &l, &r, &unhex("f55f1932e0bebe2e755839cf79f0ac918e136ae7038f9effbe21bf1285b3a1c2")).unwrap().version, KlapVersion::V2);
        assert!(klap_match(&auth_hashes(EMAIL, "wrong"), &l, &r, &unhex("f55f1932e0bebe2e755839cf79f0ac918e136ae7038f9effbe21bf1285b3a1c2")).is_none());
        let mut s = KlapSession::new(&l, &r, &auth_hash_v2(EMAIL, PW));
        assert_eq!(hex(&s.key), "bdaeeb0da10915fe4267dfdaa22a3586");
        assert_eq!(hex(&s.iv_base), "1cc7a7e88ef0916075821790");
        assert_eq!(s.seq, -1214602357);
        assert_eq!(hex(&s.sig), "419634a6c004241f729c2344210d6dab5557bbff9de2d4fb41bbb189");
        let (seq, body) = s.encrypt(br#"{"method":"get_device_info"}"#);
        assert_eq!(seq, -1214602356);
        assert_eq!(hex(&body), "4a9557ab0c4032934d2492030180a48b954b109b6c3b06921cc71ad321c2cd9d1b303cb7964666646cc7b197a94ec8b5022041706736544b70a31400646797cb");
        let reply = unhex(&format!("{}{}", "00".repeat(32), "be9010eb9d32817e6f67fcd3061326525b2f0b8c968a1cc6b80f3caf81ddf06b9bbffd1a4a3f283a0954b55617289bb1"));
        assert_eq!(s.decrypt(-1214602356, &reply).unwrap(), br#"{"error_code":0,"result":{"device_on":true}}"#);
        let mut w = KlapSession::new(&l, &r, &[7u8; 32]);
        w.seq = i32::MAX;
        let (seq, b) = w.encrypt(b"x");
        assert_eq!(seq, i32::MIN);
        assert_eq!(w.decrypt(seq, &b).unwrap(), b"x");
    }

    #[test]
    fn cookies() {
        assert_eq!(parse_cookie(&["TP_SESSIONID=ABCDEF0123;TIMEOUT=86400".into()], false), (Some("TP_SESSIONID=ABCDEF0123".into()), Some(86400)));
        assert_eq!(parse_cookie(&[], false), (None, None));
        assert_eq!(parse_cookie(&["SESSIONID=abc;TIMEOUT=1440".into()], true), (Some("SESSIONID=abc".into()), Some(1440)));
    }

    #[test]
    fn spake2p_rfc9383() {
        let bn = |h: &str| BigNum::from_hex_str(h).unwrap();
        let p = spake_prove(
            &bn("bb8e1bbcf3c48f62c08db243652ae55d3e5586053fca77102994f23ad95491b3"),
            &bn("7e945f34d78785b8a3ef44d0df5a1a97d6b3b460409a345ca7830387a74b1dba"),
            &bn("d1232c8e8693d02368976c174e2088851b8365d0d79a9eee709c6a05a2fad539"),
            b"SPAKE2+-P256-SHA256-HKDF-SHA256-HMAC-SHA256 Test Vectors",
            b"client",
            b"server",
            &unhex("04c0f65da0d11927bdf5d560c69e1d7d939a05b0e88291887d679fcadea75810fb5cc1ca7494db39e82ff2f50665255d76173e09986ab46742c798a9a68437b048"),
        )
        .unwrap();
        assert_eq!(hex(&p.share), "04ef3bd051bf78a2234ec0df197f7828060fe9856503579bb1733009042c15c0c1de127727f418b5966afadfdd95a6e4591d171056b333dab97a79c7193e341727");
        assert_eq!(hex(&p.confirm), "926cc713504b9b4d76c9162ded04b5493e89109f6d89462cd33adc46fda27527");
        assert_eq!(hex(&p.shared_key), "0c5f8ccd1413423a54f6c1fb26ff01534a87f893779c6e68666d772bfd91f3e7");
        assert!(p.verify(&unhex("9747bcc4f8fe9f63defee53ac9b07876d907d55047e6ff2def2e7529089d3e68")));
        assert!(!p.verify(&p.confirm));
    }

    #[test]
    fn w0w1_and_bad_shares() {
        let (w0, w1) = w0w1("f3bbbd66a63d4bf1747940578ec3d0103530e21d", b"0123456789abcdef", 3000);
        assert_eq!(hex(&fixed(&w0)), "f01588c03f935783a7c530a83ab1ade1a3261b13005521b6946dc5c7ad259f2c");
        assert_eq!(hex(&fixed(&w1)), "de9bd4a17ba3b23e2a26fbf5ae94010c68f5e0e34388fe6ec227fcb45bd0b42e");
        let mut not_on_curve = vec![4u8];
        not_on_curve.extend([1u8; 64]);
        let one = BigNum::from_u32(1).unwrap();
        let ten = BigNum::from_u32(10).unwrap();
        assert!(spake_prove(&one, &BigNum::from_u32(2).unwrap(), &ten, &[0; 32], &[], &[], &not_on_curve).is_none());
        let (w0, w1) = w0w1("credential", &[0u8; 16], 1);
        let g = p256();
        let share = encode_point(&g, &mul(&g, &w0, Some(&spake_n())).unwrap());
        assert!(spake_prove(&w0, &w1, &ten, &[0; 32], &[], &[], &share).is_none());
        assert!(decode_point(&g, &[0u8; 10]).is_none());
    }

    #[test]
    fn tpap_exchange_matches_pytapo() {
        let secret = CameraSecret::of(PW);
        let extra: Value = serde_json::from_str(r#"{"type":"password_shadow","params":{"passwd_id":5,"passwd_prefix":"$5$SanLv2iJ5eS/8F85$"}}"#).unwrap();
        let cred = tpap_credential(&tpap_passcodes(&secret)[0], Some(&extra)).unwrap();
        assert_eq!(cred, "$5$SanLv2iJ5eS/8F85$knSHifj.eymprrT5pR/vHECT/yy4QYlHPBlufMkQEB7");
        let salt: Vec<u8> = (0u8..16).collect();
        let (w0, w1) = w0w1(&cred, &salt, 1000);
        let g = p256();
        let dev = encode_point(&g, &mul(&g, &BigNum::from_u32(7).unwrap(), None).unwrap());
        let p = spake_prove(&w0, &w1, &BigNum::from_u32(12346).unwrap(), &spake_context(&[0x11; 32], &[0x22; 32]), &[], &[], &dev).unwrap();
        assert_eq!(hex(&p.share), "042c517d83a6fdc2d18df72cef9ec203b340a2c4167feefd63930b82a457fa9776604f35c722cfa52a8c218896307e9c91131fd0daae7f012365846a326075dd08");
        assert_eq!(hex(&p.confirm), "d20b2ab0acbb942ced659e8ee258f74bbdd4ba1e89a494f45eeb10942a8b48ee");
        assert_eq!(hex(&p.shared_key), "85a58bb26844e99cd49d243c5debf2de59e0f607cb16a7d52b72bda5ea773f84");
        let mut s = TpapSession::new(&p.shared_key, 5);
        assert_eq!(hex(&s.key), "bf8e794e4a57479b8ede34579ff78c90");
        assert_eq!(hex(&s.nonce(5)), "b2a8e52de17fe8c600000005");
        let (seq, body) = s.encrypt(br#"{"method":"multipleRequest"}"#);
        assert_eq!(seq, 5);
        assert_eq!(hex(&body), "00000005eb77a077d9b3af24b29bc3d8df20657ef2b608d57e8e274662e5301ad4e8fc275e40532fce249e65641bd120");
        assert_eq!(s.seq, 6);
    }

    #[test]
    fn ccm_known_answer() {
        let key: Vec<u8> = (0u8..32).collect();
        let mut s = TpapSession::new(&key, 0x01020304);
        let msg = br#"{"method":"get_device_info"}"#;
        let (seq, body) = s.encrypt(msg);
        assert_eq!(hex(&body), "01020304c0331c1c36a5df4ce0c68e5a27b2667ebf842dc994a3fd24b9e860a60fab76d4b66b9b669d95cca10c012f13");
        assert_eq!(s.decrypt(seq, &body).unwrap(), msg);
        assert!(s.decrypt(seq + 1, &body).is_err());
        let mut bad = body.clone();
        bad[10] ^= 1;
        assert!(s.decrypt(seq, &bad).is_err());
        assert!(s.decrypt(0, &[0u8; 19]).is_err());
    }

    #[test]
    fn crypt_vectors() {
        assert_eq!(sha256_crypt(b"Hello world!", "saltstring", None, false), "$5$saltstring$5B8vYYiY.CVt1RlTTf8KbXBH3hsxY/GNooZaBBGWEc5");
        assert_eq!(sha256_crypt(b"Hello world!", "saltstringsaltstring", Some(10000), false), "$5$rounds=10000$saltstringsaltst$3xv.VbSHBb41AL9AvLeujZkZRBAwqFMz2.opqey6IcA");
        assert_eq!(sha256_crypt(b"hunter2", "SanLv2iJ5eS/8F85", Some(5000), false), "$5$SanLv2iJ5eS/8F85$bpyBLtYAtKvh8tnNopK6r.tH3KYe39JLToe4minczu6");
        assert_eq!(parse_crypt_prefix("$5$rounds=10000$saltstring$"), Some(("saltstring".into(), Some(10000))));
        assert_eq!(parse_crypt_prefix("$5$abc$"), Some(("abc".into(), None)));
        assert_eq!(parse_crypt_prefix("$6$abc$"), None);
        // openssl passwd -1 -salt saltsalt password
        assert_eq!(md5_crypt(b"password", "saltsalt"), "$1$saltsalt$qjXMvbEw8oaL.CzflDtaK/");
    }

    #[test]
    fn credential_transforms() {
        let pc = "2ab96390c7dbe3439de74d0c9b0b1767";
        assert_eq!(tpap_credential(pc, None).unwrap(), pc);
        let sha1x: Value = serde_json::from_str(r#"{"type":"password_shadow","params":{"passwd_id":2}}"#).unwrap();
        assert_eq!(tpap_credential("hunter2", Some(&sha1x)).unwrap(), "f3bbbd66a63d4bf1747940578ec3d0103530e21d");
        for bad in [r#"{"type":"password_shadow","params":{"passwd_id":3}}"#, r#"{"type":"other"}"#, r#"{"type":"password_shadow","params":{"passwd_id":5}}"#] {
            assert!(tpap_credential(pc, Some(&serde_json::from_str(bad).unwrap())).is_err(), "{bad}");
        }
        let secret = CameraSecret::of(PW);
        assert_eq!(tpap_passcodes(&secret), vec!["2ab96390c7dbe3439de74d0c9b0b1767".to_string(), "F52FBD32B2B3B86FF88EF6C490628285F482AF15DDCB29541F94BCF526A3F6C7".into()]);
        assert_eq!(tpap_user(None), "21232f297a57a5a743894a0e4a801fc3");
        assert_eq!(tpap_user(Some(1)), "8C6976E5B5410415BDE908BD4DEE15DFB167A9C873FC4BB8A81F6F2AB448A918");
    }

    #[test]
    fn secure_login_matches_python_kasa() {
        let secret = CameraSecret::of(PW);
        let (cn, sn) = ("AAAA1111BBBB2222", "CCCC3333DDDD4444");
        assert_eq!(secret.md5_upper(), "2AB96390C7DBE3439DE74D0C9B0B1767");
        let confirm = "F3469D3490DC4E6275104C529BDD8064CC5B1D1621A79A497F7C57E9C1BEF0B3CCCC3333DDDD4444AAAA1111BBBB2222";
        assert_eq!(device_confirm(cn, sn, &secret.sha256_upper()), confirm);
        assert_eq!(match_confirm(&secret, cn, sn, confirm), Some(secret.sha256_upper()));
        assert_eq!(match_confirm(&secret, cn, sn, &device_confirm(cn, sn, &secret.md5_upper())), Some(secret.md5_upper()));
        assert_eq!(match_confirm(&CameraSecret::of("other"), cn, sn, confirm), None);
        assert_eq!(digest_passwd(cn, sn, &secret.sha256_upper()), "032AEA43C2E3C5A43FA7A31F66C9227C0EDF125CD32513BA957392956187FB1EAAAA1111BBBB2222CCCC3333DDDD4444");
        let mut s = CameraAesSession::new(cn, sn, &secret.sha256_upper(), 100);
        assert_eq!(hex(&s.key), "2f8a3d0c48b10755db821635dff6e1c3");
        assert_eq!(hex(&s.iv), "254423ec9e305972bf73d05f9c7ac6ed");
        assert_eq!(s.tag(r#"{"method":"test"}"#, 100), "BF3640E38D8354EA1AFA20B06ADABE0B9C9BFD61E3C2148ABEAF8150A19435E2");
        assert_eq!(s.encrypt(r#"{"method":"multipleRequest"}"#), "Fe5qv9CghrG7SkBHA0USO+7zG66+m5F8qtf7nXw2Hys=");
        assert_eq!(s.decrypt("Fe5qv9CghrG7SkBHA0USO+7zG66+m5F8qtf7nXw2Hys=").unwrap(), r#"{"method":"multipleRequest"}"#);
        assert_eq!(s.next_seq(), 100);
        assert_eq!(s.next_seq(), 101);
    }

    #[test]
    fn passthrough_login_matches_python_kasa() {
        let keep = LegacySecret::of(EMAIL, PW, true);
        assert_eq!(passthrough_login_params(&keep, false).unwrap().to_string(), r#"{"password":"aHVudGVyMg==","username":"NjNhNzEwNTY5MjYxYTI0YjM3NjYyNzViNzAwMGNlOGQ3YjMyZTJmNw=="}"#);
        let v2 = passthrough_login_params(&keep, true).unwrap();
        assert_eq!(v2.to_string(), r#"{"password2":"ZjNiYmJkNjZhNjNkNGJmMTc0Nzk0MDU3OGVjM2QwMTAzNTMwZTIxZA==","username":"NjNhNzEwNTY5MjYxYTI0YjM3NjYyNzViNzAwMGNlOGQ3YjMyZTJmNw=="}"#);
        let hashes = LegacySecret::of(EMAIL, PW, false);
        assert!(hashes.password.is_none());
        assert!(passthrough_login_params(&hashes, false).is_none());
        assert_eq!(passthrough_login_params(&hashes, true).unwrap(), v2);
    }

    #[test]
    fn passthrough_handshake_round_trip() {
        let k = new_rsa();
        let body = handshake_body(&k);
        assert_eq!(body.len(), 314);
        assert!(body.starts_with("{\"method\":\"handshake\",\"params\":{\"key\":\"-----BEGIN PUBLIC KEY-----\\n"));
        let mut kv = [1u8; 16].to_vec();
        kv.extend([2u8; 16]);
        let mut enc = vec![0u8; 128];
        let n = k.public_encrypt(&kv, &mut enc, Padding::PKCS1).unwrap();
        let (key, iv) = passthrough_session_key(&k, &b64(&enc[..n])).unwrap();
        assert_eq!(key, [1u8; 16]);
        assert_eq!(iv, [2u8; 16]);
        assert_eq!(cbc_decrypt_b64(&key, &iv, &cbc_encrypt_b64(&key, &iv, b"hello")).unwrap(), b"hello");
    }

    #[test]
    fn crc() {
        assert_eq!(crc32(b"123456789"), 0xCBF43926);
    }
}
