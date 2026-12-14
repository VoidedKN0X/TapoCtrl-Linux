// SPDX-License-Identifier: GPL-3.0-only
//! One HTTP POST to a device on your network, plain on port 80 (plugs and bulbs) or HTTPS on 443
//! trusting only the camera certificate you confirmed (PinnedTls.kt). A small HTTP/1.1 client of its
//! own: no proxies, no redirects, numeric private addresses only, and answers capped at 1 MiB.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openssl::hash::MessageDigest;
use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};

use crate::net::lan;

const MAX_BODY: usize = 1 << 20;

pub struct Reply {
    pub code: u16,
    pub body: Vec<u8>,
    pub cookies: Vec<String>,
}

fn not_local() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "not a local address")
}

fn connect(ip: Ipv4Addr, port: u16, connect_ms: u64, read_ms: u64) -> io::Result<TcpStream> {
    if !lan::is_private(&IpAddr::V4(ip)) {
        return Err(not_local());
    }
    let s = TcpStream::connect_timeout(&SocketAddr::new(IpAddr::V4(ip), port), Duration::from_millis(connect_ms))?;
    s.set_read_timeout(Some(Duration::from_millis(read_ms)))?;
    s.set_write_timeout(Some(Duration::from_millis(read_ms)))?;
    s.set_nodelay(true).ok();
    Ok(s)
}

fn request(host: &str, path: &str, body: &[u8], headers: &[(&str, String)]) -> Vec<u8> {
    let mut r = format!("POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        r.push_str(&format!("{k}: {v}\r\n"));
    }
    r.push_str("\r\n");
    let mut out = r.into_bytes();
    out.extend_from_slice(body);
    out
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Reads one HTTP/1.1 response: status, Set-Cookie headers and the body (Content-Length, chunked or
/// until the connection closes).
fn read_response(s: &mut impl Read) -> io::Result<Reply> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i;
        }
        if buf.len() > 64 * 1024 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "header too long"));
        }
        let n = s.read(&mut chunk)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no response"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or("");
    let code = status.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad status line"))?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    let mut cookies = vec![];
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.eq_ignore_ascii_case("content-length") {
            length = v.parse().ok();
        } else if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        } else if k.eq_ignore_ascii_case("set-cookie") {
            cookies.push(v.to_string());
        }
    }
    let mut rest = buf[head_end + 4..].to_vec();
    let mut read_more = |rest: &mut Vec<u8>| -> io::Result<bool> {
        let n = s.read(&mut chunk)?;
        rest.extend_from_slice(&chunk[..n]);
        Ok(n > 0)
    };
    let body = if chunked {
        let mut out = vec![];
        let mut pos = 0;
        loop {
            let line_end = loop {
                if let Some(i) = find(&rest[pos..], b"\r\n") {
                    break pos + i;
                }
                if !read_more(&mut rest)? {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "chunk"));
                }
            };
            let size_text = String::from_utf8_lossy(&rest[pos..line_end]).to_string();
            let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chunk size"))?;
            pos = line_end + 2;
            if size == 0 {
                break;
            }
            while rest.len() < pos + size + 2 {
                if !read_more(&mut rest)? {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "chunk"));
                }
            }
            out.extend_from_slice(&rest[pos..pos + size]);
            pos += size + 2;
            if out.len() > MAX_BODY {
                break;
            }
        }
        out
    } else if let Some(len) = length {
        let len = len.min(MAX_BODY);
        while rest.len() < len {
            if !read_more(&mut rest)? {
                break;
            }
        }
        rest.truncate(len);
        rest
    } else {
        loop {
            if rest.len() > MAX_BODY {
                break;
            }
            match read_more(&mut rest) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) if !rest.is_empty() && matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof) => break,
                Err(e) => return Err(e),
            }
        }
        rest.truncate(MAX_BODY);
        rest
    };
    Ok(Reply { code, body, cookies })
}

fn host_header(ip: &Ipv4Addr, port: u16, default: u16) -> String {
    if port == default { ip.to_string() } else { format!("{ip}:{port}") }
}

/// One POST to a plug or bulb on port 80.
pub fn post(ip: Ipv4Addr, path: &str, body: &[u8], cookie: Option<&str>, connect_ms: u64, read_ms: u64, content_type: &str) -> io::Result<Reply> {
    let port = lan::http_port(&ip);
    let mut s = connect(ip, port, connect_ms, read_ms)?;
    let mut headers = vec![("Content-Type", content_type.to_string()), ("Accept", "*/*".to_string())];
    if let Some(c) = cookie {
        headers.push(("Cookie", c.to_string()));
    }
    s.write_all(&request(&host_header(&ip, port, 80), path, body, &headers))?;
    s.flush()?;
    read_response(&mut s)
}

// ---------------------------------------------------------------- HTTPS with a pinned certificate

