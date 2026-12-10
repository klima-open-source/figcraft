//! A small HTTP/1.1 client for the few plain web requests accounts need (native only): the identity
//! provider's metadata and signing keys (the server), registering the app and trading a sign-in code
//! for tokens (the app). One request per connection (`Connection: close`), `https://` verified as
//! every `wss://` connection is ([`crate::tls`]), `http://` only to this machine (a provider run
//! locally while developing). Answers are capped at [`MAX_BODY`] and never followed elsewhere.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::tls;

/// The largest answer read (metadata, keys and tokens are a few KiB).
pub const MAX_BODY: usize = 1 << 20;

/// How long connecting, sending and each read may take.
const TIMEOUT: Duration = Duration::from_secs(15);

/// A web address taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub secure: bool,
    /// The host as written (`[v6]` keeps its brackets) and the port.
    pub host: String,
    pub port: u16,
    /// The path and query, starting with `/`.
    pub path: String,
}

impl Url {
    /// `https://host[:port]/path?query`, or `http://` to this machine only.
    pub fn parse(url: &str) -> Result<Url, String> {
        let url = url.trim();
        let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            return Err(format!("{url} isn't a web address (https://…)"));
        };
        if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!("{url} isn't a web address (it has spaces)"));
        }
        let (authority, path) = match rest.find(['/', '?']) {
            Some(i) if rest[i..].starts_with('?') => (&rest[..i], format!("/{}", &rest[i..])),
            Some(i) => (&rest[..i], rest[i..].to_string()),
            None => (rest, "/".to_string()),
        };
        let path = path.split('#').next().unwrap_or("/").to_string();
        if authority.is_empty() || authority.contains('@') {
            return Err(format!("{url} has no host, or has a user name in it"));
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !p.contains(']') => (h.to_string(), p.parse::<u16>().map_err(|_| format!("{url} has a port that isn't a number"))?),
            _ => (authority.to_string(), if secure { 443 } else { 80 }),
        };
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        if !secure && !(bare == "localhost" || bare.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())) {
            return Err(format!("{url} isn't secure: only https:// is used beyond this computer"));
        }
        Ok(Url { secure, host, port, path })
    }

    /// `scheme://host[:port]` (no path).
    pub fn origin(&self) -> String {
        let default = if self.secure { 443 } else { 80 };
        let scheme = if self.secure { "https" } else { "http" };
        if self.port == default { format!("{scheme}://{}", self.host) } else { format!("{scheme}://{}:{}", self.host, self.port) }
    }
}

/// An answer: its status and body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Response {
    /// The body as JSON, when the status is a success.
    pub fn json<T: serde::de::DeserializeOwned>(&self, what: &str) -> Result<T, String> {
        if !(200..300).contains(&self.status) {
            return Err(format!("{what} answered {}{}", self.status, error_detail(&self.body)));
        }
        serde_json::from_slice(&self.body).map_err(|e| format!("{what} answered something that isn't what was expected ({e})"))
    }
}

/// What an OAuth error answer says (`error_description`, else `error`), for messages.
fn error_detail(body: &[u8]) -> String {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return String::new() };
    let said = v.get("error_description").or_else(|| v.get("error")).and_then(|s| s.as_str()).unwrap_or_default();
    let said: String = said.chars().filter(|c| !c.is_control()).take(200).collect();
    if said.is_empty() { String::new() } else { format!(": {said}") }
}

/// `GET url`.
pub fn get(url: &str) -> Result<Response, String> {
    request("GET", url, &[], None)
}

/// `method url` with extra request headers (an `Authorization`, an API key) and an optional JSON
/// body. A header name or value with a line break or a control character is refused, so nothing
/// can be smuggled into the request.
pub fn send(method: &str, url: &str, headers: &[(&str, &str)], json: Option<&serde_json::Value>) -> Result<Response, String> {
    if !matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
        return Err(format!("an HTTP method this client doesn't send ({method})"));
    }
    let bad = |s: &str| s.chars().any(char::is_control);
    if headers.iter().any(|(k, v)| k.is_empty() || bad(k) || bad(v) || k.contains(':')) {
        return Err("a request header with a line break or a control character".into());
    }
    request(method, url, headers, json.map(|j| ("application/json", j.to_string().into_bytes())))
}

/// `POST url` with a form (`application/x-www-form-urlencoded`).
pub fn post_form(url: &str, form: &[(&str, &str)]) -> Result<Response, String> {
    let body = form.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&");
    request("POST", url, &[], Some(("application/x-www-form-urlencoded", body.into_bytes())))
}

/// `POST url` with a JSON body.
pub fn post_json(url: &str, body: &serde_json::Value) -> Result<Response, String> {
    request("POST", url, &[], Some(("application/json", body.to_string().into_bytes())))
}

