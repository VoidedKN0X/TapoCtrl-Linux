// SPDX-License-Identifier: GPL-3.0-only
//! A camera's live picture (CameraStream.kt): the camera's own stream port, 8800, the one the Tapo
//! app uses. It needs only what TapoCtrl already keeps (the MD5 and SHA-256 of the account
//! password): no separate "camera account", no RTSP.
//!
//! 1. `POST /stream` → `401` with a Digest challenge (`encrypt_type="3"` on newer firmware).
//! 2. The same request on the same connection with `Authorization: Digest username="admin" …`
//!    (RFC 7616, MD5); the password is the upper-case hex MD5 of the account password, or its
//!    SHA-256 for `encrypt_type="3"`. → `200` with `Key-Exchange: … nonce="N"`.
//! 3. The picture is asked for with one multipart part (JSON), and arrives as `video/mp2t` parts,
//!    each encrypted on its own with AES-128-CBC: key MD5("N:PW"), IV MD5("admin:N"), PKCS#7.
//!
//! [Stream] is a blocking reader of the decrypted MPEG transport stream (H.264 or H.265 video; the
//! sound is left alone). Nothing is written to the camera except the sign-in and the one request.
//! Cameras that answer `username="none"` use a password built into every camera: TapoCtrl
//! deliberately doesn't carry it and says the camera isn't supported.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use crate::tapo::crypto::{self, CameraSecret};

pub const PORT: u16 = 8800;
const CLIENT_BOUNDARY: &str = "--client-stream-boundary--";
const DEVICE_BOUNDARY: &str = "--device-stream-boundary--";
/// No single part of a stream is anywhere near this; a larger length is a broken stream.
const MAX_PART: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Nothing answers on the stream port (camera off, another network, port closed).
    Unreachable,
    /// The camera refused the account (another Tapo account, or a changed password).
    WrongAccount,
    /// The camera wants the built-in password or answered something else: not supported.
    NotUnderstood,
    /// The stream stopped (camera restarted, Wi-Fi gone, privacy mode turned on).
    Ended,
    /// The video arrives but this phone's player can't show it.
    NotPlayable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Hd,
    Sd,
}

/// The decrypted transport stream of one camera, until it ends or is dropped.
pub struct Stream {
    reader: BufReader<TcpStream>,
    key: [u8; 16],
    iv: [u8; 16],
    pending: Vec<u8>,
    at: usize,
    ended: bool,
}