/// The camera's certificate isn't the one you confirmed. Nothing was sent.
#[derive(Debug)]
pub struct PinMismatch;
impl std::fmt::Display for PinMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("certificate changed")
    }
}
impl std::error::Error for PinMismatch {}

pub fn is_pin_mismatch(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|i| i.is::<PinMismatch>())
}

/// SHA-256 of the DER certificate, as colon-separated upper-case hex.
pub fn fingerprint(der: &[u8]) -> String {
    let d = openssl::hash::hash(MessageDigest::sha256(), der).map(|d| d.to_vec()).unwrap_or_default();
    d.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

fn connector() -> io::Result<openssl::ssl::SslConnectorBuilder> {
    let mut b = SslConnector::builder(SslMethod::tls_client()).map_err(io::Error::other)?;
    // Cameras make their own certificates and some only offer RSA key exchange (as the Tapo app and
    // python-kasa allow); trust comes from the pinned fingerprint, not from a certificate authority.
    b.set_cipher_list("DEFAULT:AES256-GCM-SHA384:AES256-SHA256:AES128-GCM-SHA256:AES128-SHA256:AES256-SHA:AES128-SHA:@SECLEVEL=0").map_err(io::Error::other)?;
    Ok(b)
}

/// One POST over HTTPS on port 443, trusting only the certificate with fingerprint `pin`. The
/// certificate is checked during the handshake, before anything is sent.
pub fn post_pinned(ip: Ipv4Addr, pin: &str, path: &str, body: &[u8], headers: &[(&str, String)], connect_ms: u64, read_ms: u64) -> io::Result<Reply> {
    let port = lan::https_port(&ip);
    let tcp = connect(ip, port, connect_ms, read_ms)?;
    let mismatch = Arc::new(Mutex::new(false));
    let mut b = connector()?;
    let (want, flag) = (pin.to_string(), mismatch.clone());
    b.set_verify_callback(SslVerifyMode::PEER, move |_, ctx| {
        // Only the leaf (depth 0) counts; the chain above it is ignored.
        if ctx.error_depth() != 0 {
            return true;
        }
        let ok = ctx.current_cert().and_then(|c| c.to_der().ok()).is_some_and(|der| fingerprint(&der).eq_ignore_ascii_case(&want));
        if !ok {
            *flag.lock().unwrap() = true;
        }
        ok
    });
    let mut cfg = b.build().configure().map_err(io::Error::other)?;
    cfg.set_verify_hostname(false);
    cfg.set_use_server_name_indication(false);
    let mut s = match cfg.connect(&ip.to_string(), tcp) {
        Ok(s) => s,
        Err(e) => {
            if *mismatch.lock().unwrap() {
                return Err(io::Error::other(PinMismatch));
            }
            return Err(io::Error::other(e.to_string()));
        }
    };
    s.write_all(&request(&host_header(&ip, port, 443), path, body, headers))?;
    s.flush()?;
    read_response(&mut s)
}

/// Reads the certificate a camera presents, without trusting it: the handshake stops as soon as the
/// certificate arrives, so nothing (no login, no request) is sent. Returns its DER bytes.
pub fn fetch_leaf(ip: Ipv4Addr, timeout_ms: u64) -> io::Result<Vec<u8>> {
    let port = lan::https_port(&ip);
    let tcp = connect(ip, port, timeout_ms, timeout_ms)?;
    let got: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
    let mut b = connector()?;
    let g = got.clone();
    b.set_verify_callback(SslVerifyMode::PEER, move |_, ctx| {
        if let Some(c) = ctx.chain().and_then(|ch| ch.get(0).and_then(|c| c.to_der().ok())).or_else(|| ctx.current_cert().and_then(|c| c.to_der().ok())) {
            g.lock().unwrap().get_or_insert(c);
        }
        // Refused on purpose: the handshake ends here.
        false
    });
    let mut cfg = b.build().configure().map_err(io::Error::other)?;
    cfg.set_verify_hostname(false);
    cfg.set_use_server_name_indication(false);
    let _ = cfg.connect(&ip.to_string(), tcp);
    got.lock().unwrap().take().ok_or_else(|| io::Error::other("no certificate"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses() {
        let r = read_response(&mut &b"HTTP/1.1 200 OK\r\nSet-Cookie: TP_SESSIONID=abc;TIMEOUT=60\r\nContent-Length: 3\r\n\r\nabcdef"[..]).unwrap();
        assert_eq!((r.code, r.body.as_slice(), r.cookies.len()), (200, &b"abc"[..], 1));
        let r = read_response(&mut &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n"[..]).unwrap();
        assert_eq!(r.body, b"abcde");
        let r = read_response(&mut &b"HTTP/1.0 404 Not Found\r\n\r\nnope"[..]).unwrap();
        assert_eq!((r.code, r.body.as_slice()), (404, &b"nope"[..]));
    }
}