fn request(method: &str, url: &str, headers: &[(&str, &str)], body: Option<(&str, Vec<u8>)>) -> Result<Response, String> {
    let u = Url::parse(url)?;
    let target = format!("{}:{}", u.host, u.port);
    let addr =
        target.to_socket_addrs().map_err(|e| format!("can't find {} ({e})", u.host))?.next().ok_or_else(|| format!("can't find {}", u.host))?;
    let sock = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| format!("can't reach {} ({e})", u.origin()))?;
    sock.set_read_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    sock.set_write_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    let host_header = if u.port == if u.secure { 443 } else { 80 } { u.host.clone() } else { target.clone() };
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: figcraft/{}\r\nAccept: application/json\r\nConnection: close\r\n",
        u.path,
        env!("CARGO_PKG_VERSION")
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    let payload = match body {
        Some((kind, bytes)) => {
            head.push_str(&format!("Content-Type: {kind}\r\nContent-Length: {}\r\n", bytes.len()));
            bytes
        }
        None => Vec::new(),
    };
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(&payload);
    let raw = if u.secure {
        let mut s = tls::client_stream(sock, &target)?;
        exchange(&mut s, &out, &u)?
    } else {
        let mut s = sock;
        exchange(&mut s, &out, &u)?
    };
    parse(&raw).map_err(|e| format!("{} answered something that isn't HTTP ({e})", u.origin()))
}

fn exchange(s: &mut (impl Read + Write), out: &[u8], u: &Url) -> Result<Vec<u8>, String> {
    s.write_all(out).and_then(|()| s.flush()).map_err(|e| format!("couldn't send to {} ({e})", u.origin()))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 << 10];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > MAX_BODY + (64 << 10) {
                    return Err(format!("{} answered more than {} KiB", u.origin(), MAX_BODY >> 10));
                }
            }
            // A TLS peer that closes without its close notification still sent everything.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("couldn't read the answer from {} ({e})", u.origin())),
        }
    }
    Ok(raw)
}

/// An HTTP/1.1 answer's status and body (`Content-Length`, chunked, or to the end).
pub(crate) fn parse(raw: &[u8]) -> Result<Response, String> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no end of headers")?;
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| "headers that aren't text")?;
    let rest = &raw[end + 4..];
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status = status_line.split(' ').nth(1).and_then(|s| s.parse::<u16>().ok()).ok_or("no status")?;
    let (mut length, mut chunked) = (None, false);
    for line in lines {
        let Some((k, v)) = line.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k == "content-length" {
            length = Some(v.parse::<usize>().map_err(|_| "a bad Content-Length")?);
        } else if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }
    let body = if chunked {
        unchunk(rest)?
    } else if let Some(n) = length {
        rest.get(..n).ok_or("an answer cut short")?.to_vec()
    } else {
        rest.to_vec()
    };
    if body.len() > MAX_BODY {
        return Err("an answer that is too large".into());
    }
    Ok(Response { status, body })
}

fn unchunk(mut rest: &[u8]) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    loop {
        let eol = rest.windows(2).position(|w| w == b"\r\n").ok_or("a chunk cut short")?;
        let size_text = std::str::from_utf8(&rest[..eol]).map_err(|_| "a bad chunk size")?;
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or_default().trim(), 16).map_err(|_| "a bad chunk size")?;
        rest = &rest[eol + 2..];
        if size == 0 {
            return Ok(body);
        }
        if size > MAX_BODY || body.len() + size > MAX_BODY {
            return Err("an answer that is too large".into());
        }
        body.extend_from_slice(rest.get(..size).ok_or("a chunk cut short")?);
        rest = rest.get(size + 2..).ok_or("a chunk cut short")?;
    }
}

/// Percent-encode `s` for a form or a query (unreserved characters stay).
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decode a query value (`+` is a space).
pub fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => match std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(b) => {
                    out.push(b);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_beyond_this_computer_must_be_secure() {
        assert!(Url::parse("https://auth.example.com/oauth/jwks").is_ok());
        assert!(Url::parse("http://localhost:8001/oauth/jwks").is_ok());
        assert!(Url::parse("http://127.0.0.1:8001/").is_ok());
        assert!(Url::parse("http://auth.example.com/").is_err());
        assert!(Url::parse("https://user@auth.example.com/").is_err());
        let u = Url::parse("https://auth.example.com:8443?x=1").unwrap();
        assert_eq!((u.port, u.path.as_str()), (8443, "/?x=1"));
    }

    #[test]
    fn answers_are_read_by_length_or_chunks() {
        let plain = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}trailing").unwrap();
        assert_eq!(plain.body, b"{}");
        let chunked = parse(b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").unwrap();
        assert_eq!((chunked.status, chunked.body.as_slice()), (201, &b"abcde"[..]));
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort").is_err());
    }

    #[test]
    fn form_values_round_trip() {
        let s = "a b&c=d/é%";
        assert_eq!(decode(&encode(s)), s);
    }
}