/// The value of `name="…"` (or `name=…` up to a comma or space) in a header.
fn param(header: &str, name: &str) -> Option<String> {
    for (i, _) in header.match_indices(name) {
        // A whole name: "nonce" must not match inside "cnonce".
        if i > 0 && header.as_bytes()[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        let rest = header[i + name.len()..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        return Some(match rest.strip_prefix('"') {
            Some(q) => q.split('"').next().unwrap_or("").to_string(),
            None => rest.split([',', ' ']).next().unwrap_or("").to_string(),
        });
    }
    None
}

struct Head {
    status: u16,
    headers: Vec<(String, String)>,
}

impl Head {
    fn get(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn read_line(r: &mut impl BufRead) -> Result<String, Problem> {
    let mut line = Vec::new();
    let n = r.take(16 * 1024).read_until(b'\n', &mut line).map_err(|_| Problem::Ended)?;
    if n == 0 {
        return Err(Problem::Ended);
    }
    Ok(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string())
}

/// Header lines up to the empty line.
fn read_headers(r: &mut impl BufRead) -> Result<Vec<(String, String)>, Problem> {
    let mut out = vec![];
    loop {
        let line = read_line(r)?;
        if line.is_empty() {
            return Ok(out);
        }
        if let Some((k, v)) = line.split_once(':') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
        if out.len() > 64 {
            return Err(Problem::NotUnderstood);
        }
    }
}

fn read_head(r: &mut impl BufRead) -> Result<Head, Problem> {
    let first = read_line(r)?;
    let status = first.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or(Problem::NotUnderstood)?;
    Ok(Head { status, headers: read_headers(r)? })
}

/// The Digest answer (RFC 7616 with MD5 and qop=auth) for `POST /stream`.
pub fn digest_response(password_hash: &str, realm: &str, nonce: &str, cnonce: &str) -> String {
    let ha1 = crypto::md5_lower(&format!("admin:{realm}:{password_hash}"));
    let ha2 = crypto::md5_lower("POST:/stream");
    crypto::md5_lower(&format!("{ha1}:{nonce}:00000001:{cnonce}:auth:{ha2}"))
}

/// The stream's key and IV from the Key-Exchange nonce.
pub fn stream_key(password_hash: &str, nonce: &str) -> ([u8; 16], [u8; 16]) {
    (crypto::md5(&[format!("{nonce}:{password_hash}").as_bytes()]), crypto::md5(&[format!("admin:{nonce}").as_bytes()]))
}

impl Stream {
    /// Signs in on `addr` and asks for the picture. Blocking: call on a thread of its own.
    pub fn open(addr: SocketAddr, secret: &CameraSecret, quality: Quality) -> Result<Stream, Problem> {
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(8)).map_err(|_| Problem::Unreachable)?;
        let _ = tcp.set_read_timeout(Some(Duration::from_secs(12)));
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(12)));
        let _ = tcp.set_nodelay(true);
        let mut w = tcp.try_clone().map_err(|_| Problem::Unreachable)?;
        let mut reader = BufReader::with_capacity(64 * 1024, tcp);
        let host = addr.to_string();
        let request = format!("POST /stream HTTP/1.1\r\nHost: {host}\r\nContent-Type: multipart/mixed; boundary={CLIENT_BOUNDARY}\r\n");
        w.write_all(format!("{request}Content-Length: 0\r\n\r\n").as_bytes()).map_err(|_| Problem::Unreachable)?;
        let head = read_head(&mut reader)?;
        if let Some(n) = head.get("Content-Length").and_then(|v| v.parse::<usize>().ok()).filter(|n| *n > 0 && *n <= MAX_PART) {
            let mut body = vec![0u8; n];
            reader.read_exact(&mut body).map_err(|_| Problem::Ended)?;
        }
        if head.status != 401 {
            return Err(Problem::NotUnderstood);
        }
        let challenge = head.get("WWW-Authenticate").ok_or(Problem::NotUnderstood)?.to_string();
        let (realm, nonce) = (param(&challenge, "realm").ok_or(Problem::NotUnderstood)?, param(&challenge, "nonce").ok_or(Problem::NotUnderstood)?);
        let opaque = param(&challenge, "opaque");
        let pw = if param(&challenge, "encrypt_type").as_deref() == Some("3") { secret.sha256_upper() } else { secret.md5_upper() };
        let cnonce = crypto::hex(&crypto::random(8));
        let response = digest_response(&pw, &realm, &nonce, &cnonce);
        let mut auth = format!("Digest username=\"admin\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"/stream\", qop=auth, nc=00000001, cnonce=\"{cnonce}\", response=\"{response}\"");
        if let Some(o) = opaque {
            auth.push_str(&format!(", opaque=\"{o}\""));
        }
        auth.push_str(", algorithm=MD5");
        w.write_all(format!("{request}Authorization: {auth}\r\n\r\n").as_bytes()).map_err(|_| Problem::Ended)?;
        let head = read_head(&mut reader)?;
        match head.status {
            200 => {}
            401 | 403 => return Err(Problem::WrongAccount),
            _ => return Err(Problem::NotUnderstood),
        }
        let exchange = head.get("Key-Exchange").ok_or(Problem::NotUnderstood)?.to_string();
        if param(&exchange, "username").as_deref() == Some("none") {
            return Err(Problem::NotUnderstood);
        }
        let key_nonce = param(&exchange, "nonce").filter(|n| !n.is_empty()).ok_or(Problem::NotUnderstood)?;
        let (key, iv) = stream_key(&pw, &key_nonce);
        let resolution = if quality == Quality::Hd { "HD" } else { "VGA" };
        let ask = format!("{{\"params\":{{\"preview\":{{\"audio\":[\"default\"],\"channels\":[0],\"resolutions\":[\"{resolution}\"]}},\"method\":\"get\"}},\"seq\":1,\"type\":\"request\"}}");
        w.write_all(format!("--{CLIENT_BOUNDARY}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{ask}\r\n", ask.len()).as_bytes()).map_err(|_| Problem::Ended)?;
        Ok(Stream { reader, key, iv, pending: vec![], at: 0, ended: false })
    }

    /// The next decrypted video part; other parts (the JSON answers) are passed over.
    fn next_part(&mut self) -> Result<Vec<u8>, Problem> {
        loop {
            // To the next boundary line.
            loop {
                let line = read_line(&mut self.reader)?;
                if line.starts_with(&format!("--{DEVICE_BOUNDARY}")) {
                    break;
                }
            }
            let headers = read_headers(&mut self.reader)?;
            let get = |n: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str());
            let len = get("Content-Length").and_then(|v| v.parse::<usize>().ok()).filter(|n| *n <= MAX_PART).ok_or(Problem::NotUnderstood)?;
            let mut body = vec![0u8; len];
            self.reader.read_exact(&mut body).map_err(|_| Problem::Ended)?;
            if !get("Content-Type").is_some_and(|t| t.starts_with("video/mp2t")) || body.is_empty() {
                continue;
            }
            return crypto::cbc_decrypt(&self.key, &self.iv, &body).map_err(|_| Problem::NotUnderstood);
        }
    }

    /// The stream stopped ([Read::read] returned 0).
    #[cfg(test)]
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Closes the connection from another thread's handle (the reader then ends).
    pub fn closer(&self) -> Option<TcpStream> {
        self.reader.get_ref().try_clone().ok()
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.pending.len() {
            if self.ended {
                return Ok(0);
            }
            match self.next_part() {
                Ok(p) => {
                    self.pending = p;
                    self.at = 0;
                }
                Err(_) => {
                    self.ended = true;
                    return Ok(0);
                }
            }
        }
        let n = buf.len().min(self.pending.len() - self.at);
        buf[..n].copy_from_slice(&self.pending[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// A stand-in camera for tests: the stream port of a Tapo camera on this computer's loopback,
/// serving `ts` (looped) to whoever signs in with `password`.
#[cfg(any(test, feature = "testhooks"))]
pub mod standin {
    use super::*;
    use std::net::TcpListener;

    #[derive(Clone)]
    pub struct Camera {
        pub password: String,
        /// Newer firmware: SHA-256 instead of MD5 (`encrypt_type="3"`).
        pub type3: bool,
        /// Stop after this many video parts (0 = never).
        pub drop_after: usize,
        /// Says `username="none"` (the built-in password TapoCtrl doesn't carry).
        pub builtin: bool,
        /// Wait between parts (0 = as fast as the reader takes them).
        pub part_ms: u64,
    }

    fn serve(mut s: TcpStream, cam: &Camera, ts: &[u8]) -> Option<()> {
        let mut r = BufReader::new(s.try_clone().ok()?);
        let pw = if cam.type3 { crypto::hex_upper(&crypto::sha256(&[cam.password.as_bytes()])) } else { crypto::hex_upper(&crypto::md5(&[cam.password.as_bytes()])) };
        read_line(&mut r).ok()?;
        read_headers(&mut r).ok()?;
        let nonce = crypto::hex(&crypto::random(8));
        let t3 = if cam.type3 { ", encrypt_type=\"3\"" } else { "" };
        s.write_all(format!("HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"TP-LINK IP-Camera\", nonce=\"{nonce}\", qop=\"auth\", opaque=\"64943214654649846565646421\"{t3}\r\nContent-Length: 0\r\n\r\n").as_bytes()).ok()?;
        read_line(&mut r).ok()?;
        let h = read_headers(&mut r).ok()?;
        let auth = h.iter().find(|(k, _)| k.eq_ignore_ascii_case("authorization")).map(|(_, v)| v.clone()).unwrap_or_default();
        let cnonce = param(&auth, "cnonce").unwrap_or_default();
        if param(&auth, "response").unwrap_or_default() != digest_response(&pw, "TP-LINK IP-Camera", &nonce, &cnonce) || param(&auth, "nonce").as_deref() != Some(nonce.as_str()) {
            s.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n").ok()?;
            return None;
        }
        let kn = crypto::hex(&crypto::random(8));
        let user = if cam.builtin { "none" } else { "admin" };
        s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: multipart/mixed; boundary={DEVICE_BOUNDARY}\r\nKey-Exchange: cipher=\"AES_128_CBC\" username=\"{user}\" padding=\"PKCS7_16\" algorithm=\"MD5\" nonce=\"{kn}\"\r\n\r\n").as_bytes()).ok()?;
        // The request part.
        read_line(&mut r).ok()?;
        let ph = read_headers(&mut r).ok()?;
        let n = ph.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse::<usize>().ok()).unwrap_or(0);
        let mut ask = vec![0u8; n];
        r.read_exact(&mut ask).ok()?;
        let (key, iv) = stream_key(&pw, &kn);
        let mut part = |ctype: &str, data: &[u8]| -> Option<()> {
            s.write_all(format!("--{DEVICE_BOUNDARY}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\r\n", data.len()).as_bytes()).ok()?;
            s.write_all(data).ok()?;
            s.write_all(b"\r\n").ok()
        };
        part("application/json", b"{\"type\":\"response\",\"seq\":1,\"params\":{\"error_code\":0,\"session_id\":\"1\"}}")?;
        let chunk = 188 * 40;
        let (mut i, mut sent) = (0usize, 0usize);
        loop {
            if cam.drop_after > 0 && sent >= cam.drop_after {
                return Some(());
            }
            if ts.len() < chunk {
                return Some(());
            }
            if i + chunk > ts.len() {
                i = 0;
            }
            part("video/mp2t", &crypto::cbc_encrypt(&key, &iv, &ts[i..i + chunk]))?;
            i += chunk;
            sent += 1;
            if cam.part_ms > 0 {
                std::thread::sleep(Duration::from_millis(cam.part_ms));
            }
        }
    }

    /// Listens on `127.0.0.1:port` (0 = any free port) and serves every connection on a thread of
    /// its own, for as long as the process lives. Returns the port.
    pub fn start(port: u16, cam: Camera, ts: Vec<u8>) -> std::io::Result<u16> {
        let l = TcpListener::bind(("127.0.0.1", port))?;
        let port = l.local_addr()?.port();
        let ts = std::sync::Arc::new(ts);
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (cam, ts) = (cam.clone(), ts.clone());
                std::thread::spawn(move || {
                    let _ = serve(s, &cam, &ts);
                });
            }
        });
        Ok(port)
    }
}

