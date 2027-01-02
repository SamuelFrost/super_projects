use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use uuid::Uuid;

use crate::util::percent_encode_query;

#[derive(Debug, Clone)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

pub fn parse_http_or_ws_url(url: &str) -> Result<ParsedUrl, String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("Invalid URL (missing scheme): {url:?}"))?;
    let (authority, path_part) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let default_port = match scheme {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        _ => return Err(format!("Unsupported URL scheme: {scheme:?}")),
    };
    let (host, port) = if let Some(bracket_rest) = authority.strip_prefix('[') {
        let (h, after) = bracket_rest
            .split_once(']')
            .ok_or_else(|| format!("Invalid IPv6 host in URL: {url:?}"))?;
        let p = if let Some(ps) = after.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| format!("Invalid port in URL: {url:?}"))?
        } else {
            default_port
        };
        (h.to_string(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| format!("Invalid port in URL: {url:?}"))?;
        (h.to_string(), p)
    } else {
        (authority.to_string(), default_port)
    };
    Ok(ParsedUrl {
        scheme: scheme.to_string(),
        host,
        port,
        path_and_query: path_part.to_string(),
    })
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn connect_tcp_timeout(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve {host}:{port}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("No socket addresses resolved for {host}:{port}"));
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_read_timeout(Some(timeout));
                let _ = stream.set_write_timeout(Some(timeout));
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(format!(
        "connect {host}:{port}: {}",
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown error".to_string())
    ))
}

/// Minimal HTTP/1.1 client over plain TCP (loopback or explicit host:port for Antigravity LS).
pub fn http_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout: Duration,
    require_loopback: bool,
) -> Result<(u16, Vec<u8>), String> {
    let parsed = parse_http_or_ws_url(url)?;
    if parsed.scheme != "http" {
        return Err(format!(
            "Only http:// URLs are supported (got {:?})",
            parsed.scheme
        ));
    }
    if require_loopback && !is_loopback_host(&parsed.host) {
        return Err(format!("Refusing non-loopback HTTP host: {}", parsed.host));
    }
    let mut stream = connect_tcp_timeout(&parsed.host, parsed.port, timeout)?;
    let host_header = if parsed.host.contains(':') {
        format!("[{}]:{}", parsed.host, parsed.port)
    } else {
        format!("{}:{}", parsed.host, parsed.port)
    };
    let mut req = format!(
        "{method} {} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n",
        parsed.path_and_query
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    } else if method == "POST" {
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("http write headers: {e}"))?;
    if let Some(b) = body {
        stream
            .write_all(b)
            .map_err(|e| format!("http write body: {e}"))?;
    }
    let _ = stream.flush();

    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("http read: {e}")),
        }
    }

    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "Malformed HTTP response (missing header terminator)".to_string())?;
    let header_str = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = header_str.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("Invalid HTTP status line: {status_line:?}"))?;

    let mut is_chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("transfer-encoding")
            && v.to_ascii_lowercase().contains("chunked")
        {
            is_chunked = true;
        }
    }
    let body_raw = &raw[header_end + 4..];
    let body_out = if is_chunked {
        decode_chunked_body(body_raw)?
    } else {
        body_raw.to_vec()
    };
    Ok((status_code, body_out))
}

fn decode_chunked_body(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let size_str = std::str::from_utf8(&data[..pos])
            .map_err(|_| "Invalid chunk size header".to_string())?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| format!("Invalid hex chunk size: {size_str:?}"))?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            return Err("Truncated chunked HTTP body".to_string());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    Ok(out)
}

/// Minimal RFC 6455 WebSocket client over plain TCP for local loopback T3 RPC.
pub struct LocalWebSocketClient {
    stream: TcpStream,
    buf: Vec<u8>,
    pos: usize,
}

impl LocalWebSocketClient {
    pub fn connect(ws_url: &str, timeout: Duration) -> Result<Self, String> {
        let parsed = parse_http_or_ws_url(ws_url)?;
        if parsed.scheme != "ws" {
            return Err(format!(
                "Only loopback ws:// URLs are supported (got {:?})",
                parsed.scheme
            ));
        }
        if !is_loopback_host(&parsed.host) {
            return Err(format!(
                "Refusing non-loopback WebSocket host: {}",
                parsed.host
            ));
        }
        let stream = connect_tcp_timeout(&parsed.host, parsed.port, timeout)?;
        let mut client = Self {
            stream,
            buf: Vec::with_capacity(8192),
            pos: 0,
        };
        client.handshake(&parsed.host, parsed.port, &parsed.path_and_query)?;
        Ok(client)
    }

    fn handshake(&mut self, host: &str, port: u16, path_with_query: &str) -> Result<(), String> {
        let nonce_raw = *Uuid::new_v4().as_bytes();
        let nonce = BASE64.encode(nonce_raw);

        let mut sha = Sha1::new();
        sha.update(nonce.as_bytes());
        sha.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        let expected_accept = BASE64.encode(sha.finalize());

        let host_hdr = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let req = format!(
            "GET {path_with_query} HTTP/1.1\r\n\
             Host: {host_hdr}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {nonce}\r\n\
             Sec-WebSocket-Version: 13\r\n\
             \r\n"
        );
        self.stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("WebSocket handshake write: {e}"))?;
        let _ = self.stream.flush();

        let mut tmp = [0u8; 4096];
        let sep = loop {
            if let Some(p) = self.buf[self.pos..]
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
            {
                break self.pos + p;
            }
            let n = match self.stream.read(&mut tmp) {
                Ok(0) => return Err("Connection closed during WebSocket handshake".to_string()),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("WebSocket handshake read: {e}")),
            };
            self.buf.extend_from_slice(&tmp[..n]);
        };

        let header_str = String::from_utf8_lossy(&self.buf[self.pos..sep]).into_owned();
        self.pos = sep + 4;
        self.compact_buf();

        let mut lines = header_str.split("\r\n");
        let status = lines.next().unwrap_or("");
        if !status.contains("101") {
            return Err(format!("WebSocket upgrade rejected: {status}"));
        }
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        if headers.get("sec-websocket-accept").map(String::as_str) != Some(expected_accept.as_str())
        {
            return Err("Invalid Sec-WebSocket-Accept header".to_string());
        }
        Ok(())
    }

    fn compact_buf(&mut self) {
        if self.pos > 0 {
            if self.pos >= self.buf.len() {
                self.buf.clear();
                self.pos = 0;
            } else if self.pos >= 8192 {
                self.buf.drain(..self.pos);
                self.pos = 0;
            }
        }
    }

    fn read_exact_bytes(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut tmp = [0u8; 8192];
        while self.buf.len() - self.pos < n {
            let rd = match self.stream.read(&mut tmp) {
                Ok(0) => return Err("Unexpected EOF reading WebSocket frame".to_string()),
                Ok(r) => r,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("WebSocket read error: {e}")),
            };
            self.buf.extend_from_slice(&tmp[..rd]);
        }
        let out = self.buf[self.pos..self.pos + n].to_vec();
        self.pos += n;
        self.compact_buf();
        Ok(out)
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let rand_bytes = *Uuid::new_v4().as_bytes();
        let mask = [rand_bytes[0], rand_bytes[1], rand_bytes[2], rand_bytes[3]];

        let len = payload.len();
        let mut frame = Vec::with_capacity(14 + len);
        frame.push(0x80 | (opcode & 0x0f));
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len < 65536 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.stream
            .write_all(&frame)
            .map_err(|e| format!("WebSocket write error: {e}"))?;
        let _ = self.stream.flush();
        Ok(())
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes())
    }

    pub fn recv_text(&mut self) -> Result<String, String> {
        let mut fragments = Vec::new();
        loop {
            let hdr = self.read_exact_bytes(2)?;
            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0f;
            let masked = (hdr[1] & 0x80) != 0;
            let mut len = (hdr[1] & 0x7f) as usize;
            if len == 126 {
                let ext = self.read_exact_bytes(2)?;
                len = u16::from_be_bytes([ext[0], ext[1]]) as usize;
            } else if len == 127 {
                let ext = self.read_exact_bytes(8)?;
                len = u64::from_be_bytes(ext.try_into().unwrap()) as usize;
            }
            let mask = if masked {
                Some(self.read_exact_bytes(4)?)
            } else {
                None
            };
            let mut payload = self.read_exact_bytes(len)?;
            if let Some(m) = mask {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i & 3];
                }
            }
            match opcode {
                0x8 => return Err("WebSocket closed by server".to_string()),
                0x9 => {
                    self.send_frame(0xA, &payload)?;
                }
                0xA => {}
                0x1 | 0x0 => {
                    fragments.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(fragments)
                            .map_err(|e| format!("Invalid UTF-8 in WebSocket text frame: {e}"));
                    }
                }
                _ => {}
            }
        }
    }

    pub fn close(&mut self) {
        let _ = self.send_frame(0x8, &[]);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

pub fn resolve_t3_origin(base_dir: &Path) -> Option<String> {
    let runtime_path = base_dir.join("userdata").join("server-runtime.json");
    if runtime_path.is_file()
        && let Ok(text) = fs::read_to_string(&runtime_path)
        && let Ok(data) = serde_json::from_str::<Value>(&text)
    {
        if let Some(origin) = data.get("origin").and_then(Value::as_str)
            && (origin.starts_with("http://127.0.0.1:") || origin.starts_with("http://localhost:"))
        {
            return Some(origin.trim_end_matches('/').to_string());
        }
        if let Some(port) = data.get("port").and_then(Value::as_u64)
            && (1..=65535).contains(&port)
        {
            return Some(format!("http://127.0.0.1:{port}"));
        }
    }
    let port_env = std::env::var("T3CODE_PORT").unwrap_or_else(|_| "3773".to_string());
    if !port_env.is_empty() && port_env.bytes().all(|b| b.is_ascii_digit()) {
        return Some(format!("http://127.0.0.1:{port_env}"));
    }
    None
}

pub fn t3_server_reachable(origin: &str) -> bool {
    let url = format!("{}/", origin.trim_end_matches('/'));
    match http_request("GET", &url, &[], None, Duration::from_millis(2500), true) {
        Ok((status, _)) => (200..500).contains(&status),
        Err(_) => false,
    }
}

/// Short-lived T3 bearer session issued via `t3 auth session issue` and
/// guaranteed to be revoked in `Drop` (even on error or graceful SIGTERM exit).
pub struct T3LocalRpcSession {
    base_dir: PathBuf,
    session_id: Option<String>,
    ws: Option<LocalWebSocketClient>,
    req_counter: u64,
    cached_settings: Option<Value>,
    cached_config: Option<Value>,
}

impl T3LocalRpcSession {
    pub fn open(base_dir: &Path, origin: &str, timeout: Duration) -> Result<Self, String> {
        let out = Command::new("t3")
            .args([
                "auth",
                "session",
                "issue",
                "--base-dir",
                &base_dir.to_string_lossy(),
                "--ttl",
                "10m",
                "--label",
                "agent-chat-sync",
                "--json",
            ])
            .output()
            .map_err(|e| format!("failed to run `t3 auth session issue`: {e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            return Err(format!(
                "`t3 auth session issue` failed: {}",
                if !stderr.trim().is_empty() {
                    stderr.trim()
                } else {
                    stdout.trim()
                }
            ));
        }
        let issued: Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("parse `t3 auth session issue` JSON: {e}"))?;
        let session_id = issued
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing sessionId in `t3 auth session issue` output".to_string())?
            .to_string();
        let token = issued
            .get("token")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing token in `t3 auth session issue` output".to_string())?
            .to_string();

        // Construct session early so Drop ALWAYS revokes the token if ticket/WS fails!
        let mut session = Self {
            base_dir: base_dir.to_path_buf(),
            session_id: Some(session_id),
            ws: None,
            req_counter: 0,
            cached_settings: None,
            cached_config: None,
        };

        let ticket_url = format!(
            "{}/api/auth/websocket-ticket/rpc",
            origin.trim_end_matches('/')
        );
        let auth_hdr = format!("Bearer {token}");
        let (status, body) = http_request(
            "POST",
            &ticket_url,
            &[("Authorization", &auth_hdr)],
            None,
            Duration::from_secs(10),
            true,
        )?;
        if !(200..300).contains(&status) {
            return Err(format!(
                "POST {ticket_url} returned HTTP {status}: {}",
                String::from_utf8_lossy(&body)
            ));
        }
        let ticket_val: Value = serde_json::from_slice(&body)
            .map_err(|e| format!("parse websocket ticket JSON: {e}"))?;
        let ticket = ticket_val
            .get("ticket")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing ticket in websocket-ticket response".to_string())?;

        let ws_origin = origin.trim_end_matches('/').replacen("http://", "ws://", 1);
        let ws_url = format!(
            "{ws_origin}/ws?wsTicket={}&orchestrationProtocol=2",
            percent_encode_query(ticket)
        );
        let ws = LocalWebSocketClient::connect(&ws_url, timeout)?;
        session.ws = Some(ws);
        Ok(session)
    }

    pub fn call(&mut self, tag: &str, payload: Value) -> Result<Value, String> {
        let Some(ws) = self.ws.as_mut() else {
            return Err("T3LocalRpcSession is not open".to_string());
        };
        self.req_counter += 1;
        let req_id = self.req_counter.to_string();
        let frame = json!({
            "_tag": "Request",
            "id": req_id,
            "tag": tag,
            "payload": payload,
            "headers": [],
        });
        ws.send_text(&frame.to_string())?;
        loop {
            let text = ws.recv_text()?;
            let msg: Value = serde_json::from_str(&text)
                .map_err(|e| format!("parse T3 RPC response JSON: {e}"))?;
            if msg.get("_tag").and_then(Value::as_str) == Some("Exit")
                && msg.get("requestId").and_then(Value::as_str) == Some(req_id.as_str())
            {
                let exit_obj = msg.get("exit").cloned().unwrap_or(Value::Null);
                if exit_obj.get("_tag").and_then(Value::as_str) == Some("Success") {
                    return Ok(exit_obj.get("value").cloned().unwrap_or(Value::Null));
                }
                return Err(format!("T3 RPC {tag} failed: {exit_obj}"));
            }
        }
    }

    pub fn get_settings_cached(&mut self) -> Result<Value, String> {
        if let Some(ref s) = self.cached_settings {
            return Ok(s.clone());
        }
        let s = self.call("server.getSettings", json!({}))?;
        self.cached_settings = Some(s.clone());
        Ok(s)
    }

    pub fn get_config_cached(&mut self) -> Value {
        if let Some(ref c) = self.cached_config {
            return c.clone();
        }
        let c = self
            .call("server.getConfig", json!({}))
            .unwrap_or_else(|_| json!({}));
        self.cached_config = Some(c.clone());
        c
    }
}