#[cfg(test)]
mod tests {
    use super::standin::{self, Camera};
    use super::*;

    fn ts() -> Vec<u8> {
        // Not a real picture: 188-byte packets that start with the sync byte and count up.
        (0..188 * 40 * 3).map(|i| if i % 188 == 0 { 0x47 } else { (i / 188 + i % 188) as u8 }).collect()
    }

    fn cam(type3: bool) -> Camera {
        Camera { password: "Example-Pass-1".into(), type3, drop_after: 5, builtin: false, part_ms: 0 }
    }

    fn open(port: u16, password: &str) -> Result<Stream, Problem> {
        Stream::open(SocketAddr::from(([127, 0, 0, 1], port)), &CameraSecret::of(password), Quality::Hd)
    }

    #[test]
    fn digest_as_in_the_rfc_shape() {
        // Worked by hand with md5sum: HA1 = MD5(admin:r:PW), HA2 = MD5(POST:/stream).
        let ha1 = crypto::md5_lower("admin:r:PW");
        let ha2 = crypto::md5_lower("POST:/stream");
        assert_eq!(digest_response("PW", "r", "n", "c"), crypto::md5_lower(&format!("{ha1}:n:00000001:c:auth:{ha2}")));
        assert_eq!(param("Digest realm=\"TP-LINK IP-Camera\", nonce=\"abc\", qop=\"auth\", encrypt_type=\"3\"", "nonce").as_deref(), Some("abc"));
        assert_eq!(param("username=\"admin\", cnonce=\"zz\", nonce=\"abc\"", "nonce").as_deref(), Some("abc"), "nonce is not cnonce");
        assert_eq!(param("cipher=\"AES_128_CBC\" username=\"admin\" nonce=\"k1\"", "username").as_deref(), Some("admin"));
    }

    #[test]
    fn picture_with_both_password_hashes() {
        for type3 in [false, true] {
            let port = standin::start(0, cam(type3), ts()).unwrap();
            let mut s = open(port, "Example-Pass-1").unwrap();
            let mut got = vec![];
            s.read_to_end(&mut got).unwrap();
            let want: Vec<u8> = ts().into_iter().cycle().take(188 * 40 * 5).collect();
            assert_eq!(got.len(), want.len(), "type3 {type3}");
            assert!(got == want, "the transport stream comes out as it went in (type3 {type3})");
            assert!(s.ended(), "and the reader says the stream stopped");
        }
    }

    #[test]
    fn wrong_account_and_unsupported_camera() {
        let port = standin::start(0, cam(false), ts()).unwrap();
        assert_eq!(open(port, "another password").err(), Some(Problem::WrongAccount));
        let port = standin::start(0, Camera { builtin: true, ..cam(true) }, ts()).unwrap();
        assert_eq!(open(port, "Example-Pass-1").err(), Some(Problem::NotUnderstood));
    }

    #[test]
    fn nothing_listening_is_unreachable() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert_eq!(open(port, "Example-Pass-1").err(), Some(Problem::Unreachable));
    }

    #[test]
    fn something_else_on_the_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut b = [0u8; 512];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
            }
        });
        assert_eq!(open(port, "Example-Pass-1").err(), Some(Problem::NotUnderstood));
    }
}