impl Drop for T3LocalRpcSession {
    fn drop(&mut self) {
        if let Some(mut ws) = self.ws.take() {
            ws.close();
        }
        if let Some(sid) = self.session_id.take() {
            let _ = Command::new("t3")
                .args([
                    "auth",
                    "session",
                    "revoke",
                    "--base-dir",
                    &self.base_dir.to_string_lossy(),
                    &sid,
                ])
                .output();
        }
    }
}

/// Shared lazy RPC session reused across `t3_native`, `cursor_t3`, and `antigravity_t3`
/// so a single `agent-chat-sync sync` invocation opens at most one bearer session (and zero when idle).
pub struct LazyT3Rpc {
    base_dir: PathBuf,
    origin: Option<String>,
    reachable: Option<bool>,
    session: Option<T3LocalRpcSession>,
    timeout: Duration,
}

impl LazyT3Rpc {
    pub fn new(base_dir: PathBuf, timeout: Duration) -> Self {
        Self {
            base_dir,
            origin: None,
            reachable: None,
            session: None,
            timeout,
        }
    }

    pub fn is_reachable(&mut self) -> bool {
        if let Some(r) = self.reachable {
            return r;
        }
        let origin = resolve_t3_origin(&self.base_dir);
        let ok = origin.as_deref().is_some_and(t3_server_reachable);
        self.origin = origin;
        self.reachable = Some(ok);
        ok
    }

    pub fn get_or_open(&mut self) -> Result<&mut T3LocalRpcSession, String> {
        if self.session.is_none() {
            if !self.is_reachable() {
                return Err("T3 Code server is not running locally".to_string());
            }
            let origin = self
                .origin
                .as_deref()
                .ok_or_else(|| "Could not resolve T3 Code origin".to_string())?;
            let sess = T3LocalRpcSession::open(&self.base_dir, origin, self.timeout)?;
            self.session = Some(sess);
        }
        Ok(self.session.as_mut().unwrap())
    }
}
