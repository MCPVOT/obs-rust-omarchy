//! Shared plumbing for the obs-rust-omarchy CLI: SHA-256, base64, a minimal
//! localhost WebSocket client for obs-websocket v5, environment/config
//! discovery (never a hardcoded uid or home) and hyprctl helpers.
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/* ---------------- base64 ---------------- */
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18 & 63) as usize] as char);
        out.push(B64[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Alias for [`base64`] (standard alphabet, `=` padded) used by the HUD image
/// lightbox IPC (`get_image_data_url`).
pub fn base64_encode(data: &[u8]) -> String {
    base64(data)
}

/// Decode standard base64 input (ASCII whitespace ignored, `=` padding optional).
pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    let mut padded = false;
    for &b in input.as_bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            padded = true;
            continue;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("invalid base64 character: {}", b as char)),
        };
        if padded {
            return Err("base64 data after padding".into());
        }
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= if bits == 0 { 0 } else { (1u32 << bits) - 1 };
        }
    }
    if bits >= 6 {
        return Err("truncated base64 input".into());
    }
    Ok(out)
}

/// Strip an optional `data:<mime>;base64,` prefix (any `data:...,`).
pub fn strip_data_url_prefix(s: &str) -> &str {
    let t = s.trim();
    if t.starts_with("data:") {
        if let Some((_, rest)) = t.split_once(',') {
            return rest.trim();
        }
    }
    t
}

/* ---------------- SHA-256 ---------------- */
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(msg: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut data = msg.to_vec();
    let bitlen = (msg.len() as u64) * 8;
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bitlen.to_be_bytes());
    for block in data.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/* ---------------- environment / config discovery ---------------- */

/// Read an environment variable, treating empty values as unset.
pub fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Real uid of this process: from `/proc/self/status`, falling back to `id -u`.
pub fn uid() -> Option<u32> {
    if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
        if let Some(v) = s
            .lines()
            .find_map(|l| l.strip_prefix("Uid:"))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|v| v.parse::<u32>().ok())
        {
            return Some(v);
        }
    }
    Command::new("id").arg("-u").output().ok().and_then(|o| {
        String::from_utf8_lossy(&o.stdout)
            .trim()
            .parse::<u32>()
            .ok()
    })
}

/// `$HOME` (falling back to the `/etc/passwd` entry for our uid).
pub fn home() -> String {
    if let Some(h) = env_nonempty("HOME") {
        return h;
    }
    if let Some(u) = uid() {
        if let Ok(s) = std::fs::read_to_string("/etc/passwd") {
            for line in s.lines() {
                let f: Vec<&str> = line.split(':').collect();
                if f.len() >= 6 && f[2].parse::<u32>().ok() == Some(u) && !f[5].is_empty() {
                    return f[5].to_string();
                }
            }
        }
    }
    "/".into()
}

/// `$XDG_RUNTIME_DIR`, falling back to `/run/user/<uid>` (never a hardcoded uid).
pub fn runtime_dir_from(xdg_runtime_dir: Option<&str>, uid: Option<u32>) -> Option<String> {
    match xdg_runtime_dir {
        Some(d) if !d.is_empty() => Some(d.to_string()),
        _ => uid.map(|u| format!("/run/user/{u}")),
    }
}

pub fn runtime_dir() -> String {
    runtime_dir_from(env_nonempty("XDG_RUNTIME_DIR").as_deref(), uid()).unwrap_or_default()
}

/// `${XDG_STATE_HOME:-$HOME/.local/state}/obs-rust-omarchy`.
pub fn state_dir_from(xdg_state_home: Option<&str>, home: &str) -> PathBuf {
    let base = match xdg_state_home {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from(home).join(".local/state"),
    };
    base.join("obs-rust-omarchy")
}

pub fn state_dir() -> PathBuf {
    state_dir_from(env_nonempty("XDG_STATE_HOME").as_deref(), &home())
}

/// `~/.config/obs-rust-omarchy/config.toml` (`OBS_RUST_CONFIG` overrides the file).
pub fn config_path() -> PathBuf {
    match env_nonempty("OBS_RUST_CONFIG") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(home()).join(".config/obs-rust-omarchy/config.toml"),
    }
}

fn strip_comment(s: &str) -> &str {
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                } else if c == '#' {
                    return &s[..i];
                }
            }
        }
    }
    s
}

fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    if s.len() < 2 {
        return s.to_string();
    }
    let dq = b[0] == b'"' && b[s.len() - 1] == b'"';
    let sq = b[0] == b'\'' && b[s.len() - 1] == b'\'';
    if !dq && !sq {
        return s.to_string();
    }
    let inner = &s[1..s.len() - 1];
    if !dq {
        return inner.to_string();
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

/// Tiny zero-dependency reader for `key = "value"` lines. `#` starts a comment
/// outside quotes, `[section]` headers and blank lines are ignored, surrounding
/// quotes are stripped (basic `\n`/`\t` escapes honoured in double quotes).
pub fn parse_toml_kv(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim();
        if key.is_empty() {
            continue;
        }
        let value = unquote(strip_comment(line[eq + 1..].trim()).trim());
        out.insert(key.to_string(), value);
    }
    out
}

/// Parsed `~/.config/obs-rust-omarchy/config.toml` (empty when absent).
pub fn config() -> BTreeMap<String, String> {
    std::fs::read_to_string(config_path())
        .map(|s| parse_toml_kv(&s))
        .unwrap_or_default()
}

/// Single config value; `None` when absent or empty.
pub fn config_get(key: &str) -> Option<String> {
    config().get(key).cloned().filter(|v| !v.is_empty())
}

/// Truthiness for config values (`true|1|yes|on`, case-insensitive).
pub fn cfg_truthy(raw: Option<&str>) -> bool {
    raw.is_some_and(truthy_value)
}

/// `[replay] auto_start` (flat key `auto_start`): pass `--startreplaybuffer` to
/// OBS at launch when the active profile also enables the replay buffer.
pub fn replay_auto_start_enabled(cfg: Option<&str>) -> bool {
    cfg_truthy(cfg)
}

/* ---------------- obs-websocket config ---------------- */

/// OBS-Studio-Rust config dir (`~/.config/obs-studio-rust`).
pub fn obs_config_dir() -> PathBuf {
    PathBuf::from(home()).join(".config/obs-studio-rust")
}

pub fn obs_ws_config_path() -> PathBuf {
    obs_config_dir().join("plugin_config/obs-websocket/config.json")
}

fn obs_ws_config() -> serde_json::Value {
    std::fs::read_to_string(obs_ws_config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(serde_json::Value::Null)
}

pub fn obs_ws_password() -> String {
    obs_ws_config()
        .get("server_password")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Resolve `host:port` with full precedence: `OBS_WS_HOST`/`OBS_WS_PORT` env
/// > config.toml `ws_host`/`ws_port` > OBS `config.json` `server_port`
/// > `127.0.0.1:4455`.
pub fn obs_ws_addr_from_sources(
    env_host: Option<&str>,
    env_port: Option<&str>,
    toml_host: Option<&str>,
    toml_port: Option<&str>,
    obs_port: Option<u16>,
) -> String {
    let host = [env_host, toml_host]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|h| !h.is_empty())
        .unwrap_or("127.0.0.1");
    let port = [env_port, toml_port]
        .into_iter()
        .flatten()
        .find_map(|p| p.trim().parse::<u16>().ok())
        .or(obs_port)
        .unwrap_or(4455);
    format!("{host}:{port}")
}

/// Backwards-compatible three-source resolver (env > OBS config.json > default).
pub fn obs_ws_addr_from(
    host: Option<&str>,
    port_env: Option<&str>,
    cfg_port: Option<u16>,
) -> String {
    obs_ws_addr_from_sources(host, port_env, None, None, cfg_port)
}

pub fn obs_ws_addr() -> String {
    let cfg = obs_ws_config();
    let cfg_port = cfg
        .get("server_port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok());
    let toml = config();
    obs_ws_addr_from_sources(
        env_nonempty("OBS_WS_HOST").as_deref(),
        env_nonempty("OBS_WS_PORT").as_deref(),
        toml.get("ws_host").map(String::as_str),
        toml.get("ws_port").map(String::as_str),
        cfg_port,
    )
}

/// Secret-free summary of the obs-websocket plugin config (safe to print).
pub fn obs_ws_public_config() -> serde_json::Value {
    let cfg = obs_ws_config();
    let path = obs_ws_config_path();
    serde_json::json!({
        "path": path.display().to_string(),
        "exists": path.exists(),
        "server_enabled": cfg.get("server_enabled").and_then(|v| v.as_bool()).unwrap_or(false),
        "auth_required": cfg.get("auth_required").and_then(|v| v.as_bool()).unwrap_or(false),
        "server_port": cfg.get("server_port").and_then(|v| v.as_u64()).unwrap_or(4455),
        "password_set": !obs_ws_password().is_empty(),
    })
}

/* ---------------- obs-websocket v5 client ---------------- */
pub struct Ws {
    stream: TcpStream,
    buf: Vec<u8>,
    n: u32,
}

impl Ws {
    /// Connect to the obs-websocket endpoint (see [`obs_ws_addr`]) and complete
    /// hello/identify (authenticating when the plugin requires it).
    pub fn connect() -> Result<Ws, String> {
        let addr = obs_ws_addr();
        let sock = addr
            .to_socket_addrs()
            .map_err(|e| format!("obs-websocket address {addr}: {e}"))?
            .next()
            .ok_or_else(|| format!("obs-websocket address {addr}: no socket address"))?;
        let stream = TcpStream::connect_timeout(&sock, Duration::from_secs(3))
            .map_err(|e| format!("obs-websocket connect failed ({addr}; is OBS running?): {e}"))?;
        stream.set_read_timeout(Some(Duration::from_secs(6))).ok();
        let mut ws = Ws {
            stream,
            buf: Vec::new(),
            n: 0,
        };
        let mut key = [0u8; 16];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            let _ = f.read_exact(&mut key);
        }
        let req = format!(
            "GET / HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
            base64(&key)
        );
        ws.stream
            .write_all(req.as_bytes())
            .map_err(|e| e.to_string())?;
        // read until end of headers
        let mut head = Vec::new();
        loop {
            let mut b = [0u8; 1];
            ws.stream.read_exact(&mut b).map_err(|e| e.to_string())?;
            head.push(b[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
            if head.len() > 8192 {
                return Err("handshake too long".into());
            }
        }
        if !String::from_utf8_lossy(&head).starts_with("HTTP/1.1 101") {
            return Err(format!(
                "handshake failed: {}",
                String::from_utf8_lossy(&head).lines().next().unwrap_or("")
            ));
        }
        // hello (op 0)
        let hello: serde_json::Value =
            serde_json::from_str(&ws.recv_text()?).map_err(|e| e.to_string())?;
        let mut ident =
            serde_json::json!({"op": 1, "d": {"rpcVersion": 1, "eventSubscriptions": 0}});
        if let Some(a) = hello.pointer("/d/authentication") {
            let salt = a.get("salt").and_then(|x| x.as_str()).unwrap_or("");
            let challenge = a.get("challenge").and_then(|x| x.as_str()).unwrap_or("");
            let pw = obs_ws_password();
            let secret = base64(&sha256(format!("{pw}{salt}").as_bytes()));
            let auth = base64(&sha256(format!("{secret}{challenge}").as_bytes()));
            ident["d"]["authentication"] = serde_json::Value::String(auth);
        }
        ws.send_text(&ident.to_string())?;
        let ack: serde_json::Value =
            serde_json::from_str(&ws.recv_text()?).map_err(|e| e.to_string())?;
        if ack.get("op").and_then(|x| x.as_u64()) != Some(2) {
            return Err(format!("identify failed: {ack}"));
        }
        Ok(ws)
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut hdr = vec![0x80 | opcode];
        let len = payload.len();
        if len < 126 {
            hdr.push(0x80 | len as u8);
        } else if len < 65536 {
            hdr.push(0x80 | 126);
            hdr.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            hdr.push(0x80 | 127);
            hdr.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mut mask = [0u8; 4];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            let _ = f.read_exact(&mut mask);
        }
        hdr.extend_from_slice(&mask);
        let masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream.write_all(&hdr).map_err(|e| e.to_string())?;
        self.stream.write_all(&masked).map_err(|e| e.to_string())?;
        self.stream.flush().ok();
        Ok(())
    }

    pub fn send_text(&mut self, s: &str) -> Result<(), String> {
        self.send_frame(1, s.as_bytes())
    }

    fn read_exact_buf(&mut self, n: usize) -> Result<Vec<u8>, String> {
        while self.buf.len() < n {
            let mut tmp = [0u8; 4096];
            let r = self
                .stream
                .read(&mut tmp)
                .map_err(|e| format!("ws read: {e}"))?;
            if r == 0 {
                return Err("ws closed".into());
            }
            self.buf.extend_from_slice(&tmp[..r]);
        }
        let out = self.buf.drain(..n).collect();
        Ok(out)
    }

    /// Read one complete text message (handles continuation and ping frames).
    pub fn recv_text(&mut self) -> Result<String, String> {
        let mut acc = Vec::new();
        loop {
            let h = self.read_exact_buf(2)?;
            let fin = h[0] & 0x80 != 0;
            let opcode = h[0] & 0x0f;
            let masked = h[1] & 0x80 != 0;
            let mut len = (h[1] & 0x7f) as u64;
            if len == 126 {
                let b = self.read_exact_buf(2)?;
                len = u16::from_be_bytes([b[0], b[1]]) as u64;
            } else if len == 127 {
                let b = self.read_exact_buf(8)?;
                len = u64::from_be_bytes(b.try_into().unwrap());
            }
            let mask = if masked {
                self.read_exact_buf(4)?
            } else {
                vec![]
            };
            let mut payload = self.read_exact_buf(len as usize)?;
            if masked {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i % 4];
                }
            }
            match opcode {
                0x9 => {
                    self.send_frame(0xA, &payload)?;
                    continue;
                }
                0xA => continue,
                0x8 => return Err("ws close frame".into()),
                0x1 | 0x0 => {
                    acc.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(acc).map_err(|e| e.to_string());
                    }
                }
                _ => continue,
            }
        }
    }

    /// Send an obs-websocket request and return its full response `d` object JSON string.
    pub fn req(&mut self, request_type: &str, data: serde_json::Value) -> Result<String, String> {
        self.n += 1;
        let rid = format!("r{}", self.n);
        let msg = serde_json::json!({"op": 6, "d": {"requestType": request_type, "requestId": rid, "requestData": data}});
        self.send_text(&msg.to_string())?;
        loop {
            let txt = self.recv_text()?;
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                if v.get("op").and_then(|x| x.as_u64()) == Some(7)
                    && v.pointer("/d/requestId").and_then(|x| x.as_str()) == Some(rid.as_str())
                {
                    return Ok(v["d"].to_string());
                }
            }
        }
    }
}

/* ---------------- hyprland helpers ---------------- */

fn hypr_signature_in(runtime: &str) -> Option<String> {
    let rd = std::fs::read_dir(format!("{runtime}/hypr")).ok()?;
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    names.into_iter().next()
}

/// Pick the Wayland socket name from runtime-dir entries (lowest `wayland-N` wins).
fn pick_wayland_display<I: IntoIterator<Item = String>>(names: I) -> Option<String> {
    let mut candidates: Vec<(u32, String)> = names
        .into_iter()
        .filter_map(|n| {
            let rest = n.strip_prefix("wayland-")?;
            if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            Some((rest.parse::<u32>().ok()?, n))
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next().map(|(_, n)| n)
}

fn wayland_display_in(runtime: &str) -> Option<String> {
    let rd = std::fs::read_dir(runtime).ok()?;
    pick_wayland_display(
        rd.flatten()
            .map(|e| e.file_name().to_string_lossy().to_string()),
    )
}

fn pick_x11_display<I: IntoIterator<Item = String>>(names: I) -> Option<String> {
    names.into_iter().find_map(|n| {
        let rest = n.strip_prefix('X')?;
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            None
        } else {
            Some(format!(":{digits}"))
        }
    })
}

fn x11_display_host() -> Option<String> {
    let rd = std::fs::read_dir("/tmp/.X11-unix").ok()?;
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    pick_x11_display(names)
}

/// Fill in missing session env vars (`HYPRLAND_INSTANCE_SIGNATURE`,
/// `XDG_RUNTIME_DIR`, `WAYLAND_DISPLAY`, `DISPLAY`) from what is on disk.
/// Nothing here hardcodes a uid: `/run/user/<uid>` comes from `uid()`.
pub fn hypr_env() {
    let runtime = runtime_dir();
    if env_nonempty("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        if let Some(sig) = hypr_signature_in(&runtime) {
            std::env::set_var("HYPRLAND_INSTANCE_SIGNATURE", sig);
        }
    }
    if env_nonempty("XDG_RUNTIME_DIR").is_none() {
        if let Some(r) = runtime_dir_from(None, uid()) {
            std::env::set_var("XDG_RUNTIME_DIR", r);
        }
    }
    if env_nonempty("WAYLAND_DISPLAY").is_none() {
        let rt = env_nonempty("XDG_RUNTIME_DIR").unwrap_or_else(|| runtime.clone());
        if let Some(w) = wayland_display_in(&rt) {
            std::env::set_var("WAYLAND_DISPLAY", w);
        }
    }
    if env_nonempty("DISPLAY").is_none() {
        if let Some(d) = x11_display_host() {
            std::env::set_var("DISPLAY", d);
        }
    }
}

/// Session env vars that must be forwarded to a detached OBS launch.
pub fn session_env() -> Vec<(String, String)> {
    [
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DISPLAY",
        "HYPRLAND_INSTANCE_SIGNATURE",
    ]
    .iter()
    .filter_map(|k| env_nonempty(k).map(|v| ((*k).to_string(), v)))
    .collect()
}

pub fn hypr(args: &[&str]) -> String {
    hypr_env();
    Command::new("hyprctl")
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

pub fn hypr_json(args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&hypr(args)).unwrap_or(serde_json::Value::Null)
}

pub const OBS_CLASS: &str = "io.github.obs_rust.OBSStudioRust";

pub fn hypr_dispatch(s: &str) -> String {
    hypr(&["dispatch", s])
}

/* ---------------- OBS process / window helpers ---------------- */

/// The OBS-Studio-Rust window as reported by `hyprctl -j clients`.
pub fn obs_window() -> Option<serde_json::Value> {
    hypr_json(&["-j", "clients"])
        .as_array()?
        .iter()
        .find(|c| c.get("class").and_then(|v| v.as_str()) == Some(OBS_CLASS))
        .cloned()
}

pub fn obs_window_address() -> Option<String> {
    obs_window()?
        .get("address")
        .and_then(|v| v.as_str())
        .map(String::from)
}

/// Focus the OBS client window via Hyprland. Uses the Lua dispatcher
/// (`hl.dsp.focus(...)`) used by this Omarchy/Hyprland and falls back to the
/// classic `focuswindow address:<addr>` dispatcher on older Hyprland.
pub fn focus_obs_window() -> Option<String> {
    let addr = obs_window_address()?;
    let reply = hypr_dispatch(&format!("hl.dsp.focus({{ window = \"address:{addr}\" }})"));
    let low = reply.to_lowercase();
    if low.contains("error") || low.contains("not found") || low.contains("invalid") {
        hypr_dispatch(&format!("focuswindow address:{addr}"));
    }
    Some(addr)
}

/// True when the executable name is the OBS-Studio-Rust GUI or its AppImage
/// wrapper (never one of the `obs-*` CLI tools themselves).
fn is_obs_exe(exe: &str) -> bool {
    let base = exe.rsplit('/').next().unwrap_or(exe);
    base == "obs-studio-rust-gui"
        || base == "obs-studio-rust"
        || (base.starts_with("OBS-Studio-Rust-") && base.ends_with(".AppImage"))
}

/// PIDs of running OBS-Studio-Rust processes (GUI binary and AppImage wrapper).
pub fn obs_pids() -> Vec<u32> {
    let me = std::process::id();
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return out;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(raw) = std::fs::read(e.path().join("cmdline")) else {
            continue;
        };
        let exe_bytes = raw.split(|b| *b == 0).next().unwrap_or(&[]);
        let exe = String::from_utf8_lossy(exe_bytes);
        if !exe.is_empty() && is_obs_exe(&exe) {
            out.push(pid);
        }
    }
    out.sort_unstable();
    out
}

/// Window present or any OBS-Studio-Rust process alive.
pub fn obs_running() -> bool {
    obs_window().is_some() || !obs_pids().is_empty()
}

/// Ask Hyprland to close the OBS window (`ConfirmOnExit=false` → clean exit).
pub fn request_obs_close() -> Option<String> {
    let addr = obs_window_address()?;
    hypr_dispatch(&format!(
        "hl.dsp.window.close({{ window = \"address:{addr}\" }})"
    ));
    Some(addr)
}

/// Block until BOTH the Hyprland window and every OBS-Studio-Rust process are
/// gone; returns `false` when `timeout` elapses first.
pub fn wait_obs_gone(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if obs_window().is_none() && obs_pids().is_empty() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn launcher_path() -> String {
    format!("{}/.local/bin/obs-rust", home())
}

static UNIT_SEQ: AtomicU32 = AtomicU32::new(0);

/// Fresh systemd unit name so a relaunch never collides with a stale unit.
pub fn unique_unit(prefix: &str) -> String {
    let seq = UNIT_SEQ.fetch_add(1, Ordering::Relaxed);
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{prefix}-{}-{secs}-{seq}", std::process::id())
}

/// Launch `~/.local/bin/obs-rust` detached in a fresh transient user unit
/// (stale fixed unit names from older launchers are reset first).
pub fn launch_obs() -> Result<String, String> {
    hypr_env();
    let launcher = launcher_path();
    if !std::path::Path::new(&launcher).exists() {
        return Err(format!("launcher not found: {launcher}"));
    }
    for stale in ["obs-rust-open", "obs-rust-app"] {
        let _ = Command::new("systemctl")
            .args(["--user", "reset-failed", stale])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let unit = unique_unit("obs-rust-open");
    let mut cmd = Command::new("systemd-run");
    cmd.args(["--user", "--quiet", "--collect", &format!("--unit={unit}")]);
    for (k, v) in session_env() {
        cmd.arg(format!("--setenv={k}={v}"));
    }
    cmd.arg(&launcher);
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    match cmd.status() {
        Ok(st) if st.success() => Ok(unit),
        Ok(st) => Err(format!("systemd-run failed for {unit}: {st}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Command::new(&launcher)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|c| format!("direct-{}", c.id()))
            .map_err(|e| format!("launch {launcher}: {e}")),
        Err(e) => Err(format!("systemd-run: {e}")),
    }
}

/* ---------------- portal staleness / thermals / ini ---------------- */

/// Parse field 22 (`starttime`, clock ticks since boot) from a `/proc/<pid>/stat` line.
pub fn parse_proc_stat_starttime(raw: &str) -> Option<u64> {
    let close = raw.rfind(')')?;
    let rest = raw.get(close + 1..)?;
    rest.split_whitespace().nth(19)?.parse::<u64>().ok()
}

/// Field 22 start time for `pid`, or `None` when the process is gone.
pub fn proc_start_time(pid: u32) -> Option<u64> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_proc_stat_starttime(&raw)
}

/// PIDs whose executable basename equals `name`.
pub fn pids_by_exe(name: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in rd.flatten() {
        let Some(pid) = entry.file_name().to_string_lossy().parse::<u32>().ok() else {
            continue;
        };
        let Ok(exe) = std::fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        if exe.file_name().and_then(|s| s.to_str()) == Some(name) {
            out.push(pid);
        }
    }
    out.sort_unstable();
    out
}

/// PIDs whose `/proc/<pid>/comm` equals `name` exactly. Unlike [`pids_by_exe`]
/// this distinguishes `pipewire-pulse`, whose `/proc/<pid>/exe` symlink points
/// at the `pipewire` binary.
pub fn pids_by_comm(name: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return out;
    };
    for entry in rd.flatten() {
        let Some(pid) = entry.file_name().to_string_lossy().parse::<u32>().ok() else {
            continue;
        };
        let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) else {
            continue;
        };
        if comm.trim_end_matches(['\n', '\r']) == name {
            out.push(pid);
        }
    }
    out.sort_unstable();
    out
}

/// True when the portal started before pipewire (portal holds a stale PipeWire handle).
pub fn portal_stale_after_pipewire(portal_start: Option<u64>, pipewire_start: Option<u64>) -> bool {
    match (portal_start, pipewire_start) {
        (Some(p), Some(w)) => p < w,
        _ => false,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortalStatus {
    pub portal_pid: Option<u32>,
    pub portal_start: Option<u64>,
    pub pipewire_pid: Option<u32>,
    pub pipewire_start: Option<u64>,
}

impl PortalStatus {
    pub fn stale(&self) -> bool {
        portal_stale_after_pipewire(self.portal_start, self.pipewire_start)
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "portal_stale_after_pipewire_restart": self.stale(),
            "portal_pid": self.portal_pid,
            "pipewire_pid": self.pipewire_pid,
            "portal_start_time": self.portal_start,
            "pipewire_start_time": self.pipewire_start,
        })
    }
}

fn newest_in(candidates: &[(u32, u64)]) -> Option<(u32, u64)> {
    let mut best: Option<(u32, u64)> = None;
    for &(pid, start) in candidates {
        if best.is_none_or(|(_, b)| start >= b) {
            best = Some((pid, start));
        }
    }
    best
}

/// Prefer an exact `comm == "pipewire"` match; fall back to `pipewire-pulse`
/// only when no exact pipewire process exists.
fn pick_pipewire(exact: &[(u32, u64)], pulse: &[(u32, u64)]) -> Option<(u32, u64)> {
    newest_in(exact).or_else(|| newest_in(pulse))
}

fn comm_start_times(name: &str) -> Vec<(u32, u64)> {
    pids_by_comm(name)
        .into_iter()
        .filter_map(|pid| proc_start_time(pid).map(|start| (pid, start)))
        .collect()
}

fn newest_pid_start_by_exe(name: &str) -> (Option<u32>, Option<u64>) {
    let candidates: Vec<(u32, u64)> = pids_by_exe(name)
        .into_iter()
        .filter_map(|pid| proc_start_time(pid).map(|start| (pid, start)))
        .collect();
    match newest_in(&candidates) {
        Some((pid, start)) => (Some(pid), Some(start)),
        None => (None, None),
    }
}

pub fn portal_status() -> PortalStatus {
    let (portal_pid, portal_start) = newest_pid_start_by_exe("xdg-desktop-portal-hyprland");
    let picked = pick_pipewire(
        &comm_start_times("pipewire"),
        &comm_start_times("pipewire-pulse"),
    );
    let (pipewire_pid, pipewire_start) = match picked {
        Some((pid, start)) => (Some(pid), Some(start)),
        None => (None, None),
    };
    PortalStatus {
        portal_pid,
        portal_start,
        pipewire_pid,
        pipewire_start,
    }
}

/// True when the portal process started before the current PipeWire process.
pub fn portal_stale_after_pipewire_restart() -> bool {
    portal_status().stale()
}

/// Restart `xdg-desktop-portal-hyprland.service` when stale; returns whether a
/// restart was performed.
pub fn ensure_portal_fresh() -> Result<bool, String> {
    if !portal_stale_after_pipewire_restart() {
        return Ok(false);
    }
    restart_portal_service()?;
    Ok(true)
}

/// Clean message for `repair` when obs-websocket cannot be reached.
pub fn repair_offline_message(portal_restarted: bool) -> &'static str {
    if portal_restarted {
        "Portal reconnected; click LAUNCH OBS to pick your display"
    } else {
        "OBS is not running — click LAUNCH OBS first"
    }
}

/// Parse the `Tctl:` line from `sensors` output.
pub fn parse_sensors_tctl(text: &str) -> Option<f64> {
    for line in text.lines() {
        let Some(rest) = line.split("Tctl:").nth(1) else {
            continue;
        };
        let num: String = rest
            .trim()
            .trim_start_matches('+')
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(v) = num.parse::<f64>() {
            return Some(v);
        }
    }
    None
}

fn read_temp_milli(path: &Path) -> Option<f64> {
    let raw = std::fs::read_to_string(path).ok()?;
    let v = raw.trim().parse::<f64>().ok()?;
    (v > 0.0).then_some(v / 1000.0)
}

/// CPU package temperature (Tctl) in °C: k10temp hwmon > thermal_zone0 > `sensors`.
pub fn tctl_c() -> Option<f64> {
    if let Ok(rd) = std::fs::read_dir("/sys/class/hwmon") {
        for entry in rd.flatten() {
            let dir = entry.path();
            let is_k10temp = std::fs::read_to_string(dir.join("name"))
                .map(|n| n.trim() == "k10temp")
                .unwrap_or(false);
            if is_k10temp {
                if let Some(t) = read_temp_milli(&dir.join("temp1_input")) {
                    return Some(t);
                }
            }
        }
    }
    if let Some(t) = read_temp_milli(Path::new("/sys/class/thermal/thermal_zone0/temp")) {
        return Some(t);
    }
    let out = Command::new("sensors").output().ok()?;
    parse_sensors_tctl(&String::from_utf8_lossy(&out.stdout))
}

/// Read `key` from an INI `[section]` (`section` without brackets, `key` without `=`).
pub fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut cur = String::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            cur = rest.to_string();
            continue;
        }
        if cur == section {
            if let Some(v) = t.strip_prefix(key).and_then(|s| s.strip_prefix('=')) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// Set `key=value` inside `[section]` of `text`, preserving every other line.
/// Replaces the key in place, or appends it to the end of the section; when the
/// section itself is missing it is appended (preceded by a blank line).
pub fn ini_set(text: &str, section: &str, key: &str, value: &str) -> String {
    let trailing_nl = text.is_empty() || text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let header = format!("[{section}]");
    let entry = format!("{key}={value}");
    let is_header = |l: &str| {
        let t = l.trim();
        t.starts_with('[') && t.ends_with(']')
    };
    let has_key = |l: &str| {
        l.trim_start()
            .strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    };
    if let Some(h) = lines.iter().position(|l| l.trim() == header) {
        let end = lines[h + 1..]
            .iter()
            .position(|l| is_header(l))
            .map(|i| h + 1 + i)
            .unwrap_or(lines.len());
        if let Some(k) = (h + 1..end).find(|&i| has_key(&lines[i])) {
            lines[k] = entry;
        } else {
            let mut at = end;
            while at > h + 1 && lines[at - 1].trim().is_empty() {
                at -= 1;
            }
            lines.insert(at, entry);
        }
    } else {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(header);
        lines.push(entry);
    }
    let mut out = lines.join("\n");
    if trailing_nl && !out.is_empty() {
        out.push('\n');
    }
    out
}

pub fn obs_font_scale() -> i64 {
    effective_font_scale_in(&obs_config_dir())
}

/// Active OBS profile directory: `user.ini` `[Basic] ProfileDir`, else the
/// newest directory under `basic/profiles`.
pub fn profile_dir() -> Option<PathBuf> {
    profile_dir_in(&obs_config_dir())
}

fn profile_dir_in(config_dir: &Path) -> Option<PathBuf> {
    let ini = std::fs::read_to_string(config_dir.join("user.ini")).unwrap_or_default();
    if let Some(name) = ini_get(&ini, "Basic", "ProfileDir").filter(|s| !s.is_empty()) {
        let p = config_dir.join("basic/profiles").join(&name);
        if p.is_dir() {
            return Some(p);
        }
    }
    let rd = std::fs::read_dir(config_dir.join("basic/profiles")).ok()?;
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs.pop()
}

fn profile_name_from_dir(dir: &Path) -> String {
    dir.file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn encoder_from_basic_ini(basic: &str) -> Option<String> {
    ini_get(basic, "AdvOut", "RecEncoder")
        .or_else(|| ini_get(basic, "SimpleOutput", "RecEncoder"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// `(profile basename, recording encoder)` read from disk; `("", "none")`
/// when no profile/encoder is configured.
pub fn profile_encoder_telemetry() -> (String, String) {
    let Some(dir) = profile_dir() else {
        return (String::new(), "none".to_string());
    };
    let profile = profile_name_from_dir(&dir);
    let basic = std::fs::read_to_string(dir.join("basic.ini")).unwrap_or_default();
    let encoder = encoder_from_basic_ini(&basic).unwrap_or_else(|| "none".to_string());
    (profile, encoder)
}

/// Whether a `basic.ini` body enables the replay buffer for its output mode
/// (`[AdvOut] RecRB=true` in Advanced mode, `[SimpleOutput] RecRB=true` in
/// Simple mode; either section when Mode is absent).
pub fn replay_enabled_from_basic_ini(basic: &str) -> bool {
    let mode = ini_get(basic, "Output", "Mode").unwrap_or_default();
    let enabled = |section: &str| {
        ini_get(basic, section, "RecRB").is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    };
    if mode.eq_ignore_ascii_case("advanced") {
        enabled("AdvOut")
    } else if mode.eq_ignore_ascii_case("simple") {
        enabled("SimpleOutput")
    } else {
        enabled("AdvOut") || enabled("SimpleOutput")
    }
}

fn profile_replay_buffer_enabled_in(config_dir: &Path) -> bool {
    let Some(dir) = profile_dir_in(config_dir) else {
        return false;
    };
    let basic = std::fs::read_to_string(dir.join("basic.ini")).unwrap_or_default();
    replay_enabled_from_basic_ini(&basic)
}

/// Whether the active OBS profile on disk has `RecRB=true`.
pub fn profile_replay_buffer_enabled() -> bool {
    profile_replay_buffer_enabled_in(&obs_config_dir())
}

/// True when `obs-rust` should append `--startreplaybuffer`: the active profile
/// has `RecRB=true`, `[replay] auto_start` is on, and the flag is not already
/// present in the passthrough args.
pub fn should_start_replay_buffer(
    profile_rec_rb: bool,
    auto_start_cfg: Option<&str>,
    existing_args: &[String],
) -> bool {
    profile_rec_rb
        && replay_auto_start_enabled(auto_start_cfg)
        && !existing_args
            .iter()
            .any(|a| a.trim() == "--startreplaybuffer")
}

/// Active preset name when the on-disk profile matches a known preset
/// (`vaapi-hevc` / `vaapi-h264` / `nvenc` / `x264-1080` / `x264-1440`), else `""`.
pub fn profile_preset_telemetry() -> String {
    let Some(dir) = profile_dir() else {
        return String::new();
    };
    let basic = std::fs::read_to_string(dir.join("basic.ini")).unwrap_or_default();
    let recorder = std::fs::read_to_string(dir.join("recordEncoder.json")).unwrap_or_default();
    let videos = videos_dir();
    PROFILE_PRESETS
        .iter()
        .copied()
        .find(|p| profile_matches_preset_in(&basic, &recorder, p, &videos, None))
        .unwrap_or("")
        .to_string()
}

/* ---------------- encoder profile presets (apply-profile) ---------------- */

/// Preset names accepted by `apply-profile` / the HUD / `obs_ctl`.
pub const PROFILE_PRESETS: [&str; 5] = [
    "vaapi-hevc",
    "vaapi-h264",
    "nvenc",
    "x264-1080",
    "x264-1440",
];
pub const DEFAULT_PROFILE_PRESET: &str = "x264-1080";
/// Profile directory created when `user.ini` has no `[Basic] ProfileDir`.
pub const DEFAULT_PROFILE_NAME: &str = "HUD_Game";
/// Hard guard message while an OBS process is alive.
pub const OBS_RUNNING_APPLY_ERR: &str = "Close OBS before applying encoder profile";
/// Fallback DRM render node when `/dev/dri/by-path` has no `*-render` entry.
pub const DEFAULT_VAAPI_DEVICE: &str = "/dev/dri/renderD128";
/// Replay buffer defaults written by the `x264-1080` preset (both `[AdvOut]`
/// and `[SimpleOutput]`): 60 s lookback, 1024 MB, prefix `Replay`.
pub const REPLAY_BUFFER_DEFAULT_SECS: u64 = 60;
pub const REPLAY_BUFFER_SIZE_MB: u64 = 1024;
pub const REPLAY_BUFFER_PREFIX: &str = "Replay";

/// Replay lookback seconds to enable for `preset`: an explicit
/// `--replay-buffer <sec>` wins; otherwise `x264-1080` enables 60 s and the
/// other presets leave the replay keys untouched.
fn effective_replay_buffer_secs(preset: &str, explicit: Option<u64>) -> Option<u64> {
    explicit.or(if preset == "x264-1080" {
        Some(REPLAY_BUFFER_DEFAULT_SECS)
    } else {
        None
    })
}

/// Write `RecRB=true`, `RecRBTime`, `RecRBSize` and `RecRBPrefix` into both
/// `[AdvOut]` and `[SimpleOutput]` (only these four replay keys).
fn apply_replay_buffer_ini(out: &str, secs: u64) -> String {
    let mut s = out.to_string();
    for section in ["AdvOut", "SimpleOutput"] {
        s = ini_set(&s, section, "RecRB", "true");
        s = ini_set(&s, section, "RecRBTime", &secs.to_string());
        s = ini_set(&s, section, "RecRBSize", &REPLAY_BUFFER_SIZE_MB.to_string());
        s = ini_set(&s, section, "RecRBPrefix", REPLAY_BUFFER_PREFIX);
    }
    s
}

/// Canonical preset name: trimmed, lowercased, empty → `x264-1080`.
pub fn normalize_preset(preset: &str) -> Result<&'static str, String> {
    let low = preset.trim().to_ascii_lowercase();
    let name = if low.is_empty() {
        DEFAULT_PROFILE_PRESET
    } else {
        low.as_str()
    };
    PROFILE_PRESETS
        .iter()
        .copied()
        .find(|p| *p == name)
        .ok_or_else(|| {
            format!(
                "unknown preset {name:?} (use vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440; default x264-1080)"
            )
        })
}

/// First `*-render` DRM device under `/dev/dri/by-path`, else
/// [`DEFAULT_VAAPI_DEVICE`]. Machine-specific paths are discovered, never
/// hardcoded.
pub fn vaapi_device() -> String {
    let Ok(rd) = std::fs::read_dir("/dev/dri/by-path") else {
        return DEFAULT_VAAPI_DEVICE.to_string();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with("-render"))
        .collect();
    names.sort();
    match names.first() {
        Some(n) => format!("/dev/dri/by-path/{n}"),
        None => DEFAULT_VAAPI_DEVICE.to_string(),
    }
}

/// `recordEncoder.json` body for `preset`. VAAPI HEVC carries `"profile": 2`
/// (Main10) as an **integer** — string names parse to 0 and fail with
/// "No usable encoding profile found". `bframes` stays 0: this OBS VAAPI
/// build ignores the key.
pub fn record_encoder_settings(preset: &str, device: Option<&str>) -> serde_json::Value {
    let dev = device.unwrap_or(DEFAULT_VAAPI_DEVICE);
    match preset {
        "vaapi-h264" => serde_json::json!({
            "vaapi_device": dev,
            "rate_control": "CBR",
            "bitrate": 30000,
            "maxrate": 30000,
            "keyint_sec": 2,
            "bframes": 0,
        }),
        "nvenc" => serde_json::json!({
            "rate_control": "CQP",
            "cqp": 18,
            "keyint_sec": 2,
            "bf": 0,
            "preset": "p5",
        }),
        "x264-1080" | "x264-1440" => serde_json::json!({
            "rate_control": "CRF",
            "crf": 18,
            "preset": "veryfast",
            "profile": "high",
            "keyint_sec": 2,
            "tune": "",
        }),
        _ => serde_json::json!({
            "vaapi_device": dev,
            "rate_control": "CQP",
            "qp": 20,
            "keyint_sec": 2,
            "profile": 2,
            "bframes": 0,
        }),
    }
}

/// `(stream Encoder, read Encoder)` for `[AdvOut]` in `basic.ini`.
fn preset_encoders(preset: &str) -> (&'static str, &'static str) {
    match preset {
        "vaapi-h264" => ("ffmpeg_vaapi_tex", "ffmpeg_vaapi_tex"),
        "nvenc" => ("jim_nvenc", "jim_nvenc"),
        "x264-1080" | "x264-1440" => ("obs_x264", "obs_x264"),
        _ => ("ffmpeg_vaapi_tex", "hevc_ffmpeg_vaapi_tex"),
    }
}

/// `[Video] ColorFormat` for `preset`: Main10 HEVC needs 10-bit input (P010);
/// the H.264/NVENC/x264 presets stay 8-bit (NV12).
fn preset_color_format(preset: &str) -> &'static str {
    match preset {
        "vaapi-hevc" => "P010",
        _ => "NV12",
    }
}

/// `basic.ini` after applying `preset`: Advanced output, hardware Read encoder,
/// MKV container and `$HOME/Videos/OBS-Rust` (or the configured videos dir).
fn basic_ini_for_preset(
    existing: &str,
    preset: &str,
    videos_dir: &Path,
    replay_buffer: Option<u64>,
) -> String {
    let (stream_encoder, rec_encoder) = preset_encoders(preset);
    let color_format = preset_color_format(preset);
    let dir = videos_dir.display().to_string();
    // SimpleOutput is inactive in Advanced mode; don't churn its container
    // when the profile is already on the Advanced output path.
    let was_advanced = ini_get(existing, "Output", "Mode")
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("Advanced"));
    let mut out = existing.to_string();
    out = ini_set(&out, "Output", "Mode", "Advanced");
    out = ini_set(&out, "AdvOut", "Encoder", stream_encoder);
    out = ini_set(&out, "AdvOut", "RecEncoder", rec_encoder);
    out = ini_set(&out, "AdvOut", "RecFormat2", "mkv");
    out = ini_set(&out, "AdvOut", "RecFilePath", &dir);
    out = ini_set(&out, "SimpleOutput", "FilePath", &dir);
    if !was_advanced {
        out = ini_set(&out, "SimpleOutput", "RecFormat2", "mkv");
    }
    out = ini_set(&out, "Video", "ColorFormat", color_format);
    // x264-1080 records 1080p on the CPU; keep the 1440p base canvas and
    // scale the output. x264-1440 records at the base canvas (2560x1440,
    // no rescale). Other presets leave OutputCX/CY untouched.
    match preset {
        "x264-1080" => {
            out = ini_set(&out, "Video", "OutputCX", "1920");
            out = ini_set(&out, "Video", "OutputCY", "1080");
        }
        "x264-1440" => {
            out = ini_set(&out, "Video", "OutputCX", "2560");
            out = ini_set(&out, "Video", "OutputCY", "1440");
        }
        _ => {}
    }
    if let Some(secs) = effective_replay_buffer_secs(preset, replay_buffer) {
        out = apply_replay_buffer_ini(&out, secs);
    }
    out
}

/// Semantic JSON equality for `recordEncoder.json` bodies (key order and
/// whitespace are irrelevant; OBS/hand-formatted files stay untouched).
fn json_values_equal_text(a: &str, b: &str) -> bool {
    match (
        serde_json::from_str::<serde_json::Value>(a),
        serde_json::from_str::<serde_json::Value>(b),
    ) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// Whether `basic.ini` + `recordEncoder.json` already express `preset` on the
/// recording path (recording-relevant keys + semantic recordEncoder match).
fn profile_matches_preset_in(
    basic: &str,
    recorder: &str,
    preset: &str,
    videos_dir: &Path,
    replay_buffer: Option<u64>,
) -> bool {
    let (_, rec_encoder) = preset_encoders(preset);
    let dir = videos_dir.display().to_string();
    let eq = |section: &str, key: &str, want: &str| {
        ini_get(basic, section, key)
            .map(|v| v.trim() == want)
            .unwrap_or(false)
    };
    if !eq("Output", "Mode", "Advanced")
        || !eq("AdvOut", "RecEncoder", rec_encoder)
        || !eq("AdvOut", "RecFormat2", "mkv")
        || !eq("AdvOut", "RecFilePath", &dir)
        || !eq("Video", "ColorFormat", preset_color_format(preset))
    {
        return false;
    }
    let want_output = match preset {
        "x264-1080" => Some(("1920", "1080")),
        "x264-1440" => Some(("2560", "1440")),
        _ => None,
    };
    if let Some((cx, cy)) = want_output {
        if !eq("Video", "OutputCX", cx) || !eq("Video", "OutputCY", cy) {
            return false;
        }
    }
    if let Some(secs) = effective_replay_buffer_secs(preset, replay_buffer) {
        let secs_s = secs.to_string();
        let size_s = REPLAY_BUFFER_SIZE_MB.to_string();
        for section in ["AdvOut", "SimpleOutput"] {
            if !eq(section, "RecRB", "true")
                || !eq(section, "RecRBTime", &secs_s)
                || !eq(section, "RecRBSize", &size_s)
                || !eq(section, "RecRBPrefix", REPLAY_BUFFER_PREFIX)
            {
                return false;
            }
        }
    }
    let planned = record_encoder_settings(preset, Some(&vaapi_device()));
    json_values_equal_text(recorder, &planned.to_string())
}

/// Profile name from a `user.ini` body: `[Basic] ProfileDir`, rejecting values
/// that could escape `basic/profiles` (slashes, `..`).
fn profile_dir_name_from_ini(user_ini: &str) -> Option<String> {
    ini_get(user_ini, "Basic", "ProfileDir")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\') && !s.contains(".."))
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `<path>.bak-<ts>` (with `-1`, `-2`, … appended when that name is taken).
fn backup_path_for(path: &Path, ts: u64) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".bak-{ts}"));
    let mut cand = PathBuf::from(name);
    let mut n = 1u32;
    while cand.exists() {
        let mut alt = path.as_os_str().to_os_string();
        alt.push(format!(".bak-{ts}-{n}"));
        cand = PathBuf::from(alt);
        n += 1;
    }
    cand
}

/// Write `content` to `<path>.tmp-<pid>` then rename over `path`.
fn write_text_atomic(path: &Path, content: &str) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, content).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename {}: {e}", path.display())
    })
}

/// Apply an encoder preset to the active OBS profile under `config_dir`
/// (`~/.config/obs-studio-rust`), writing `basic.ini` + `recordEncoder.json`
/// (and `user.ini` when `ProfileDir` was unset and `HUD_Game` had to be
/// created) with timestamped backups. `dry_run` plans everything and writes
/// nothing; `obs_running` refuses a real write with [`OBS_RUNNING_APPLY_ERR`]
/// but is reported as `"obs_running": true` by a dry run.
pub fn apply_profile_in(
    config_dir: &Path,
    videos_dir: &Path,
    preset: &str,
    dry_run: bool,
    obs_running: bool,
    now_secs: u64,
) -> Result<serde_json::Value, String> {
    apply_profile_with_replay_in(
        config_dir,
        videos_dir,
        preset,
        dry_run,
        obs_running,
        now_secs,
        None,
    )
}

/// Same as [`apply_profile_in`] with an optional explicit replay-buffer
/// lookback (`--replay-buffer <sec>`). `None` means the preset default:
/// `x264-1080` enables 60 s; other presets leave the replay keys untouched.
pub fn apply_profile_with_replay_in(
    config_dir: &Path,
    videos_dir: &Path,
    preset: &str,
    dry_run: bool,
    obs_running: bool,
    now_secs: u64,
    replay_buffer: Option<u64>,
) -> Result<serde_json::Value, String> {
    let preset = normalize_preset(preset)?;
    if replay_buffer == Some(0) {
        return Err("--replay-buffer must be a positive number of seconds".to_string());
    }
    if obs_running && !dry_run {
        return Err(OBS_RUNNING_APPLY_ERR.to_string());
    }
    let replay_secs = effective_replay_buffer_secs(preset, replay_buffer);

    let user_ini_path = config_dir.join("user.ini");
    let user_ini_existing = std::fs::read_to_string(&user_ini_path).unwrap_or_default();
    let (profile_name, user_ini_new) = match profile_dir_name_from_ini(&user_ini_existing) {
        Some(n) => (n, None),
        None => (
            DEFAULT_PROFILE_NAME.to_string(),
            Some(ini_set(
                &user_ini_existing,
                "Basic",
                "ProfileDir",
                DEFAULT_PROFILE_NAME,
            )),
        ),
    };
    let profile_dir = config_dir.join("basic/profiles").join(&profile_name);

    // Desired file contents, in write order.
    let basic_path = profile_dir.join("basic.ini");
    let recorder_path = profile_dir.join("recordEncoder.json");
    let basic_existing = std::fs::read_to_string(&basic_path).unwrap_or_default();
    let basic_new = basic_ini_for_preset(&basic_existing, preset, videos_dir, replay_buffer);
    let recorder_new = format!(
        "{}\n",
        record_encoder_settings(preset, Some(&vaapi_device()))
    );
    let recorder_existing = std::fs::read_to_string(&recorder_path).ok();
    let planned_settings = record_encoder_settings(preset, Some(&vaapi_device()));
    let planned_color_format = preset_color_format(preset);
    let already_applied = profile_matches_preset_in(
        &basic_existing,
        recorder_existing.as_deref().unwrap_or(""),
        preset,
        videos_dir,
        replay_buffer,
    );
    let mut planned: Vec<(PathBuf, String)> = Vec::new();
    if let Some(ini_new) = &user_ini_new {
        if *ini_new != user_ini_existing {
            planned.push((user_ini_path.clone(), ini_new.clone()));
        }
    }
    if !already_applied {
        if basic_new != basic_existing {
            planned.push((basic_path.clone(), basic_new));
        }
        if recorder_existing.is_none()
            || !json_values_equal_text(recorder_existing.as_deref().unwrap_or(""), &recorder_new)
        {
            planned.push((recorder_path.clone(), recorder_new));
        }
    }

    let mut backups: Vec<String> = Vec::new();
    let mut backup_plans: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (path, _) in &planned {
        if path.exists() {
            let bak = backup_path_for(path, now_secs);
            backups.push(bak.display().to_string());
            backup_plans.push((path.clone(), bak));
        }
    }
    let planned_paths: Vec<String> = planned
        .iter()
        .map(|(p, _)| p.display().to_string())
        .collect();

    if dry_run {
        return Ok(serde_json::json!({
            "ok": true,
            "dry_run": true,
            "preset": preset,
            "profile_dir": profile_dir.display().to_string(),
            "obs_running": obs_running,
            "backups": backups,
            "updated_files": planned_paths,
            "record_encoder": planned_settings,
            "color_format": planned_color_format,
            "replay_buffer_secs": replay_secs,
        }));
    }

    std::fs::create_dir_all(&profile_dir)
        .map_err(|e| format!("mkdir {}: {e}", profile_dir.display()))?;
    for (path, bak) in &backup_plans {
        std::fs::copy(path, bak).map_err(|e| format!("backup {}: {e}", path.display()))?;
    }
    let mut updated_files: Vec<String> = Vec::new();
    for (path, content) in &planned {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        write_text_atomic(path, content)?;
        updated_files.push(path.display().to_string());
    }

    Ok(serde_json::json!({
        "ok": true,
        "dry_run": false,
        "preset": preset,
        "profile_dir": profile_dir.display().to_string(),
        "obs_running": obs_running,
        "backups": backups,
        "updated_files": updated_files,
        "record_encoder": planned_settings,
        "color_format": planned_color_format,
        "replay_buffer_secs": replay_secs,
    }))
}

/// Apply an encoder preset to the live OBS config (`obs_config_dir()`,
/// `videos_dir()`, real `obs_pids()` guard, wall-clock timestamp).
pub fn apply_profile(preset: &str, dry_run: bool) -> Result<serde_json::Value, String> {
    apply_profile_with_replay(preset, dry_run, None)
}

/// Live [`apply_profile`] with an explicit `--replay-buffer <sec>` lookback.
pub fn apply_profile_with_replay(
    preset: &str,
    dry_run: bool,
    replay_buffer: Option<u64>,
) -> Result<serde_json::Value, String> {
    apply_profile_with_replay_in(
        &obs_config_dir(),
        &videos_dir(),
        preset,
        dry_run,
        !obs_pids().is_empty(),
        unix_now_secs(),
        replay_buffer,
    )
}

/* ---------------- recordings directory / clip listing ---------------- */

/// Expand a leading `~` / `~/` against an explicit home directory.
pub fn expand_tilde_in(path: &str, home: &str) -> PathBuf {
    if path == "~" {
        return PathBuf::from(home);
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

/// Expand a leading `~` / `~/` against `$HOME`.
pub fn expand_tilde(path: &str) -> PathBuf {
    expand_tilde_in(path, &home())
}

/// `videos_dir` from config.toml (default `~/Videos/OBS-Rust`).
pub fn videos_dir() -> PathBuf {
    match config_get("videos_dir") {
        Some(v) => expand_tilde(&v),
        None => PathBuf::from(home()).join("Videos/OBS-Rust"),
    }
}

/// Recording output directory declared by a `basic.ini` body: `[Output]
/// Mode=Advanced` uses `[AdvOut] RecFilePath` (falling back to `[SimpleOutput]
/// FilePath`); any other mode uses `[SimpleOutput] FilePath`.
pub fn record_output_dir_from_ini(basic: &str) -> Option<String> {
    let non_empty = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let advanced = ini_get(basic, "Output", "Mode")
        .map(|m| m.trim().eq_ignore_ascii_case("Advanced"))
        .unwrap_or(false);
    if advanced {
        if let Some(p) = non_empty(ini_get(basic, "AdvOut", "RecFilePath")) {
            return Some(p);
        }
    }
    non_empty(ini_get(basic, "SimpleOutput", "FilePath"))
}

/// Recording output directory from the active OBS profile's `basic.ini`.
pub fn record_output_dir() -> Option<String> {
    let dir = profile_dir()?;
    let basic = std::fs::read_to_string(dir.join("basic.ini")).ok()?;
    record_output_dir_from_ini(&basic)
}

/// Pure comparison behind [`record_dir_ok`]: rejects missing, relative,
/// `~`-relative and `$HOME`-literal values (OBS does not expand `$HOME`),
/// then requires `canonicalize(record) == canonicalize(videos)`.
pub fn record_dir_ok_in(record: Option<&str>, videos: &Path) -> bool {
    let Some(raw) = record.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if raw.contains("$HOME") || raw.starts_with('$') || raw.starts_with('~') {
        return false;
    }
    let rec = Path::new(raw);
    if !rec.is_absolute() {
        return false;
    }
    match (std::fs::canonicalize(rec), std::fs::canonicalize(videos)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Whether the active profile's record output directory resolves to the same
/// canonical directory as [`videos_dir`].
pub fn record_dir_ok() -> bool {
    record_dir_ok_in(record_output_dir().as_deref(), &videos_dir())
}

/* ---------------- path confinement (HUD IPC hardening) ---------------- */

/// Canonicalize `root` and `path`, then require `path` to resolve to a regular
/// file inside `root` whose extension is listed in `allowed_exts`
/// (case-insensitive, with or without a leading dot). Rejects `..` traversal,
/// symlinks escaping `root`, absolute paths elsewhere (`/etc/passwd`) and
/// missing files. Returns the canonical path.
pub fn confine_to_videos_dir_in(
    root: &Path,
    path: &str,
    allowed_exts: &[&str],
) -> Result<PathBuf, String> {
    let root_canon = std::fs::canonicalize(root)
        .map_err(|e| format!("videos dir unavailable ({}): {e}", root.display()))?;
    let raw = path.trim();
    if raw.is_empty() {
        return Err("path is empty".into());
    }
    let candidate = expand_tilde(raw);
    let canon = std::fs::canonicalize(&candidate)
        .map_err(|_| format!("file not found: {}", candidate.display()))?;
    if !canon.starts_with(&root_canon) {
        return Err(format!(
            "path outside videos dir ({}): {}",
            root_canon.display(),
            canon.display()
        ));
    }
    if !canon.is_file() {
        return Err(format!("not a file: {}", canon.display()));
    }
    let ext = canon
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let allowed = !ext.is_empty()
        && allowed_exts
            .iter()
            .any(|a| a.trim().trim_start_matches('.').eq_ignore_ascii_case(&ext));
    if !allowed {
        let shown = if ext.is_empty() {
            "(none)".to_string()
        } else {
            format!(".{ext}")
        };
        return Err(format!(
            "extension not allowed for {}: {shown}",
            canon.display()
        ));
    }
    Ok(canon)
}

/// [`confine_to_videos_dir_in`] against the live [`videos_dir`] root.
pub fn confine_to_videos_dir(path: &str, allowed_exts: &[&str]) -> Result<PathBuf, String> {
    confine_to_videos_dir_in(&videos_dir(), path, allowed_exts)
}

/* ---------------- disk-space guard ---------------- */

/// Below this many GiB free on `videos_dir`, recordings risk filling the disk.
pub const DISK_LOW_GB: f64 = 10.0;

/// Parse available bytes from `df -PB1` output (last data line, `Available`).
/// POSIX `df -P` may wrap a long filesystem name onto its own line: that data
/// line then has 5 columns (blocks used avail capacity mount) instead of 6.
pub fn parse_df_avail_bytes(out: &str) -> Option<u64> {
    let line = out.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    let avail = match cols.len() {
        n if n >= 6 => cols[3],
        5 => cols[2],
        _ => return None,
    };
    avail.parse::<u64>().ok()
}

/// Bytes -> GiB rounded to one decimal (`df -PB1` reports 1-byte blocks).
pub fn bytes_to_gb(bytes: u64) -> f64 {
    ((bytes as f64) / 1_073_741_824.0 * 10.0).round() / 10.0
}

/// True when the free-space reading is known and below [`DISK_LOW_GB`].
pub fn disk_low(disk_free_gb: Option<f64>) -> bool {
    disk_free_gb.is_some_and(|gb| gb < DISK_LOW_GB)
}

/// Exact user-facing refusal when a new recording would start below the
/// [`DISK_LOW_GB`] floor.
pub const DISK_LOW_RECORD_MSG: &str =
    "Low disk space (< 10 GiB free) — free space before recording";

/// Refuse a new recording when free space is known to be below [`DISK_LOW_GB`]
/// unless the caller explicitly opts in with `force`.
pub fn start_record_disk_guard(disk_free_gb: Option<f64>, force: bool) -> Result<(), String> {
    if !force && disk_low(disk_free_gb) {
        Err(DISK_LOW_RECORD_MSG.to_string())
    } else {
        Ok(())
    }
}

/// Free GiB (1 decimal) on [`videos_dir`], read via `df -PB1` (zero extra crates).
pub fn disk_free_gb() -> Option<f64> {
    let dir = videos_dir();
    let out = Command::new("df")
        .args(["-PB1", &dir.to_string_lossy()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_df_avail_bytes(&String::from_utf8_lossy(&out.stdout)).map(bytes_to_gb)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::from(yoe as u32) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// UTC `YYYY-MM-DD HH:MM` for a Unix timestamp.
pub fn format_epoch_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

/// List `.mkv`/`.mp4`/`.mov`/`.webm` files in `dir`, newest first.
pub fn list_clips_in(dir: &Path) -> serde_json::Value {
    let mut clips: Vec<(SystemTime, String, String, u64)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "mkv" | "mp4" | "mov" | "webm") {
                continue;
            }
            let Ok(md) = entry.metadata() else {
                continue;
            };
            let modified = md.modified().unwrap_or(UNIX_EPOCH);
            clips.push((
                modified,
                entry.file_name().to_string_lossy().to_string(),
                path.display().to_string(),
                md.len(),
            ));
        }
    }
    clips.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let clips_json: Vec<serde_json::Value> = clips
        .into_iter()
        .map(|(modified, name, path, size)| {
            let secs = modified
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            serde_json::json!({
                "name": name,
                "path": path,
                "size": size,
                "modified": format_epoch_utc(secs),
            })
        })
        .collect();
    serde_json::json!({"dir": dir.display().to_string(), "clips": clips_json})
}

pub fn list_clips() -> serde_json::Value {
    list_clips_in(&videos_dir())
}

/* ---------------- sibling CLI tools ---------------- */

/// Path to a sibling `obs-*` binary (next to this exe, else `~/.local/bin`).
pub fn sibling_bin(name: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(home()).join(".local/bin").join(name)
}

/// Run a sibling tool; returns `(success, combined stdout+stderr)`.
pub fn run_sibling(name: &str, args: &[&str]) -> Result<(bool, String), String> {
    let bin = sibling_bin(name);
    let out = Command::new(&bin)
        .args(args)
        .output()
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    let mut text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !err.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&err);
    }
    Ok((out.status.success(), text))
}

/* ---------------- shared obs-websocket helpers ---------------- */

pub const CAPTURE_KIND: &str = "pipewire-screen-capture-source";

pub fn obs_req(
    ws: &mut Ws,
    ty: &str,
    data: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let raw = ws.req(ty, data)?;
    serde_json::from_str(&raw).map_err(|e| format!("{ty}: invalid response JSON: {e}"))
}

pub fn obs_ok(v: &serde_json::Value) -> bool {
    v.pointer("/requestStatus/result")
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
}

pub fn obs_request_status(v: &serde_json::Value) -> serde_json::Value {
    v.get("requestStatus")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

pub fn first_kind_input(ws: &mut Ws, kind: &str) -> Result<Option<String>, String> {
    let r = obs_req(ws, "GetInputList", serde_json::json!({}))?;
    if !obs_ok(&r) {
        return Err(format!("GetInputList failed: {}", obs_request_status(&r)));
    }
    let found = r
        .pointer("/responseData/inputs")
        .and_then(|v| v.as_array())
        .and_then(|a| {
            a.iter().find(|i| {
                let k = |key: &str| i.get(key).and_then(|v| v.as_str());
                k("inputKind") == Some(kind) || k("unversionedInputKind") == Some(kind)
            })
        })
        .and_then(|i| i.get("inputName"))
        .and_then(|n| n.as_str())
        .map(String::from);
    Ok(found)
}

/* ---------------- audio mixer helpers ---------------- */

/// Input kinds considered audio sources (Pulse/PipeWire/ALSA/audio capture).
/// Video/screen/window/image capture kinds are excluded even when they share
/// a backend marker with audio (e.g. `pipewire-screen-capture-source`).
pub fn is_audio_input_kind(kind: &str) -> bool {
    let k = kind.trim().to_ascii_lowercase();
    if k.is_empty() {
        return false;
    }
    const NON_AUDIO: [&str; 9] = [
        "video",
        "screen",
        "display",
        "window",
        "image",
        "slideshow",
        "camera",
        "v4l2",
        "browser",
    ];
    if NON_AUDIO.iter().any(|m| k.contains(m)) {
        return false;
    }
    const AUDIO: [&str; 9] = [
        "pulse",
        "pipewire",
        "alsa",
        "audio",
        "sound",
        "wasapi",
        "coreaudio",
        "sndio",
        "jack",
    ];
    AUDIO.iter().any(|m| k.contains(m))
}

/// Extract `(inputName, inputKind)` pairs for audio inputs from a GetInputList response.
pub fn audio_inputs_from_list(list_response: &serde_json::Value) -> Vec<(String, String)> {
    list_response
        .pointer("/responseData/inputs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|inp| {
                    let name = inp
                        .get("inputName")
                        .and_then(|x| x.as_str())
                        .map(str::trim)?
                        .to_string();
                    let kind = inp
                        .get("inputKind")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    if name.is_empty() || !is_audio_input_kind(&kind) {
                        return None;
                    }
                    Some((name, kind))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Query OBS for audio inputs and their mute state: `[{name, kind, muted}]`.
pub fn audio_inputs(ws: &mut Ws) -> Result<Vec<serde_json::Value>, String> {
    let list = obs_req(ws, "GetInputList", serde_json::json!({}))?;
    if !obs_ok(&list) {
        return Err(format!(
            "GetInputList failed: {}",
            obs_request_status(&list)
        ));
    }
    let mut out = Vec::new();
    for (name, kind) in audio_inputs_from_list(&list) {
        let r = obs_req(ws, "GetInputMute", serde_json::json!({"inputName": name}))?;
        let muted = muted_from_response(&r)?;
        out.push(serde_json::json!({
            "name": name,
            "kind": kind,
            "muted": muted,
        }));
    }
    Ok(out)
}

/// Interpret a `GetInputMute` response: a failed request must never be
/// silently reported as "unmuted" (`false`).
pub fn muted_from_response(r: &serde_json::Value) -> Result<bool, String> {
    if !obs_ok(r) {
        return Err(format!("GetInputMute failed: {}", obs_request_status(r)));
    }
    Ok(r.pointer("/responseData/inputMuted")
        .and_then(|x| x.as_bool())
        .unwrap_or(false))
}

/// Mute/unmute an input explicitly (`Some(bool)`, SetInputMute) or toggle it
/// (`None`, ToggleInputMute); reports the resulting mute state.
pub fn toggle_input_mute(
    ws: &mut Ws,
    input_name: &str,
    muted: Option<bool>,
) -> Result<serde_json::Value, String> {
    let name = input_name.trim();
    if name.is_empty() {
        return Err("mute requires a non-empty input name".into());
    }
    let (ty, data) = match muted {
        Some(m) => (
            "SetInputMute",
            serde_json::json!({"inputName": name, "inputMuted": m}),
        ),
        None => ("ToggleInputMute", serde_json::json!({"inputName": name})),
    };
    let r = obs_req(ws, ty, data)?;
    let ok = obs_ok(&r);
    let mut state = r
        .pointer("/responseData/inputMuted")
        .and_then(|x| x.as_bool());
    if ok && state.is_none() {
        if let Ok(g) = obs_req(ws, "GetInputMute", serde_json::json!({"inputName": name})) {
            if obs_ok(&g) {
                state = g
                    .pointer("/responseData/inputMuted")
                    .and_then(|x| x.as_bool());
            }
        }
    }
    Ok(serde_json::json!({
        "ok": ok,
        "action": ty,
        "requestType": ty,
        "input": name,
        "muted": state,
        "requestStatus": obs_request_status(&r),
    }))
}

pub fn resolve_capture_input(
    ws: &mut Ws,
    arg: Option<&str>,
) -> Result<(String, &'static str), String> {
    if let Some(a) = arg.filter(|a| !a.trim().is_empty()) {
        return Ok((a.trim().to_string(), "arg"));
    }
    if let Some(c) = config_get("capture_source") {
        return Ok((c, "config"));
    }
    match first_kind_input(ws, CAPTURE_KIND)? {
        Some(name) => Ok((name, "auto")),
        None => Err(format!(
            "no input name given, no `capture_source` in config.toml, and no {CAPTURE_KIND} input in OBS"
        )),
    }
}

pub fn current_program_scene(ws: &mut Ws) -> Result<String, String> {
    let v = obs_req(ws, "GetCurrentProgramScene", serde_json::json!({}))?;
    if !obs_ok(&v) {
        return Err(format!(
            "GetCurrentProgramScene failed: {}",
            obs_request_status(&v)
        ));
    }
    let rd = v
        .get("responseData")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    rd.get("currentProgramSceneName")
        .or_else(|| rd.get("sceneName"))
        .and_then(|x| x.as_str())
        .map(String::from)
        .ok_or_else(|| "GetCurrentProgramScene returned no scene name".to_string())
}

#[derive(Clone, Debug, Default)]
pub struct CaptureItem {
    pub scene: String,
    pub scene_item_id: i64,
    pub width: f64,
    pub height: f64,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

/// Find `input` as a scene item, preferring the current program scene.
pub fn find_capture_item(
    ws: &mut Ws,
    input: &str,
    current_scene: Option<&str>,
) -> Result<Option<CaptureItem>, String> {
    let mut scenes: Vec<String> = Vec::new();
    if let Some(s) = current_scene.filter(|s| !s.is_empty()) {
        scenes.push(s.to_string());
    }
    let list = obs_req(ws, "GetSceneList", serde_json::json!({}))?;
    if let Some(a) = list
        .pointer("/responseData/scenes")
        .and_then(|v| v.as_array())
    {
        for s in a {
            if let Some(name) = s.get("sceneName").and_then(|x| x.as_str()) {
                if !scenes.iter().any(|x| x == name) {
                    scenes.push(name.to_string());
                }
            }
        }
    }
    for scene in scenes {
        let items = obs_req(
            ws,
            "GetSceneItemList",
            serde_json::json!({"sceneName": scene.as_str()}),
        )?;
        let arr = items
            .pointer("/responseData/sceneItems")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for it in arr {
            if it.get("sourceName").and_then(|v| v.as_str()) != Some(input) {
                continue;
            }
            let t = it
                .get("sceneItemTransform")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let n = |k: &str| t.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
            return Ok(Some(CaptureItem {
                scene: scene.clone(),
                scene_item_id: it.get("sceneItemId").and_then(|v| v.as_i64()).unwrap_or(0),
                width: n("width"),
                height: n("height"),
                x: n("positionX"),
                y: n("positionY"),
                scale: n("scaleX"),
            }));
        }
    }
    Ok(None)
}

pub fn grab_preview_png(
    ws: &mut Ws,
    scene: Option<&str>,
    image_width: u32,
    quality: u32,
) -> Result<Vec<u8>, String> {
    let scene = match scene.filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => current_program_scene(ws)?,
    };
    let v = obs_req(
        ws,
        "GetSourceScreenshot",
        serde_json::json!({
            "sourceName": scene.as_str(),
            "imageFormat": "png",
            "imageWidth": image_width,
            "imageCompressionQuality": quality,
        }),
    )?;
    if !obs_ok(&v) {
        return Err(format!(
            "GetSourceScreenshot failed: {}",
            obs_request_status(&v)
        ));
    }
    let data = v
        .pointer("/responseData/imageData")
        .and_then(|x| x.as_str())
        .ok_or_else(|| "GetSourceScreenshot returned no imageData".to_string())?;
    base64_decode(strip_data_url_prefix(data))
}

fn restart_portal_service() -> Result<(), String> {
    let out = Command::new("systemctl")
        .args(["--user", "restart", "xdg-desktop-portal-hyprland.service"])
        .output()
        .map_err(|e| format!("systemctl restart portal: {e}"))?;
    if out.status.success() {
        std::thread::sleep(Duration::from_millis(600));
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Single portal-repair outcome captured *before* any obs-websocket connect:
/// `before` remains the stale snapshot that justified the restart even after
/// `after` is fresh, so `portal_restarted` is reported accurately.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortalRepair {
    pub before: PortalStatus,
    pub after: PortalStatus,
    pub restarted: bool,
    pub restart_error: Option<String>,
}

/// Pure seam around the restart attempt for unit tests.
pub fn repair_portal_with<R, A>(
    before: PortalStatus,
    restart_portal: bool,
    restart: R,
    after_status: A,
) -> PortalRepair
where
    R: FnOnce() -> Result<bool, String>,
    A: FnOnce() -> PortalStatus,
{
    let mut restarted = false;
    let mut restart_error = None;
    if restart_portal {
        match restart() {
            Ok(r) => restarted = r,
            Err(e) => restart_error = Some(e),
        }
    }
    PortalRepair {
        before,
        after: after_status(),
        restarted,
        restart_error,
    }
}

/// Run `ensure_portal_fresh()` once (before obs-websocket connect) while
/// capturing the pre-restart snapshot for the receipt.
pub fn repair_portal(restart_portal: bool) -> PortalRepair {
    repair_portal_with(
        portal_status(),
        restart_portal,
        ensure_portal_fresh,
        portal_status,
    )
}

/// Restart a stale portal, fit the capture source to the canvas and open the
/// input properties dialog when the capture source has no live stream (0x0).
pub fn repair_session_with(ws: &mut Ws, restart_portal: bool) -> Result<serde_json::Value, String> {
    let portal = repair_portal(restart_portal);
    repair_session_with_portal(ws, &portal)
}

/// Apply the repair against an already-captured [`PortalRepair`] (the caller
/// ran `repair_portal()` before connecting / evaluating offline state).
pub fn repair_session_with_portal(
    ws: &mut Ws,
    portal: &PortalRepair,
) -> Result<serde_json::Value, String> {
    let before = &portal.before;
    let after = &portal.after;
    let stale_before = before.stale();

    let video = obs_req(ws, "GetVideoSettings", serde_json::json!({}))?;
    if !obs_ok(&video) {
        return Err(format!(
            "GetVideoSettings failed: {}",
            obs_request_status(&video)
        ));
    }
    let base_width = video
        .pointer("/responseData/baseWidth")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let base_height = video
        .pointer("/responseData/baseHeight")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if base_width == 0 || base_height == 0 {
        return Err(format!(
            "GetVideoSettings returned invalid base canvas {base_width}x{base_height}"
        ));
    }

    let (input, resolved_from) = resolve_capture_input(ws, None)?;
    let current = current_program_scene(ws).unwrap_or_default();
    let item = find_capture_item(ws, &input, Some(&current))?
        .ok_or_else(|| format!("capture source {input:?} not found in any scene"))?;
    let source_width = item.width;
    let source_height = item.height;
    let source_is_empty = source_width <= 0.0 || source_height <= 0.0;

    let transform = serde_json::json!({
        "positionX": 0.0,
        "positionY": 0.0,
        "scaleX": 1.0,
        "scaleY": 1.0,
        "boundsType": "OBS_BOUNDS_SCALE_INNER",
        "boundsAlignment": 0,
        "boundsWidth": base_width as f64,
        "boundsHeight": base_height as f64,
    });
    let set = obs_req(
        ws,
        "SetSceneItemTransform",
        serde_json::json!({
            "sceneName": item.scene.as_str(),
            "sceneItemId": item.scene_item_id,
            "sceneItemTransform": transform,
        }),
    )?;
    let transform_ok = obs_ok(&set);

    let mut opened_properties = false;
    let mut props_error: Option<String> = None;
    if source_is_empty {
        match obs_req(
            ws,
            "OpenInputPropertiesDialog",
            serde_json::json!({"inputName": input.as_str()}),
        ) {
            Ok(v) => {
                if obs_ok(&v) {
                    opened_properties = true;
                } else {
                    props_error = Some(obs_request_status(&v).to_string());
                }
            }
            Err(e) => props_error = Some(e),
        }
    }
    // After the picker dialog opens (0x0 capture), bring the OBS window forward
    // so the owner sees it on top of whatever was focused.
    let mut window_address: Option<String> = None;
    let mut window_focused = false;
    if opened_properties {
        window_address = focus_obs_window();
        window_focused = window_address.is_some();
    }

    let mut receipt = serde_json::json!({
        "ok": transform_ok,
        "portal_stale_before": stale_before,
        "portal_stale_after": after.stale(),
        "portal_restarted": portal.restarted,
        "portal_pid_before": before.portal_pid,
        "pipewire_pid": before.pipewire_pid,
        "portal_pid_after": after.portal_pid,
        "base_width": base_width,
        "base_height": base_height,
        "capture_source": input,
        "resolved_from": resolved_from,
        "scene": item.scene,
        "scene_item_id": item.scene_item_id,
        "source_width": source_width,
        "source_height": source_height,
        "bounds_type": "OBS_BOUNDS_SCALE_INNER",
        "bounds_alignment": 0,
        "bounds_width": base_width,
        "bounds_height": base_height,
        "transform_ok": transform_ok,
        "opened_properties": opened_properties,
        "window_focused": window_focused,
        "window_address": window_address,
    });
    if let Some(e) = &portal.restart_error {
        receipt["portal_restart_error"] = serde_json::json!(e);
    }
    if let Some(e) = props_error {
        receipt["props_error"] = serde_json::json!(e);
    }
    if !transform_ok {
        receipt["request_status"] = obs_request_status(&set);
    }
    Ok(receipt)
}

pub fn repair_session(restart_portal: bool) -> Result<serde_json::Value, String> {
    // Portal freshness is handled once, before the WS connect, and the same
    // outcome is carried into the receipt (never double-checked after restart).
    let portal = repair_portal(restart_portal);
    let mut ws = match Ws::connect() {
        Ok(ws) => ws,
        Err(e) if is_transport_error(&e) || e.contains("obs-websocket connect failed") => {
            return Err(repair_offline_message(portal.restarted).to_string());
        }
        Err(e) => return Err(e),
    };
    repair_session_with_portal(&mut ws, &portal)
}

/// Omarchy bar-widget state value for a successful record transition.
pub fn rec_state_for_action(action: &str) -> Option<&'static str> {
    match action {
        "StartRecord" => Some("rec"),
        "StopRecord" => Some("idle"),
        _ => None,
    }
}

/// Write `<dir>/obs-rec.state` atomically-enough for the bar widget (`rec`/`idle`).
pub fn write_rec_state_in(dir: &Path, value: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join("obs-rec.state"), format!("{value}\n"));
}

/// Sync the Omarchy bar widget state file under the live state dir.
pub fn write_rec_state(value: &str) {
    write_rec_state_in(&state_dir(), value);
}

/// Sync `<dir>/obs-rec.state` from a record-transition result. This is the
/// single write point shared by every surface (obs-rec, obs-ws start/stop,
/// HUD `record`, MCP `obs_ctl record`). Only a successful `StartRecord` /
/// `StopRecord` changes the file; a failed request (or pause) leaves the
/// previous value untouched so a failed start can never flip the bar widget
/// to `rec`. Returns the value written, if any.
pub fn sync_rec_state_in(dir: &Path, action: &str, ok: bool) -> Option<&'static str> {
    if !ok {
        return None;
    }
    let value = rec_state_for_action(action)?;
    write_rec_state_in(dir, value);
    Some(value)
}

/// [`sync_rec_state_in`] against the live state dir.
pub fn sync_rec_state(action: &str, ok: bool) -> Option<&'static str> {
    sync_rec_state_in(&state_dir(), action, ok)
}

/* ---------------- recording auto-stop guard ---------------- */

/// Hard cap for `max_minutes` / `--max-minutes` (8 hours).
pub const AUTO_STOP_MAX_MINUTES: u64 = 480;

/// Parse an optional auto-stop duration in minutes from a JSON payload.
/// Absent, `null`, `""` or `0` mean disabled (`None`); accepts non-negative
/// integers or numeric strings; rejects negatives, fractions, booleans and
/// values above [`AUTO_STOP_MAX_MINUTES`] with a readable error.
pub fn parse_max_minutes(v: Option<&serde_json::Value>) -> Result<Option<u64>, String> {
    let raw = match v {
        None | Some(serde_json::Value::Null) => return Ok(None),
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| "max_minutes must be a non-negative integer".to_string())?,
        Some(serde_json::Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return Ok(None);
            }
            t.parse::<u64>()
                .map_err(|_| "max_minutes must be a non-negative integer".to_string())?
        }
        Some(_) => return Err("max_minutes must be a non-negative integer".into()),
    };
    if raw == 0 {
        return Ok(None);
    }
    if raw > AUTO_STOP_MAX_MINUTES {
        return Err(format!(
            "max_minutes {raw} exceeds the maximum of {AUTO_STOP_MAX_MINUTES} minutes (8 h)"
        ));
    }
    Ok(Some(raw))
}

/// Remaining whole seconds until `deadline` as of `now` (`None` when no
/// deadline is armed). Rounds up so a freshly armed 30-minute timer reads
/// 1800, and clamps to `Some(0)` at/after expiry.
pub fn remaining_auto_stop_s(deadline: Option<Instant>, now: Instant) -> Option<u64> {
    let deadline = deadline?;
    if now >= deadline {
        return Some(0);
    }
    let rem = deadline.duration_since(now);
    let secs = rem.as_secs() + u64::from(rem.subsec_nanos() > 0);
    Some(secs)
}

/// Pause is confirmed only once OBS reports the output active AND paused.
pub fn pause_verdict(active: bool, paused: bool) -> bool {
    active && paused
}

/// Poll a status source up to `max_tries` times (`step` apart) until
/// [`pause_verdict`] holds. Errors count as "not yet confirmed" and retry.
pub fn pause_confirmed<F>(mut status: F, max_tries: usize, step: Duration) -> bool
where
    F: FnMut() -> Result<(bool, bool), String>,
{
    for i in 0..max_tries {
        if let Ok((active, paused)) = status() {
            if pause_verdict(active, paused) {
                return true;
            }
        }
        if i + 1 < max_tries {
            std::thread::sleep(step);
        }
    }
    false
}

/// Parse `HH:MM:SS.mmm` (obs-websocket `outputTimecode`) into milliseconds.
fn parse_timecode_ms(tc: &str) -> Option<u64> {
    let parts: Vec<&str> = tc.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: u64 = parts[0].parse().ok()?;
    let m: u64 = parts[1].parse().ok()?;
    let s = parts[2].trim();
    let (sec_s, frac) = s.split_once('.').unwrap_or((s, ""));
    let sec: u64 = sec_s.parse().ok()?;
    let ms: u64 = if frac.is_empty() {
        0
    } else {
        let mut f: String = frac.chars().take(3).collect();
        while f.len() < 3 {
            f.push('0');
        }
        f.parse().ok()?
    };
    Some(h * 3_600_000 + m * 60_000 + sec * 1000 + ms)
}

fn qa_data(v: &serde_json::Value) -> &serde_json::Value {
    v.get("responseData").unwrap_or(v)
}

/// Post-stop Take-QA block from pre-stop `GetRecordStatus` + `GetStats`
/// replies (or their `responseData`) and the CPU package temperature. Fields
/// absent from a reply are carried as JSON null — never fabricated.
pub fn take_qa_from(
    record_status: &serde_json::Value,
    stats: &serde_json::Value,
    tctl_c: Option<f64>,
) -> serde_json::Value {
    let rec = qa_data(record_status);
    let st = qa_data(stats);
    let duration_ms = rec
        .get("outputDuration")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            rec.get("outputTimecode")
                .and_then(|v| v.as_str())
                .and_then(parse_timecode_ms)
        });
    let skipped = st.get("outputSkippedFrames").and_then(|v| v.as_u64());
    let total = st.get("outputTotalFrames").and_then(|v| v.as_u64());
    let render_lag_pct = match (
        st.get("renderSkippedFrames").and_then(|v| v.as_u64()),
        st.get("renderTotalFrames").and_then(|v| v.as_u64()),
    ) {
        (Some(sk), Some(tot)) if tot > 0 => {
            Some(((sk as f64 / tot as f64) * 10_000.0).round() / 100.0)
        }
        _ => None,
    };
    serde_json::json!({
        "duration_ms": duration_ms,
        "skipped_frames": skipped,
        "total_frames": total,
        "render_lag_pct": render_lag_pct,
        "tctl_c": tctl_c,
    })
}

/// One-line human summary of a Take-QA block (HUD banner + stop toasts).
pub fn qa_summary(qa: &serde_json::Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(ms) = qa.get("duration_ms").and_then(|v| v.as_u64()) {
        parts.push(format!("{:.1}s", ms as f64 / 1000.0));
    }
    if let (Some(sk), Some(tot)) = (
        qa.get("skipped_frames").and_then(|v| v.as_u64()),
        qa.get("total_frames").and_then(|v| v.as_u64()),
    ) {
        parts.push(format!("{sk}/{tot} frames skipped"));
    }
    if let Some(pct) = qa.get("render_lag_pct").and_then(|v| v.as_f64()) {
        parts.push(format!("{pct:.2}% render lag"));
    }
    if let Some(t) = qa.get("tctl_c").and_then(|v| v.as_f64()) {
        parts.push(format!("Tctl {t:.1}°C"));
    }
    parts.join(" · ")
}

pub fn record_action_with_force(
    ws: &mut Ws,
    mode: &str,
    force: bool,
) -> Result<serde_json::Value, String> {
    let mode = match mode.trim() {
        "" => "toggle",
        m => m,
    };
    if mode == "pause" {
        let r = obs_req(ws, "ToggleRecordPause", serde_json::json!({}))?;
        let ok = obs_ok(&r);
        if !ok {
            return Ok(serde_json::json!({
                "ok": false,
                "action": "pause",
                "requestType": "ToggleRecordPause",
                "requestStatus": obs_request_status(&r),
            }));
        }
        let confirmed = pause_confirmed(
            || {
                let st = obs_req(ws, "GetRecordStatus", serde_json::json!({}))?;
                let active = st
                    .pointer("/responseData/outputActive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let paused = st
                    .pointer("/responseData/outputPaused")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                Ok((active, paused))
            },
            8,
            Duration::from_millis(100),
        );
        if !confirmed {
            return Err(
                "OBS did not enter pause (pause may be unsupported by this output/profile)".into(),
            );
        }
        return Ok(serde_json::json!({
            "ok": true,
            "action": "pause",
            "requestType": "ToggleRecordPause",
            "requestStatus": obs_request_status(&r),
        }));
    }
    let ty = match mode {
        "start" => "StartRecord",
        "stop" => "StopRecord",
        "toggle" => {
            let st = obs_req(ws, "GetRecordStatus", serde_json::json!({}))?;
            let active = st
                .pointer("/responseData/outputActive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if active {
                "StopRecord"
            } else {
                "StartRecord"
            }
        }
        other => {
            return Err(format!(
                "unknown record mode {other:?} (expected start|stop|toggle|pause)"
            ));
        }
    };
    if ty == "StartRecord" {
        start_record_disk_guard(disk_free_gb(), force)?;
    }
    // Post-stop Take-QA: snapshot GetRecordStatus + GetStats + thermal right
    // before StopRecord so the receipt (and HUD/toast) carries the take's QA.
    let stop_qa = if ty == "StopRecord" {
        let rec_v = obs_req(ws, "GetRecordStatus", serde_json::json!({}))
            .unwrap_or(serde_json::Value::Null);
        let stats_v =
            obs_req(ws, "GetStats", serde_json::json!({})).unwrap_or(serde_json::Value::Null);
        Some(take_qa_from(&rec_v, &stats_v, tctl_c()))
    } else {
        None
    };
    let r = obs_req(ws, ty, serde_json::json!({}))?;
    let ok = obs_ok(&r);
    let output_path = r
        .pointer("/responseData/outputPath")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut out = serde_json::json!({
        "ok": ok,
        "action": ty,
        "requestType": ty,
        "outputPath": output_path,
        "requestStatus": obs_request_status(&r),
    });
    // Single obs-rec.state write point for every record surface; only a
    // successful StartRecord/StopRecord updates it (failed start = no write).
    sync_rec_state(ty, ok);
    if ok && ty == "StartRecord" {
        match reset_active_chapters() {
            Ok(p) => out["chapters_file"] = serde_json::json!(p.display().to_string()),
            Err(e) => out["chapters_error"] = serde_json::json!(e),
        }
    }
    if ok && ty == "StopRecord" {
        if let Some(q) = stop_qa {
            out["qa"] = q;
        }
        match finalize_active_chapters(output_path) {
            Ok(Some(p)) => out["chapters_file"] = serde_json::json!(p.display().to_string()),
            Ok(None) => {}
            Err(e) => out["chapters_error"] = serde_json::json!(e),
        }
    }
    Ok(out)
}

pub fn record_action_with(ws: &mut Ws, mode: &str) -> Result<serde_json::Value, String> {
    record_action_with_force(ws, mode, false)
}

pub fn record_action(mode: &str) -> Result<serde_json::Value, String> {
    let mut ws = Ws::connect()?;
    record_action_with(&mut ws, mode)
}

pub fn record_action_force(mode: &str, force: bool) -> Result<serde_json::Value, String> {
    let mut ws = Ws::connect()?;
    record_action_with_force(&mut ws, mode, force)
}

/* ---------------- stream / replay buffer (obs-websocket v5) ---------------- */

/// `obs-ws stream` action: `start|stop|toggle|state` (default `state`).
pub fn parse_stream_mode(mode: Option<&str>) -> Result<String, String> {
    let m = mode.map(str::trim).unwrap_or("").to_ascii_lowercase();
    let m = if m.is_empty() { "state".to_string() } else { m };
    match m.as_str() {
        "start" | "stop" | "toggle" | "state" => Ok(m),
        other => Err(format!(
            "unknown stream action {other:?} (use start|stop|toggle|state)"
        )),
    }
}

/// `obs-ws replay` action: `start|stop|toggle|save|state|last` (default `state`).
pub fn parse_replay_mode(mode: Option<&str>) -> Result<String, String> {
    let m = mode.map(str::trim).unwrap_or("").to_ascii_lowercase();
    let m = if m.is_empty() { "state".to_string() } else { m };
    match m.as_str() {
        "start" | "stop" | "toggle" | "save" | "state" | "last" => Ok(m),
        other => Err(format!(
            "unknown replay action {other:?} (use start|stop|toggle|save|state|last)"
        )),
    }
}

/// Project a `GetStreamStatus` reply to the documented 8-field state JSON.
pub fn stream_state_from_response(r: &serde_json::Value) -> Result<serde_json::Value, String> {
    if !obs_ok(r) {
        return Err(format!("GetStreamStatus failed: {}", obs_request_status(r)));
    }
    let rd = r
        .get("responseData")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let b = |k: &str| rd.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    let s = |k: &str| rd.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let n = |k: &str| rd.get(k).cloned().unwrap_or_else(|| serde_json::json!(0));
    Ok(serde_json::json!({
        "outputActive": b("outputActive"),
        "outputReconnecting": b("outputReconnecting"),
        "outputTimecode": s("outputTimecode"),
        "outputDuration": n("outputDuration"),
        "outputCongestion": n("outputCongestion"),
        "outputBytes": n("outputBytes"),
        "outputSkippedFrames": n("outputSkippedFrames"),
        "outputTotalFrames": n("outputTotalFrames"),
    }))
}

/// Short JSON receipt for `StartStream` / `StopStream` / `ToggleStream`.
pub fn stream_action_receipt(ty: &str, r: &serde_json::Value) -> serde_json::Value {
    let mut out = serde_json::json!({
        "ok": obs_ok(r),
        "action": ty,
        "requestType": ty,
        "requestStatus": obs_request_status(r),
    });
    if let Some(active) = r.pointer("/responseData/outputActive") {
        out["outputActive"] = active.clone();
    }
    out
}

/// Run a stream action (`start|stop|toggle|state`) against a live WS session.
pub fn stream_action_with(ws: &mut Ws, mode: &str) -> Result<serde_json::Value, String> {
    let m = parse_stream_mode(Some(mode))?;
    if m == "state" {
        let r = obs_req(ws, "GetStreamStatus", serde_json::json!({}))?;
        return stream_state_from_response(&r);
    }
    let ty = match m.as_str() {
        "start" => "StartStream",
        "stop" => "StopStream",
        _ => "ToggleStream",
    };
    let r = obs_req(ws, ty, serde_json::json!({}))?;
    Ok(stream_action_receipt(ty, &r))
}

/// Project a `GetReplayBufferStatus` reply to `{outputActive}`.
///
/// obs-websocket v5 has no `GetReplayBufferState` request (the server rejects it
/// with code 204 "Your request type is not valid.") and no `outputBytes` field on
/// this reply. `GetReplayBufferStatus` (v5.0.0) returns one field, `outputActive`.
pub fn replay_state_from_response(r: &serde_json::Value) -> Result<serde_json::Value, String> {
    if !obs_ok(r) {
        return Err(format!(
            "GetReplayBufferStatus failed: {}",
            obs_request_status(r)
        ));
    }
    let rd = r
        .get("responseData")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    Ok(serde_json::json!({
        "outputActive": rd.get("outputActive").and_then(|v| v.as_bool()).unwrap_or(false),
    }))
}

/// `savedReplayPath` from a `GetLastReplayBufferReplay` reply (`None` on failure).
pub fn last_replay_path_from_response(r: &serde_json::Value) -> Option<String> {
    if !obs_ok(r) {
        return None;
    }
    r.pointer("/responseData/savedReplayPath")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Short JSON receipt for `StartReplayBuffer` / `StopReplayBuffer` / `ToggleReplayBuffer`.
pub fn replay_action_receipt(ty: &str, r: &serde_json::Value) -> serde_json::Value {
    let mut out = serde_json::json!({
        "ok": obs_ok(r),
        "action": ty,
        "requestType": ty,
        "requestStatus": obs_request_status(r),
    });
    if let Some(active) = r.pointer("/responseData/outputActive") {
        out["outputActive"] = active.clone();
    }
    out
}

/// `SaveReplayBuffer` receipt: includes `saved_path` from a following
/// `GetLastReplayBufferReplay` reply when that request is available.
pub fn replay_save_receipt(
    save_r: &serde_json::Value,
    last_r: Option<&serde_json::Value>,
) -> serde_json::Value {
    let ok = obs_ok(save_r);
    let saved_path = if ok {
        last_r.and_then(last_replay_path_from_response)
    } else {
        None
    };
    serde_json::json!({
        "ok": ok,
        "action": "SaveReplayBuffer",
        "requestType": "SaveReplayBuffer",
        "saved_path": saved_path,
        "requestStatus": obs_request_status(save_r),
    })
}

/// `GetLastReplayBufferReplay` receipt: keeps the raw reply and lifts
/// `saved_path` to the top level.
pub fn replay_last_receipt(r: &serde_json::Value) -> serde_json::Value {
    let ok = obs_ok(r);
    let saved_path = last_replay_path_from_response(r);
    let mut out = r.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("ok".into(), serde_json::json!(ok));
        obj.insert("saved_path".into(), serde_json::json!(saved_path));
        obj.entry("requestType")
            .or_insert_with(|| serde_json::json!("GetLastReplayBufferReplay"));
    }
    out
}

/// Toast body for a saved replay: just the filename (never the full path), or
/// a short fallback when OBS has not reported a path yet.
pub fn replay_saved_toast_body(saved_path: Option<&str>) -> String {
    saved_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| "Replay buffer saved".to_string())
}

/// Fire-and-forget desktop toast for a saved replay (`notify-send`; a missing
/// binary is ignored). Body is filename only.
pub fn notify_replay_saved(saved_path: Option<&str>) {
    let body = replay_saved_toast_body(saved_path);
    let _ = Command::new("notify-send")
        .args(["-a", "OBS Studio Rust", "Replay saved", &body])
        .status();
}

/// Run a replay-buffer action (`start|stop|toggle|save|state|last`) on a live WS.
pub fn replay_action_with(ws: &mut Ws, mode: &str) -> Result<serde_json::Value, String> {
    let m = parse_replay_mode(Some(mode))?;
    match m.as_str() {
        "state" => {
            let r = obs_req(ws, "GetReplayBufferStatus", serde_json::json!({}))?;
            replay_state_from_response(&r)
        }
        "start" | "stop" | "toggle" => {
            let ty = match m.as_str() {
                "start" => "StartReplayBuffer",
                "stop" => "StopReplayBuffer",
                _ => "ToggleReplayBuffer",
            };
            let r = obs_req(ws, ty, serde_json::json!({}))?;
            Ok(replay_action_receipt(ty, &r))
        }
        "save" => {
            let save = obs_req(ws, "SaveReplayBuffer", serde_json::json!({}))?;
            let mut last = if obs_ok(&save) {
                obs_req(ws, "GetLastReplayBufferReplay", serde_json::json!({})).ok()
            } else {
                None
            };
            // SaveReplayBuffer finalizes asynchronously: give OBS a short window
            // to publish savedReplayPath (otherwise toast/receipt gets null).
            if obs_ok(&save)
                && last
                    .as_ref()
                    .and_then(last_replay_path_from_response)
                    .is_none()
            {
                for _ in 0..8 {
                    std::thread::sleep(Duration::from_millis(150));
                    if let Ok(r) = obs_req(ws, "GetLastReplayBufferReplay", serde_json::json!({})) {
                        if last_replay_path_from_response(&r).is_some() {
                            last = Some(r);
                            break;
                        }
                    }
                }
            }
            Ok(replay_save_receipt(&save, last.as_ref()))
        }
        _ => {
            let r = obs_req(ws, "GetLastReplayBufferReplay", serde_json::json!({}))?;
            Ok(replay_last_receipt(&r))
        }
    }
}

pub fn scene_action_with(ws: &mut Ws, scene: Option<&str>) -> Result<serde_json::Value, String> {
    match scene.map(str::trim).filter(|s| !s.is_empty()) {
        None => {
            let r = obs_req(ws, "GetSceneList", serde_json::json!({}))?;
            let ok = obs_ok(&r);
            let current = r
                .pointer("/responseData/currentProgramSceneName")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let scenes: Vec<String> = r
                .pointer("/responseData/scenes")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|s| {
                            s.get("sceneName")
                                .and_then(|n| n.as_str())
                                .map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(serde_json::json!({
                "ok": ok,
                "current_scene": current,
                "scenes": scenes,
                "requestStatus": obs_request_status(&r),
            }))
        }
        Some(name) => {
            let r = obs_req(
                ws,
                "SetCurrentProgramScene",
                serde_json::json!({"sceneName": name}),
            )?;
            let ok = obs_ok(&r);
            Ok(serde_json::json!({
                "ok": ok,
                "scene": name,
                "requestStatus": obs_request_status(&r),
            }))
        }
    }
}

pub fn scene_action(scene: Option<&str>) -> Result<serde_json::Value, String> {
    let mut ws = Ws::connect()?;
    scene_action_with(&mut ws, scene)
}

/* ---------------- privacy cover (panic scene + mute snapshot) ---------------- */

/// Scene created/switched to while the privacy cover is active (empty scene = black).
pub const COVER_SCENE: &str = "Cover";

/// `${state_dir}/cover.state.json`.
pub fn cover_state_path() -> PathBuf {
    state_dir().join("cover.state.json")
}

/// `obs-ws cover` action: `on|off|toggle|status` (default `status`).
pub fn parse_cover_mode(mode: Option<&str>) -> Result<String, String> {
    let m = mode.map(str::trim).unwrap_or("").to_ascii_lowercase();
    let m = if m.is_empty() {
        "status".to_string()
    } else {
        m
    };
    match m.as_str() {
        "on" | "off" | "toggle" | "status" => Ok(m),
        other => Err(format!(
            "unknown cover action {other:?} (use on|off|toggle|status)"
        )),
    }
}

/// Snapshot JSON for cover ON: current program scene + every audio input's
/// mute state. Contains no secrets (scene and input names only).
pub fn cover_snapshot(scene: &str, audio: &[serde_json::Value]) -> serde_json::Value {
    let inputs: Vec<serde_json::Value> = audio
        .iter()
        .filter_map(|a| {
            let name = a.get("name").and_then(|v| v.as_str()).map(str::trim)?;
            if name.is_empty() {
                return None;
            }
            let muted = a.get("muted").and_then(|v| v.as_bool()).unwrap_or(false);
            Some(serde_json::json!({"name": name, "muted": muted}))
        })
        .collect();
    serde_json::json!({
        "version": 1,
        "covered": true,
        "done": false,
        "cover_scene": COVER_SCENE,
        "saved_scene": scene.trim(),
        "audio": inputs,
    })
}

/// Read `cover.state.json` (`None` when missing or malformed).
pub fn read_cover_state_in(path: &Path) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<serde_json::Value>(&raw).ok()
}

pub fn read_cover_state() -> Option<serde_json::Value> {
    read_cover_state_in(&cover_state_path())
}

/// Write `cover.state.json`, creating the state dir when needed.
pub fn write_cover_state_in(path: &Path, state: &serde_json::Value) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let body =
        serde_json::to_string_pretty(state).map_err(|e| format!("encode cover state: {e}"))?;
    std::fs::write(path, format!("{body}\n")).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Status JSON derived from the cover state file: covered →
/// `{ok, covered:true, scene:"Cover", muted:[names]}`; otherwise `{ok, covered:false}`.
pub fn cover_status_from_state(state: Option<&serde_json::Value>) -> serde_json::Value {
    let covered = state
        .and_then(|v| v.get("covered"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !covered {
        return serde_json::json!({"ok": true, "covered": false});
    }
    let st = state.unwrap();
    let scene = st
        .get("cover_scene")
        .and_then(|v| v.as_str())
        .unwrap_or(COVER_SCENE);
    let muted: Vec<String> = st
        .get("audio")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|i| i.get("name").and_then(|n| n.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    serde_json::json!({"ok": true, "covered": true, "scene": scene, "muted": muted})
}

type CoverReq<'a> = &'a mut dyn FnMut(&str, serde_json::Value) -> Result<serde_json::Value, String>;

fn cover_scene_list(req: CoverReq) -> Result<(String, Vec<String>), String> {
    let r = req("GetSceneList", serde_json::json!({}))?;
    if !obs_ok(&r) {
        return Err(format!("GetSceneList failed: {}", obs_request_status(&r)));
    }
    let current = r
        .pointer("/responseData/currentProgramSceneName")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let scenes = r
        .pointer("/responseData/scenes")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    s.get("sceneName")
                        .and_then(|n| n.as_str())
                        .map(String::from)
                })
                .collect()
        })
        .unwrap_or_default();
    Ok((current, scenes))
}

fn cover_audio_snapshot(req: CoverReq) -> Result<Vec<serde_json::Value>, String> {
    let list = req("GetInputList", serde_json::json!({}))?;
    if !obs_ok(&list) {
        return Err(format!(
            "GetInputList failed: {}",
            obs_request_status(&list)
        ));
    }
    let mut out = Vec::new();
    for (name, _kind) in audio_inputs_from_list(&list) {
        let r = req("GetInputMute", serde_json::json!({"inputName": name}))?;
        let muted = muted_from_response(&r)?;
        out.push(serde_json::json!({"name": name, "muted": muted}));
    }
    Ok(out)
}

/// Optional `--pause`: pause an active recording, confirming `outputPaused`.
/// Returns `false` when nothing is recording.
fn cover_pause_recording(req: CoverReq) -> Result<bool, String> {
    let st = req("GetRecordStatus", serde_json::json!({}))?;
    if !obs_ok(&st) {
        return Err(format!(
            "GetRecordStatus failed: {}",
            obs_request_status(&st)
        ));
    }
    let active = st
        .pointer("/responseData/outputActive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let paused = st
        .pointer("/responseData/outputPaused")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !active {
        return Ok(false);
    }
    if paused {
        return Ok(true);
    }
    let r = req("ToggleRecordPause", serde_json::json!({}))?;
    if !obs_ok(&r) {
        return Err(format!(
            "ToggleRecordPause failed: {}",
            obs_request_status(&r)
        ));
    }
    for _ in 0..3 {
        let s = req("GetRecordStatus", serde_json::json!({}))?;
        if s.pointer("/responseData/outputPaused")
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    Ok(false)
}

fn cover_on(req: CoverReq, state_path: &Path, pause: bool) -> Result<serde_json::Value, String> {
    // Already covered: never overwrite the saved scene/mute snapshot with "Cover".
    if let Some(st) = read_cover_state_in(state_path) {
        if st.get("covered").and_then(|v| v.as_bool()) == Some(true) {
            let mut out = cover_status_from_state(Some(&st));
            if let Some(o) = out.as_object_mut() {
                o.insert("already_covered".into(), serde_json::json!(true));
                o.insert(
                    "state_file".into(),
                    serde_json::json!(state_path.display().to_string()),
                );
            }
            return Ok(out);
        }
    }
    let (current_scene, scenes) = cover_scene_list(&mut *req)?;
    if current_scene.is_empty() {
        return Err("no current program scene".into());
    }
    let audio = cover_audio_snapshot(&mut *req)?;
    let state = cover_snapshot(&current_scene, &audio);
    write_cover_state_in(state_path, &state)?;
    let mut created = false;
    if !scenes.iter().any(|s| s == COVER_SCENE) {
        let r = req("CreateScene", serde_json::json!({"sceneName": COVER_SCENE}))?;
        if !obs_ok(&r) {
            return Err(format!("CreateScene failed: {}", obs_request_status(&r)));
        }
        created = true;
    }
    let r = req(
        "SetCurrentProgramScene",
        serde_json::json!({"sceneName": COVER_SCENE}),
    )?;
    if !obs_ok(&r) {
        return Err(format!(
            "SetCurrentProgramScene failed: {}",
            obs_request_status(&r)
        ));
    }
    let mut muted = Vec::new();
    for a in &audio {
        let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let r = req(
            "SetInputMute",
            serde_json::json!({"inputName": name, "inputMuted": true}),
        )?;
        if !obs_ok(&r) {
            return Err(format!(
                "SetInputMute {name} failed: {} (state saved; run `obs-ws cover off` to restore)",
                obs_request_status(&r)
            ));
        }
        muted.push(name.to_string());
    }
    let mut paused = false;
    let mut pause_error: Option<String> = None;
    if pause {
        match cover_pause_recording(&mut *req) {
            Ok(p) => paused = p,
            Err(e) => pause_error = Some(e),
        }
    }
    let mut out = serde_json::json!({
        "ok": true,
        "covered": true,
        "scene": COVER_SCENE,
        "muted": muted,
        "saved_scene": current_scene,
        "created_scene": created,
        "paused": paused,
        "state_file": state_path.display().to_string(),
    });
    if let Some(e) = pause_error {
        out["pause_error"] = serde_json::json!(e);
    }
    Ok(out)
}

fn cover_off(req: CoverReq, state_path: &Path) -> Result<serde_json::Value, String> {
    let Some(state) = read_cover_state_in(state_path) else {
        return Ok(serde_json::json!({"ok": true, "covered": false, "noop": true}));
    };
    if state.get("covered").and_then(|v| v.as_bool()) != Some(true) {
        return Ok(serde_json::json!({"ok": true, "covered": false, "noop": true}));
    }
    let saved_scene = state
        .get("saved_scene")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let saved_audio: Vec<(String, bool)> = state
        .get("audio")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|i| {
                    let name = i.get("name").and_then(|n| n.as_str())?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    let muted = i.get("muted").and_then(|m| m.as_bool()).unwrap_or(false);
                    Some((name.to_string(), muted))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut restored_scene: Option<String> = None;
    if !saved_scene.is_empty() && saved_scene != COVER_SCENE {
        let r = req(
            "SetCurrentProgramScene",
            serde_json::json!({"sceneName": saved_scene}),
        )?;
        if !obs_ok(&r) {
            return Err(format!(
                "SetCurrentProgramScene {saved_scene} failed: {} (cover state kept; retry `obs-ws cover off`)",
                obs_request_status(&r)
            ));
        }
        restored_scene = Some(saved_scene);
    }
    let mut restored_audio = Vec::new();
    let mut warnings = Vec::new();
    for (name, muted) in &saved_audio {
        let r = req(
            "SetInputMute",
            serde_json::json!({"inputName": name, "inputMuted": muted}),
        )?;
        if obs_ok(&r) {
            restored_audio.push(serde_json::json!({"name": name, "muted": muted}));
        } else {
            warnings.push(format!("SetInputMute {name}: {}", obs_request_status(&r)));
        }
    }
    // Mark the snapshot done (covered:false, done:true) instead of deleting it.
    let mut done = state.clone();
    if let Some(o) = done.as_object_mut() {
        o.insert("covered".into(), serde_json::json!(false));
        o.insert("done".into(), serde_json::json!(true));
        o.insert("restored_scene".into(), serde_json::json!(restored_scene));
        o.insert("restored_audio".into(), serde_json::json!(restored_audio));
    }
    if let Err(e) = write_cover_state_in(state_path, &done) {
        warnings.push(e);
    }
    let mut out = serde_json::json!({
        "ok": true,
        "covered": false,
        "restored_scene": restored_scene,
        "restored_muted": restored_audio,
        "state_file": state_path.display().to_string(),
    });
    if !warnings.is_empty() {
        out["warnings"] = serde_json::json!(warnings);
    }
    Ok(out)
}

/// Core cover state machine with an injectable request function (unit-tested
/// with mocked obs-websocket replies).
pub fn cover_action_mock(
    mode: &str,
    pause: bool,
    state_path: &Path,
    req: CoverReq,
) -> Result<serde_json::Value, String> {
    let m = parse_cover_mode(Some(mode))?;
    let covered = read_cover_state_in(state_path)
        .and_then(|v| v.get("covered").and_then(|x| x.as_bool()))
        .unwrap_or(false);
    match m.as_str() {
        "status" => Ok(cover_status_from_state(
            read_cover_state_in(state_path).as_ref(),
        )),
        "on" => cover_on(req, state_path, pause),
        "off" => cover_off(req, state_path),
        "toggle" => {
            if covered {
                let mut out = cover_off(req, state_path)?;
                if let Some(o) = out.as_object_mut() {
                    o.insert("action".into(), serde_json::json!("off"));
                }
                Ok(out)
            } else {
                let mut out = cover_on(req, state_path, pause)?;
                if let Some(o) = out.as_object_mut() {
                    o.insert("action".into(), serde_json::json!("on"));
                }
                Ok(out)
            }
        }
        _ => unreachable!(),
    }
}

/// Run a cover action against a live obs-websocket session.
pub fn cover_action_with(
    ws: &mut Ws,
    mode: &str,
    pause: bool,
) -> Result<serde_json::Value, String> {
    cover_action_with_path(ws, mode, pause, &cover_state_path())
}

pub fn cover_action_with_path(
    ws: &mut Ws,
    mode: &str,
    pause: bool,
    state_path: &Path,
) -> Result<serde_json::Value, String> {
    let mut req = |ty: &str, data: serde_json::Value| obs_req(ws, ty, data);
    cover_action_mock(mode, pause, state_path, &mut req)
}

/* ---------------- scene item sources (per-scene visibility) ---------------- */

/// Parse a `GetSceneItemList` response into `[{id, name, enabled}]`
/// (`sceneItemId`, `sourceName`, `sceneItemEnabled`). Validates obs_ok: a
/// failed request is an error, never an empty list, and malformed items are
/// rejected instead of fabricated.
pub fn scene_sources_from_response(
    r: &serde_json::Value,
) -> Result<Vec<serde_json::Value>, String> {
    if !obs_ok(r) {
        return Err(format!(
            "GetSceneItemList failed: {}",
            obs_request_status(r)
        ));
    }
    let items = r
        .pointer("/responseData/sceneItems")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "GetSceneItemList response missing sceneItems".to_string())?;
    let mut out = Vec::with_capacity(items.len());
    for it in items {
        let id = it
            .get("sceneItemId")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| "scene item missing sceneItemId".to_string())?;
        let name = it
            .get("sourceName")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("scene item {id} missing sourceName"))?;
        let enabled = it
            .get("sceneItemEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        out.push(serde_json::json!({
            "id": id,
            "name": name,
            "enabled": enabled,
        }));
    }
    Ok(out)
}

/// List the items of `scene_name` via `GetSceneItemList`.
pub fn scene_sources(ws: &mut Ws, scene_name: &str) -> Result<Vec<serde_json::Value>, String> {
    let scene_name = scene_name.trim();
    if scene_name.is_empty() {
        return Err("scene_name must not be empty".into());
    }
    let r = obs_req(
        ws,
        "GetSceneItemList",
        serde_json::json!({"sceneName": scene_name}),
    )?;
    scene_sources_from_response(&r)
}

/// Show or hide a scene item in `scene_name` via `SetSceneItemEnabled`.
pub fn set_source_enabled(
    ws: &mut Ws,
    scene_name: &str,
    item_id: i64,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    let scene_name = scene_name.trim();
    if scene_name.is_empty() {
        return Err("scene_name must not be empty".into());
    }
    if item_id < 0 {
        return Err(format!("invalid scene item id {item_id}"));
    }
    let r = obs_req(
        ws,
        "SetSceneItemEnabled",
        serde_json::json!({
            "sceneName": scene_name,
            "sceneItemId": item_id,
            "sceneItemEnabled": enabled,
        }),
    )?;
    let ok = obs_ok(&r);
    Ok(serde_json::json!({
        "ok": ok,
        "action": "SetSceneItemEnabled",
        "scene": scene_name,
        "item_id": item_id,
        "enabled": enabled,
        "requestStatus": obs_request_status(&r),
    }))
}

/// Current program scene name from `GetSceneList`.
pub fn current_scene_name(ws: &mut Ws) -> Result<String, String> {
    let r = obs_req(ws, "GetSceneList", serde_json::json!({}))?;
    if !obs_ok(&r) {
        return Err(format!("GetSceneList failed: {}", obs_request_status(&r)));
    }
    let name = r
        .pointer("/responseData/currentProgramSceneName")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if name.is_empty() {
        return Err("no current program scene".into());
    }
    Ok(name)
}

/// Find a scene item in a [`scene_sources`] list by id -> `(name, enabled)`.
pub fn find_scene_source(items: &[serde_json::Value], item_id: i64) -> Option<(String, bool)> {
    for it in items {
        if it.get("id").and_then(|v| v.as_i64()) == Some(item_id) {
            let name = it
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let enabled = it.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
            return Some((name, enabled));
        }
    }
    None
}

/* ---------------- recording chapter sidecar ---------------- */

/// `${XDG_STATE_HOME:-$HOME/.local/state}/obs-rust-omarchy/active-chapters.json`.
pub fn chapters_sidecar_path() -> PathBuf {
    state_dir().join("active-chapters.json")
}

/// `<parent>/<stem>.chapters.json` next to a recording.
pub fn chapters_file_for(recording: &Path) -> PathBuf {
    let stem = recording
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("recording");
    let name = format!("{stem}.chapters.json");
    match recording.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

fn write_chapters_file(path: &Path, entries: &[serde_json::Value]) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let body = serde_json::to_string_pretty(&serde_json::Value::Array(entries.to_vec()))
        .map_err(|e| format!("encode chapters: {e}"))?;
    std::fs::write(path, format!("{body}\n")).map_err(|e| format!("write {}: {e}", path.display()))
}

fn read_chapter_entries(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

/// Reset `active-chapters.json` to an empty list (called on record start).
pub fn reset_active_chapters() -> Result<PathBuf, String> {
    let path = chapters_sidecar_path();
    write_chapters_file(&path, &[])?;
    Ok(path)
}

/// Append `{ts_ms, label}` to `active-chapters.json`.
pub fn append_active_chapter(ts_ms: u64, label: &str) -> Result<PathBuf, String> {
    let path = chapters_sidecar_path();
    let mut entries = read_chapter_entries(&path);
    entries.push(serde_json::json!({"ts_ms": ts_ms, "label": label}));
    write_chapters_file(&path, &entries)?;
    Ok(path)
}

/// Move the active chapter sidecar next to the finished recording as
/// `<recording_stem>.chapters.json`; returns the destination when chapters exist.
pub fn finalize_active_chapters(output_path: &str) -> Result<Option<PathBuf>, String> {
    let active = chapters_sidecar_path();
    if !active.is_file() {
        return Ok(None);
    }
    let entries = read_chapter_entries(&active);
    let out = output_path.trim();
    if out.is_empty() || entries.is_empty() {
        let _ = std::fs::remove_file(&active);
        return Ok(None);
    }
    let dest = chapters_file_for(Path::new(out));
    write_chapters_file(&dest, &entries)?;
    let _ = std::fs::remove_file(&active);
    Ok(Some(dest))
}

/// Read `<parent>/<stem>.chapters.json` as `(ts_ms, label)` pairs (None when absent).
pub fn load_chapters_sidecar(recording: &Path) -> Option<Vec<(u64, String)>> {
    let raw = std::fs::read_to_string(chapters_file_for(recording)).ok()?;
    let arr = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
    let arr = arr.as_array()?;
    Some(
        arr.iter()
            .filter_map(|e| {
                let ts = e
                    .get("ts_ms")
                    .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))?;
                let label = e
                    .get("label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                Some((ts, label))
            })
            .collect(),
    )
}

pub fn chapter_action_with(ws: &mut Ws, label: &str) -> Result<serde_json::Value, String> {
    let label = label.trim();
    if label.is_empty() {
        return Err("chapter label must not be empty".into());
    }
    let r = obs_req(
        ws,
        "CreateRecordChapter",
        serde_json::json!({"chapterName": label}),
    )?;
    let ok = obs_ok(&r);
    let mut out = serde_json::json!({
        "ok": ok,
        "chapter": label,
        "requestStatus": obs_request_status(&r),
    });
    if ok {
        if let Ok(st) = obs_req(ws, "GetRecordStatus", serde_json::json!({})) {
            let active = st
                .pointer("/responseData/outputActive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if active {
                let ts_ms = st
                    .pointer("/responseData/outputDuration")
                    .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)))
                    .unwrap_or(0);
                out["ts_ms"] = serde_json::json!(ts_ms);
                match append_active_chapter(ts_ms, label) {
                    Ok(p) => out["chapters_file"] = serde_json::json!(p.display().to_string()),
                    Err(e) => out["chapters_error"] = serde_json::json!(e),
                }
            }
        }
    }
    Ok(out)
}

pub fn chapter_action(label: &str) -> Result<serde_json::Value, String> {
    let mut ws = Ws::connect()?;
    chapter_action_with(&mut ws, label)
}

pub fn open_capture_properties(arg: Option<&str>) -> Result<serde_json::Value, String> {
    let mut ws = Ws::connect()?;
    let (name, resolved_from) = resolve_capture_input(&mut ws, arg)?;
    let r = obs_req(
        &mut ws,
        "OpenInputPropertiesDialog",
        serde_json::json!({"inputName": name.as_str()}),
    )?;
    let ok = obs_ok(&r);
    Ok(serde_json::json!({
        "ok": ok,
        "input": name,
        "resolved_from": resolved_from,
        "requestStatus": obs_request_status(&r),
    }))
}

/// Snapshot shape returned when obs-websocket is unreachable.
pub fn state_snapshot_offline(portal_stale: bool, tctl_c: Option<f64>) -> serde_json::Value {
    serde_json::json!({
        "reachable": false,
        "ws_address": obs_ws_addr(),
        "portal_stale": portal_stale,
        "tctl_c": tctl_c,
        "font_scale": obs_font_scale(),
        "record": {},
        "stream": {},
        "replay": {},
        "stats": {},
        "current_scene": "",
        "scenes": [],
        "capture": {
            "name": config_get("capture_source").unwrap_or_default(),
            "width": 0.0,
            "height": 0.0,
        },
    })
}

/// Attach the exact telemetry set the HUD `get_state` exposes (`audio`,
/// `disk_free_gb`, `disk_low`, `profile`, `encoder`, `whisper_ready`) so CLI
/// and MCP status snapshots match the HUD 1:1.
pub fn attach_status_telemetry(
    mut snapshot: serde_json::Value,
    audio: Vec<serde_json::Value>,
    disk_free_gb: Option<f64>,
    profile: &str,
    encoder: &str,
    whisper_ready: bool,
) -> serde_json::Value {
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert("audio".into(), serde_json::json!(audio));
        obj.insert("disk_free_gb".into(), serde_json::json!(disk_free_gb));
        obj.insert("disk_low".into(), serde_json::json!(disk_low(disk_free_gb)));
        obj.insert("profile".into(), serde_json::json!(profile));
        obj.insert("encoder".into(), serde_json::json!(encoder));
        obj.insert("whisper_ready".into(), serde_json::json!(whisper_ready));
    }
    snapshot
}

/// Full `/api/state` snapshot using caller-supplied cached environment values.
/// Returns `Err` on obs-websocket transport errors so keep-alive servers can
/// reconnect instead of silently caching an empty snapshot.
pub fn state_snapshot_with_env(
    ws: &mut Ws,
    portal_stale: bool,
    tctl_c: Option<f64>,
) -> Result<serde_json::Value, String> {
    let rec = obs_req(ws, "GetRecordStatus", serde_json::json!({}))?;
    let record = rec
        .get("responseData")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    let stream_v = obs_req(ws, "GetStreamStatus", serde_json::json!({}))?;
    let stream = if obs_ok(&stream_v) {
        stream_v
            .get("responseData")
            .cloned()
            .unwrap_or(serde_json::json!({}))
    } else {
        serde_json::json!({})
    };
    let replay_v = obs_req(ws, "GetReplayBufferStatus", serde_json::json!({}))?;
    let replay = if obs_ok(&replay_v) {
        replay_v
            .get("responseData")
            .cloned()
            .unwrap_or(serde_json::json!({}))
    } else {
        serde_json::json!({})
    };
    let stats_v = obs_req(ws, "GetStats", serde_json::json!({}))?;
    let stats = stats_v
        .get("responseData")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    let scenes_v = obs_req(ws, "GetSceneList", serde_json::json!({}))?;
    let mut scenes: Vec<String> = Vec::new();
    let mut current_scene = String::new();
    if let Some(rd) = scenes_v.get("responseData") {
        current_scene = rd
            .get("currentProgramSceneName")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        scenes = rd
            .get("scenes")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| {
                        s.get("sceneName")
                            .and_then(|n| n.as_str())
                            .map(String::from)
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
    let mut capture = serde_json::json!({
        "name": config_get("capture_source").unwrap_or_default(),
        "width": 0.0,
        "height": 0.0,
    });
    match resolve_capture_input(ws, None) {
        Ok((name, _)) => {
            let mut cap = serde_json::json!({"name": name, "width": 0.0, "height": 0.0});
            match find_capture_item(ws, &name, Some(&current_scene)) {
                Ok(Some(item)) => {
                    cap = serde_json::json!({
                        "name": name,
                        "width": item.width,
                        "height": item.height,
                        "scene": item.scene,
                        "scene_item_id": item.scene_item_id,
                    });
                }
                Ok(None) => {}
                Err(e) if is_transport_error(&e) => return Err(e),
                Err(_) => {}
            }
            capture = cap;
        }
        Err(e) if is_transport_error(&e) => return Err(e),
        Err(_) => {}
    }
    Ok(serde_json::json!({
        "reachable": true,
        "ws_address": obs_ws_addr(),
        "portal_stale": portal_stale,
        "tctl_c": tctl_c,
        "font_scale": obs_font_scale(),
        "record": record,
        "stream": stream,
        "replay": replay,
        "stats": stats,
        "current_scene": current_scene,
        "scenes": scenes,
        "capture": capture,
    }))
}

pub fn state_snapshot_with(ws: &mut Ws) -> Result<serde_json::Value, String> {
    let portal = portal_status();
    state_snapshot_with_env(ws, portal.stale(), tctl_c())
}

/// Complete status snapshot (HUD `get_state` 1:1 telemetry) for CLI/MCP.
pub fn state_snapshot_status_with(ws: &mut Ws) -> Result<serde_json::Value, String> {
    let portal = portal_status();
    let snapshot = state_snapshot_with_env(ws, portal.stale(), tctl_c())?;
    let audio = match audio_inputs(ws) {
        Ok(a) => a,
        Err(e) if is_transport_error(&e) => return Err(e),
        Err(_) => Vec::new(),
    };
    let disk = disk_free_gb();
    let (profile, encoder) = profile_encoder_telemetry();
    Ok(attach_status_telemetry(
        snapshot,
        audio,
        disk,
        &profile,
        &encoder,
        whisper_ready(),
    ))
}

/// Offline counterpart of [`state_snapshot_status_with`] with the same schema.
pub fn state_snapshot_status_offline() -> serde_json::Value {
    let portal = portal_status();
    let disk = disk_free_gb();
    let (profile, encoder) = profile_encoder_telemetry();
    attach_status_telemetry(
        state_snapshot_offline(portal.stale(), tctl_c()),
        Vec::new(),
        disk,
        &profile,
        &encoder,
        whisper_ready(),
    )
}

pub fn state_snapshot() -> serde_json::Value {
    match Ws::connect().and_then(|mut ws| state_snapshot_with(&mut ws)) {
        Ok(v) => v,
        Err(_) => {
            let portal = portal_status();
            state_snapshot_offline(portal.stale(), tctl_c())
        }
    }
}

/// Heuristic: does an error string look like a broken obs-websocket connection?
pub fn is_transport_error(e: &str) -> bool {
    [
        "ws read",
        "ws closed",
        "ws close frame",
        "Broken pipe",
        "Connection reset",
        "os error",
        "handshake",
        "identify failed",
    ]
    .iter()
    .any(|m| e.contains(m))
}

/* ---------------- window control actions (hyprctl in-process) ---------------- */

fn mon_name(m: &serde_json::Value) -> &str {
    m.get("name").and_then(|v| v.as_str()).unwrap_or("")
}

fn mon_id(m: &serde_json::Value) -> i64 {
    m.get("id").and_then(|v| v.as_i64()).unwrap_or(-1)
}

fn sorted_monitors(mut mons: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
    mons.sort_by_key(|m| {
        (
            m.get("x").and_then(|x| x.as_i64()).unwrap_or(0),
            m.get("y").and_then(|x| x.as_i64()).unwrap_or(0),
            mon_id(m),
        )
    });
    mons
}

pub fn window_open() -> Result<serde_json::Value, String> {
    hypr_env();
    if let Some(addr) = obs_window_address() {
        let r = hypr_dispatch(&format!("hl.dsp.focus({{ window = \"address:{addr}\" }})"));
        return Ok(serde_json::json!({
            "ok": true,
            "action": "open",
            "focused": addr,
            "detail": format!("obs-open: focused {addr}"),
            "hypr": r.trim(),
        }));
    }
    let unit = launch_obs()?;
    Ok(serde_json::json!({
        "ok": true,
        "action": "open",
        "launched": unit,
        "detail": format!("obs-open: launched ({unit})"),
    }))
}

pub fn window_close() -> Result<serde_json::Value, String> {
    hypr_env();
    match request_obs_close() {
        Some(a) => Ok(serde_json::json!({
            "ok": true,
            "action": "close",
            "detail": format!("obs-close: closed {a}"),
        })),
        None => Ok(serde_json::json!({
            "ok": true,
            "action": "close",
            "detail": "obs-close: OBS not running",
        })),
    }
}

pub fn window_move() -> Result<serde_json::Value, String> {
    hypr_env();
    let obs = obs_window().ok_or_else(|| "OBS not running".to_string())?;
    let addr = obs
        .get("address")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let cur_mon = obs.get("monitor").and_then(|v| v.as_i64()).unwrap_or(-1);
    let left = config_get("left_monitor");
    let right = config_get("right_monitor");
    let dock_ws = config_get("dock_workspace");
    let mons = hypr_json(&["-j", "monitors"])
        .as_array()
        .cloned()
        .unwrap_or_default();
    let ordered = match (left.as_deref(), right.as_deref()) {
        (Some(l), Some(r)) => {
            let (l, r) = (l.trim(), r.trim());
            if !l.is_empty() && l != r && !r.is_empty() {
                let lm = mons.iter().find(|m| mon_name(m) == l).cloned();
                let rm = mons.iter().find(|m| mon_name(m) == r).cloned();
                match (lm, rm) {
                    (Some(lm), Some(rm)) => vec![lm, rm],
                    _ => sorted_monitors(mons),
                }
            } else {
                sorted_monitors(mons)
            }
        }
        _ => sorted_monitors(mons),
    };
    if ordered.len() < 2 {
        return Err(format!(
            "need at least 2 monitors (found {})",
            ordered.len()
        ));
    }
    let idx = ordered
        .iter()
        .position(|m| mon_id(m) == cur_mon)
        .unwrap_or(0);
    let target = &ordered[(idx + 1) % ordered.len()];
    let target_id = mon_id(target);
    let target_name = mon_name(target).to_string();
    let dock = left
        .clone()
        .unwrap_or_else(|| mon_name(&ordered[0]).to_string());
    let ws = match (target_name == dock, dock_ws.as_deref()) {
        (true, Some(dw)) => dw.to_string(),
        _ => target
            .pointer("/activeWorkspace/id")
            .and_then(|v| v.as_i64())
            .map(|i| i.to_string())
            .unwrap_or_else(|| "1".to_string()),
    };
    let mut tw = target
        .get("width")
        .and_then(|v| v.as_f64())
        .unwrap_or(1920.0);
    let mut th = target
        .get("height")
        .and_then(|v| v.as_f64())
        .unwrap_or(1080.0);
    if target
        .get("transform")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        % 2
        != 0
    {
        std::mem::swap(&mut tw, &mut th);
    }
    let size = obs
        .get("size")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let w = size.first().and_then(|v| v.as_f64()).unwrap_or(tw * 0.5);
    let h = size.get(1).and_then(|v| v.as_f64()).unwrap_or(th * 0.5);
    let tx = (target.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) + ((tw - w) / 2.0).max(0.0))
        as i64;
    let ty = (target.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) + ((th - h) / 2.0).max(0.0))
        as i64;

    hypr_dispatch(&format!(
        "hl.dsp.window.move({{ workspace = \"{ws}\", follow = false, window = \"address:{addr}\" }})"
    ));
    std::thread::sleep(Duration::from_millis(250));
    hypr_dispatch(&format!(
        "hl.dsp.window.move({{ x = {tx}, y = {ty}, window = \"address:{addr}\" }})"
    ));
    hypr_dispatch(&format!("hl.dsp.focus({{ window = \"address:{addr}\" }})"));
    Ok(serde_json::json!({
        "ok": true,
        "action": "move",
        "from_monitor": cur_mon,
        "monitor_id": target_id,
        "monitor": target_name,
        "workspace": ws,
        "x": tx,
        "y": ty,
        "detail": format!("moved to {target_name} (ws {ws}) at {tx},{ty}"),
    }))
}

pub fn monitor_logical_size(monitor: &serde_json::Value) -> (u32, u32) {
    let mut w = monitor
        .get("width")
        .and_then(|v| v.as_u64())
        .unwrap_or(1920) as u32;
    let mut h = monitor
        .get("height")
        .and_then(|v| v.as_u64())
        .unwrap_or(1080) as u32;
    if monitor
        .get("transform")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        % 2
        != 0
    {
        std::mem::swap(&mut w, &mut h);
    }
    (w.max(1), h.max(1))
}

pub fn centered_pos(mon_x: i64, mon_y: i64, mon_w: u32, mon_h: u32, w: u32, h: u32) -> (i64, i64) {
    let x = mon_x + (i64::from(mon_w) - i64::from(w)).max(0) / 2;
    let y = mon_y + (i64::from(mon_h) - i64::from(h)).max(0) / 2;
    (x, y)
}

pub fn size_preset_dims(
    preset: &str,
    mon_w: u32,
    mon_h: u32,
    cur_w: u32,
    cur_h: u32,
) -> Result<(String, u32, u32), String> {
    let mw = f64::from(mon_w);
    let mh = f64::from(mon_h);
    let min_w = 320.0_f64.min(mw);
    let min_h = 200.0_f64.min(mh);
    let clamp = |w: f64, h: f64| -> (u32, u32) {
        let w = w.round().clamp(min_w, mw) as u32;
        let h = h.round().clamp(min_h, mh) as u32;
        (w, h)
    };
    match preset.trim().to_lowercase().as_str() {
        "small" => {
            let (w, h) = clamp(0.45 * mw, 0.42 * mh);
            Ok(("small".into(), w, h))
        }
        "medium" => {
            let (w, h) = clamp(0.65 * mw, 0.60 * mh);
            Ok(("medium".into(), w, h))
        }
        "large" => {
            let (w, h) = clamp(0.88 * mw, 0.82 * mh);
            Ok(("large".into(), w, h))
        }
        "full" => {
            let (fw, fh) = clamp(0.96 * mw, 0.90 * mh);
            let at_full =
                i64::from(cur_w) >= i64::from(fw) - 4 && i64::from(cur_h) >= i64::from(fh) - 4;
            if at_full {
                let (w, h) = clamp(0.65 * mw, 0.60 * mh);
                Ok(("medium".into(), w, h))
            } else {
                Ok(("full".into(), fw, fh))
            }
        }
        "+" | "plus" | "grow" => {
            let (w, h) = clamp(f64::from(cur_w) * 1.12, f64::from(cur_h) * 1.12);
            Ok(("+".into(), w, h))
        }
        "-" | "minus" | "shrink" => {
            let (w, h) = clamp(f64::from(cur_w) * 0.88, f64::from(cur_h) * 0.88);
            Ok(("-".into(), w, h))
        }
        other => Err(format!(
            "unknown size preset {other:?} (expected small|medium|large|full|+|-); see --help"
        )),
    }
}

pub fn resize_obs_window(preset: &str, dry: bool) -> Result<serde_json::Value, String> {
    hypr_env();
    let obs = obs_window().ok_or_else(|| "OBS not running".to_string())?;
    let addr = obs
        .get("address")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let wanted_mon = obs.get("monitor").and_then(|v| v.as_i64()).unwrap_or(-1);
    let mons = hypr_json(&["-j", "monitors"])
        .as_array()
        .cloned()
        .unwrap_or_default();
    let monitor = mons
        .iter()
        .find(|m| mon_id(m) == wanted_mon)
        .ok_or_else(|| format!("monitor {wanted_mon} not found in hyprctl monitors"))?;
    let (mw, mh) = monitor_logical_size(monitor);
    let mname = mon_name(monitor).to_string();
    let mx = monitor.get("x").and_then(|v| v.as_i64()).unwrap_or(0);
    let my = monitor.get("y").and_then(|v| v.as_i64()).unwrap_or(0);
    let csize = obs
        .get("size")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let cw = csize
        .first()
        .and_then(|v| v.as_u64())
        .unwrap_or(u64::from(mw / 2)) as u32;
    let ch = csize
        .get(1)
        .and_then(|v| v.as_u64())
        .unwrap_or(u64::from(mh / 2)) as u32;
    let (label, w, h) = size_preset_dims(preset, mw, mh, cw, ch)?;
    let (x, y) = centered_pos(mx, my, mw, mh, w, h);
    if !dry {
        hypr_dispatch(&format!(
            "hl.dsp.window.resize({{ x = {w}, y = {h}, relative = false, window = \"address:{addr}\" }})"
        ));
        std::thread::sleep(Duration::from_millis(120));
        hypr_dispatch(&format!(
            "hl.dsp.window.move({{ x = {x}, y = {y}, window = \"address:{addr}\" }})"
        ));
    }
    Ok(serde_json::json!({
        "preset": label,
        "width": w,
        "height": h,
        "x": x,
        "y": y,
        "monitor": mname,
    }))
}

/* ---------------- OBS UI font scale (live theme override + restart fallback) ---------------- */

const ZOOM_THEME_VAR_PREFIX: &str = "--font_base_value:";
const ZOOM_DEFAULT_THEME_FILE: &str = "CyanHUD.ovt";

/// Theme id `com.obsproject.Yami.CyanHUD` → `CyanHUD.ovt` (base id
/// `com.obsproject.Yami` → `Yami.ovt`). Path separators are rejected.
fn zoom_theme_filename_from_id(theme_id: &str) -> Option<String> {
    let id = theme_id.trim();
    if id.is_empty() {
        return None;
    }
    let variant = id.rsplit('.').next().unwrap_or(id).trim();
    if variant.is_empty()
        || variant.contains('/')
        || variant.contains('\\')
        || variant == "."
        || variant == ".."
    {
        return None;
    }
    Some(format!("{variant}.ovt"))
}

/// Active theme file under `<config>/themes/`, derived from `user.ini`
/// `[Appearance] Theme`; falls back to `CyanHUD.ovt` when unset/invalid.
fn zoom_active_theme_path(config_dir: &Path, ini_text: &str) -> PathBuf {
    let name = ini_get(ini_text, "Appearance", "Theme")
        .and_then(|id| zoom_theme_filename_from_id(&id))
        .unwrap_or_else(|| ZOOM_DEFAULT_THEME_FILE.to_string());
    config_dir.join("themes").join(name)
}

/// Net `{` minus `}` count for one line, ignoring CSS comments and strings.
fn zoom_brace_delta(line: &str, in_comment: &mut bool) -> i32 {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut delta = 0i32;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        if *in_comment {
            if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                *in_comment = true;
                i += 2;
            }
            b'\'' | b'"' => {
                quote = Some(bytes[i]);
                i += 1;
            }
            b'{' => {
                delta += 1;
                i += 1;
            }
            b'}' => {
                delta -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    delta
}

/// Inclusive line range `(header, closing_brace)` of the `@OBSThemeVars` block.
fn zoom_theme_vars_bounds(lines: &[String]) -> Option<(usize, usize)> {
    let start = lines
        .iter()
        .position(|l| l.trim_start().starts_with("@OBSThemeVars"))?;
    let mut depth = 0i32;
    let mut opened = false;
    let mut in_comment = false;
    for (i, line) in lines.iter().enumerate().skip(start) {
        depth += zoom_brace_delta(line, &mut in_comment);
        if depth > 0 {
            opened = true;
        }
        if opened && depth <= 0 {
            return Some((start, i));
        }
    }
    None
}

fn zoom_parse_override_value(line: &str) -> Option<i64> {
    let rest = line.trim().strip_prefix(ZOOM_THEME_VAR_PREFIX)?;
    let rest = rest.trim();
    let rest = rest.strip_suffix(';').unwrap_or(rest).trim();
    rest.parse::<i64>().ok()
}

/// `--font_base_value` override inside `@OBSThemeVars` (outside ignored).
fn zoom_theme_override_in(text: &str) -> Option<i64> {
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let (start, end) = zoom_theme_vars_bounds(&lines)?;
    lines[start + 1..end]
        .iter()
        .find_map(|l| zoom_parse_override_value(l))
}

/// Return `text` with `--font_base_value: v;` inside `@OBSThemeVars`.
/// Replaces any existing override in place (never duplicates it); when absent
/// inserts it just before the block's closing brace. Other sections are left
/// untouched and the trailing newline is preserved. `None` when the theme has
/// no `@OBSThemeVars` block.
fn zoom_set_theme_override(text: &str, v: i64) -> Option<String> {
    let trailing_nl = text.is_empty() || text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let (start, end) = zoom_theme_vars_bounds(&lines)?;
    let entry = format!("{ZOOM_THEME_VAR_PREFIX} {v};");
    let existing: Vec<usize> = (start + 1..end)
        .filter(|&i| lines[i].trim_start().starts_with(ZOOM_THEME_VAR_PREFIX))
        .collect();
    if let Some(&first) = existing.first() {
        let indent: String = lines[first]
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        lines[first] = format!("{indent}{entry}");
        for &i in existing.iter().skip(1).rev() {
            lines.remove(i);
        }
    } else {
        let indent = lines[start + 1..end]
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(|l| {
                l.chars()
                    .take_while(|c| c.is_whitespace())
                    .collect::<String>()
            })
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "    ".to_string());
        lines.insert(end, format!("{indent}{entry}"));
    }
    let mut out = lines.join("\n");
    if trailing_nl {
        out.push('\n');
    }
    Some(out)
}

/// Write the override in place (same inode, so OBS's QFileSystemWatcher keeps
/// watching the path). `Ok(false)` = already that value, nothing written.
fn zoom_apply_theme_scale(path: &Path, v: i64) -> Result<bool, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if zoom_theme_override_in(&text) == Some(v) {
        return Ok(false);
    }
    let out = zoom_set_theme_override(&text, v)
        .ok_or_else(|| format!("{} has no @OBSThemeVars block", path.display()))?;
    std::fs::write(path, out).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(true)
}

fn zoom_auto_reload_enabled(ini_text: &str) -> bool {
    ini_get(ini_text, "Appearance", "AutoReload")
        .map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Effective live value: theme `--font_base_value` override, else user.ini
/// `[Appearance] FontScale`, else default 10.
fn effective_font_scale_in(config_dir: &Path) -> i64 {
    let ini = config_dir.join("user.ini");
    let ini_text = std::fs::read_to_string(&ini).unwrap_or_default();
    let theme = zoom_active_theme_path(config_dir, &ini_text);
    if let Ok(theme_text) = std::fs::read_to_string(&theme) {
        if let Some(v) = zoom_theme_override_in(&theme_text) {
            return v;
        }
    }
    font_scale_in(&ini_text).unwrap_or(10)
}

fn font_section_bounds(lines: &[String]) -> Option<(usize, usize)> {
    let mut start: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if !t.starts_with('[') {
            continue;
        }
        if let Some(s) = start {
            return Some((s, i));
        }
        if t == "[Appearance]" {
            start = Some(i);
        }
    }
    start.map(|s| (s, lines.len()))
}

fn font_scale_in(text: &str) -> Option<i64> {
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let (start, end) = font_section_bounds(&lines)?;
    lines[start + 1..end].iter().find_map(|l| {
        l.trim()
            .strip_prefix("FontScale=")
            .and_then(|v| v.trim().parse::<i64>().ok())
    })
}

fn font_scale_text(text: &str, v: i64) -> String {
    let trailing_nl = text.is_empty() || text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    match font_section_bounds(&lines) {
        Some((start, end)) => {
            let at = (start + 1..end).find(|&i| lines[i].trim_start().starts_with("FontScale="));
            match at {
                Some(i) => {
                    let indent: String =
                        lines[i].chars().take_while(|c| c.is_whitespace()).collect();
                    lines[i] = format!("{indent}FontScale={v}");
                }
                None => lines.insert(start + 1, format!("FontScale={v}")),
            }
        }
        None => {
            let needs_gap = lines.last().map(|l| !l.trim().is_empty()).unwrap_or(false);
            if needs_gap {
                lines.push(String::new());
            }
            lines.push("[Appearance]".to_string());
            lines.push(format!("FontScale={v}"));
        }
    }
    let mut out = lines.join("\n");
    if trailing_nl {
        out.push('\n');
    }
    out
}

fn write_font_scale(ini: &str, v: i64) {
    let path = Path::new(ini);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let out = font_scale_text(&text, v);
    let tmp = format!("{ini}.tmp-{}", std::process::id());
    if std::fs::write(&tmp, &out).is_ok() && std::fs::rename(&tmp, ini).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::write(ini, out);
}

/// Hard guard: OBS restarts on a font-scale change, which would kill an active
/// recording. Returns an error while recording is active.
pub fn zoom_blocked_while_recording(recording_active: bool) -> Result<(), String> {
    if recording_active {
        Err("Stop recording before changing OBS text scale (restarts OBS)".to_string())
    } else {
        Ok(())
    }
}

/// Best-effort recording state for the zoom guard: query OBS over a short
/// obs-websocket connection only when the process is running; `None` means
/// the state could not be confirmed (offline / connect failure).
pub fn recording_active_best_effort() -> Option<bool> {
    if !obs_running() {
        return Some(false);
    }
    let mut ws = Ws::connect().ok()?;
    let r = obs_req(&mut ws, "GetRecordStatus", serde_json::json!({})).ok()?;
    if !obs_ok(&r) {
        return None;
    }
    r.pointer("/responseData/outputActive")
        .and_then(|v| v.as_bool())
}

/// Universal zoom guard pure seam: only an explicit active recording blocks.
pub fn zoom_guard_from_status(active: Option<bool>) -> Result<(), String> {
    zoom_blocked_while_recording(active == Some(true))
}

fn zoom_target_scale(arg: &str, cur: i64) -> Result<i64, String> {
    match arg.trim() {
        "+" | "up" | "bigger" | "" => Ok((cur + 1).min(16)),
        "-" | "down" | "smaller" => Ok((cur - 1).max(8)),
        "0" | "reset" => Ok(10),
        n => n
            .parse::<i64>()
            .map(|v| v.clamp(6, 20))
            .map_err(|_| format!("invalid zoom arg {n:?} (expected +|-|0|N)")),
    }
}

/// Live theme-override zoom for an explicit config dir (no OBS process, no
/// restart, no recording guard). `Ok(false)`-style message when unchanged.
fn zoom_live_write_in(config_dir: &Path, arg: &str) -> Result<String, String> {
    let ini = config_dir.join("user.ini");
    let ini_text = std::fs::read_to_string(&ini).unwrap_or_default();
    let theme = zoom_active_theme_path(config_dir, &ini_text);
    let cur = effective_font_scale_in(config_dir);
    let new = zoom_target_scale(arg, cur)?;
    if new == cur {
        return Ok(format!("FontScale already {cur}"));
    }
    if zoom_apply_theme_scale(&theme, new)? {
        Ok(format!("OBS font scale {cur} -> {new} ({}%)", new * 10))
    } else {
        Ok(format!("FontScale already {cur}"))
    }
}

/// `obs-zoom` action in-process: `+|-|0|N`. Live mode upserts
/// `--font_base_value` inside `@OBSThemeVars` of the active theme (OBS reloads
/// it instantly via `[Appearance] AutoReload=true`, even while recording — no
/// recording guard and no restart). Legacy fallback (missing AutoReload or
/// active theme file) writes `FontScale` and restarts OBS, recording-guarded.
pub fn zoom_obs_font(arg: &str) -> Result<String, String> {
    hypr_env();
    let cfg = obs_config_dir();
    let ini = cfg.join("user.ini");
    let ini_text = std::fs::read_to_string(&ini).unwrap_or_default();
    let theme = zoom_active_theme_path(&cfg, &ini_text);
    let live = zoom_auto_reload_enabled(&ini_text) && theme.is_file();
    if live {
        let msg = zoom_live_write_in(&cfg, arg)?;
        if msg.starts_with("OBS font scale ") {
            let _ = Command::new("notify-send")
                .args(["-a", "OBS Studio Rust", &msg])
                .status();
        }
        return Ok(msg);
    }
    let cur = font_scale_in(&ini_text).unwrap_or(10);
    let new = zoom_target_scale(arg, cur)?;
    if new == cur {
        return Ok(format!("FontScale already {cur}"));
    }
    // Legacy fallback restarts OBS: keep the recording guard on this path only.
    zoom_guard_from_status(recording_active_best_effort())?;
    if obs_running() {
        let _ = request_obs_close();
        if !wait_obs_gone(Duration::from_secs(20)) {
            return Err("OBS did not exit within 20s; user.ini left untouched".into());
        }
    }
    write_font_scale(&ini.display().to_string(), new);
    launch_obs().map_err(|e| format!("relaunch failed: {e}"))?;
    let pct = new * 10;
    let msg = format!("OBS font scale {cur} -> {new} ({pct}%)");
    let _ = Command::new("notify-send")
        .args(["-a", "OBS Studio Rust", &msg])
        .status();
    Ok(msg)
}

/// Truncate to at most `max` Unicode scalar values (never splits a UTF-8 char).
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect()
}

/* ---------------- clipboard (explicit --copy / HUD COPY FILE) ---------------- */

/// Render a path as a `file://` URI line for `text/uri-list` (CRLF-terminated,
/// reserved bytes percent-encoded).
pub fn uri_list_line(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::from("file://");
    if !raw.starts_with('/') {
        out.push('/');
    }
    for b in raw.bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out.push_str("\r\n");
    out
}

/// Copy a file path to the Wayland clipboard as `text/uri-list` via
/// `wl-copy -t text/uri-list` (explicit only; never called implicitly).
/// `wl-copy` forks a clipboard-serving child that inherits open pipes, so
/// stdout/stderr are null and we wait only on the parent (a piped stderr would
/// block until the clipboard owner exits).
pub fn copy_to_clipboard(path: &Path) -> Result<(), String> {
    let uri = uri_list_line(path);
    let mut child = Command::new("wl-copy")
        .args(["-t", "text/uri-list"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn wl-copy: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(uri.as_bytes())
            .map_err(|e| format!("wl-copy stdin: {e}"))?;
    }
    let status = child.wait().map_err(|e| format!("wl-copy wait: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy exited {status}"))
    }
}

/* ---------------- shared studio helpers ---------------- */

/// Persistent obs-websocket session: lazily connects, keeps the socket across
/// calls, reconnects once when the transport breaks (EOF / read error / closed
/// pipe) and retries the operation.
#[derive(Default)]
pub struct WsPool {
    ws: Mutex<Option<Ws>>,
}

impl WsPool {
    pub fn new() -> Self {
        WsPool {
            ws: Mutex::new(None),
        }
    }

    /// Whether a socket is currently held (cheap state check, no I/O).
    pub fn is_connected(&self) -> bool {
        self.ws.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// Run `op` on the pooled connection, reconnecting once on a transport error.
    pub fn with_ws<T>(
        &self,
        mut op: impl FnMut(&mut Ws) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self.ws.lock().unwrap_or_else(|e| e.into_inner());
        let mut retried = false;
        loop {
            if guard.is_none() {
                *guard = Some(Ws::connect()?);
            }
            let res = match guard.as_mut() {
                Some(ws) => op(ws),
                None => return Err("obs-websocket not connected".into()),
            };
            match res {
                Ok(v) => return Ok(v),
                Err(e) => {
                    if is_transport_error(&e) && !retried {
                        *guard = None;
                        retried = true;
                        continue;
                    }
                    return Err(e);
                }
            }
        }
    }
}

/// Truthy flag: `true`, `1`, `yes` or `on` (case-insensitive, trimmed).
pub fn truthy_value(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes" | "on"
    )
}

/// Boolean-ish JSON value (bool, 0/1 number or truthy string).
pub fn parse_demo_bool(v: Option<&serde_json::Value>) -> bool {
    match v {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => truthy_value(s),
        Some(serde_json::Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
    }
}

fn json_bool(v: &serde_json::Value, key: &str) -> bool {
    parse_demo_bool(v.get(key))
}

fn json_string(v: &serde_json::Value, key: &str) -> Option<String> {
    match v.get(key) {
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(serde_json::Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// Demo Safe Mode is on with `demo:true` in the payload or `dnd_on_record = true`.
pub fn demo_dnd_enabled(v: &serde_json::Value) -> bool {
    parse_demo_bool(v.get("demo")) || config_get("dnd_on_record").is_some_and(|x| truthy_value(&x))
}

/// Which mako do-not-disturb transition a record action implies.
pub fn dnd_action(record_action: &str) -> Option<bool> {
    match record_action {
        "StartRecord" => Some(true),
        "StopRecord" => Some(false),
        _ => None,
    }
}

/* ---------------- do-not-disturb backends (Omarchy first) ---------------- */

fn parse_bool_word(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Parse `omarchy-shell notifications isDnd` stdout (`on`/`off`, plus
/// `true`/`false` and `1`/`0` for compatibility).
pub fn parse_omarchy_dnd_output(out: &str) -> Option<bool> {
    parse_bool_word(out)
}

/// Parse `makoctl mode` stdout: DND is on when the mode list contains
/// `do-not-disturb`.
pub fn parse_mako_mode_output(out: &str) -> bool {
    out.to_ascii_lowercase().contains("do-not-disturb")
}

/// Parse `dunstctl is-paused` stdout (`true`/`false`, plus common word forms).
pub fn parse_dunst_paused_output(out: &str) -> Option<bool> {
    parse_bool_word(out)
}

/// Active DND backend: Omarchy's Quickshell shell first (Omarchy 4.6 dropped
/// makoctl), then `makoctl`, then `dunstctl`, else `none`.
pub fn dnd_backend() -> &'static str {
    let path_dirs = path_dirs_from(env_nonempty("PATH").as_deref());
    if which_in(&path_dirs, "omarchy-shell").is_some() {
        "omarchy-shell"
    } else if which_in(&path_dirs, "makoctl").is_some() {
        "makoctl"
    } else if which_in(&path_dirs, "dunstctl").is_some() {
        "dunstctl"
    } else {
        "none"
    }
}

pub fn dnd_supported() -> bool {
    dnd_backend() != "none"
}

fn dnd_command_output(prog: &str, args: &[&str]) -> Option<(bool, String)> {
    let out = Command::new(prog).args(args).output().ok()?;
    Some((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
    ))
}

/// Whether do-not-disturb is currently on, or `None` when unsupported or the
/// backend output is unreadable.
pub fn dnd_is_on() -> Option<bool> {
    match dnd_backend() {
        "omarchy-shell" => {
            let (ok, out) = dnd_command_output("omarchy-shell", &["notifications", "isDnd"])?;
            if !ok {
                return None;
            }
            parse_omarchy_dnd_output(&out)
        }
        "makoctl" => {
            let (ok, out) = dnd_command_output("makoctl", &["mode"])?;
            if !ok {
                return None;
            }
            Some(parse_mako_mode_output(&out))
        }
        "dunstctl" => {
            let (ok, out) = dnd_command_output("dunstctl", &["is-paused"])?;
            if !ok {
                return None;
            }
            parse_dunst_paused_output(&out)
        }
        _ => None,
    }
}

fn dnd_run_checked(prog: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("{prog}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(format!("{prog} {}: {}", args.join(" "), stderr.trim()))
    }
}

/// Turn do-not-disturb on/off through the active backend.
pub fn dnd_set(on: bool) -> Result<(), String> {
    match dnd_backend() {
        "omarchy-shell" => dnd_run_checked(
            "omarchy-shell",
            &["notifications", "setDnd", if on { "on" } else { "off" }],
        ),
        "makoctl" => dnd_run_checked(
            "makoctl",
            &["mode", if on { "-a" } else { "-r" }, "do-not-disturb"],
        ),
        "dunstctl" => dnd_run_checked(
            "dunstctl",
            &["set-paused", if on { "true" } else { "false" }],
        ),
        _ => Err("no notification DND backend found (omarchy-shell, makoctl or dunstctl)".into()),
    }
}

/// Toggle do-not-disturb best-effort through [`dnd_set`]; a missing backend or
/// failing command is ignored (never panics).
pub fn mako_dnd(add: bool) {
    let _ = dnd_set(add);
}

/// Cross-surface DND-armed marker:
/// `${XDG_STATE_HOME:-~/.local/state}/obs-rust-omarchy/demo-dnd.active`.
pub fn demo_dnd_marker_path() -> PathBuf {
    state_dir().join("demo-dnd.active")
}

pub fn demo_dnd_marker_exists_in(path: &Path) -> bool {
    path.is_file()
}

pub fn set_demo_dnd_marker_in(path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    std::fs::write(path, "demo\n").map_err(|e| format!("write {}: {e}", path.display()))
}

pub fn clear_demo_dnd_marker_in(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove {}: {e}", path.display())),
    }
}

/// Pure demo-DND state machine result: which mako transition to apply (if any)
/// and the `demo_dnd_active` flag afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DemoDndStep {
    pub dnd: Option<bool>,
    pub armed_after: bool,
}

/// Arming happens when a recording starts with Demo Safe Mode requested; a
/// stop disarms, but only pulls DND when WE armed it (marker exists) — a
/// user-enabled do-not-disturb is never clobbered.
pub fn demo_dnd_step(armed: bool, demo_requested: bool, record_action: &str) -> DemoDndStep {
    match record_action {
        "StartRecord" => {
            if demo_requested {
                DemoDndStep {
                    dnd: Some(true),
                    armed_after: true,
                }
            } else {
                DemoDndStep {
                    dnd: None,
                    armed_after: armed,
                }
            }
        }
        "StopRecord" => DemoDndStep {
            dnd: if armed { Some(false) } else { None },
            armed_after: false,
        },
        _ => DemoDndStep {
            dnd: None,
            armed_after: armed,
        },
    }
}

/// Apply [`demo_dnd_step`] against a marker file (test seam): creates the
/// marker on demo start, removes it on stop only when it was present, and
/// returns the mako transition the caller should perform.
pub fn demo_dnd_apply_in(marker: &Path, demo_requested: bool, record_action: &str) -> Option<bool> {
    let armed = demo_dnd_marker_exists_in(marker);
    let step = demo_dnd_step(armed, demo_requested, record_action);
    match step.dnd {
        Some(true) => {
            let _ = set_demo_dnd_marker_in(marker);
        }
        Some(false) if armed => {
            let _ = clear_demo_dnd_marker_in(marker);
        }
        _ => {}
    }
    step.dnd
}

/// Cross-surface marker-backed DND transition (HUD, obs-rec, MCP all agree).
pub fn demo_dnd_apply(demo_requested: bool, record_action: &str) -> Option<bool> {
    demo_dnd_apply_in(&demo_dnd_marker_path(), demo_requested, record_action)
}

/// Apply [`demo_dnd_step`] to the shared armed flag; the caller performs the
/// mako DND transition when `dnd` is `Some`.
pub fn update_demo_dnd_state(
    armed: &AtomicBool,
    demo_requested: bool,
    record_action: &str,
) -> DemoDndStep {
    let step = demo_dnd_step(armed.load(Ordering::SeqCst), demo_requested, record_action);
    armed.store(step.armed_after, Ordering::SeqCst);
    step
}

/// Record action + optional Demo Safe Mode DND backed by the cross-surface
/// `demo-dnd.active` marker: demo start arms DND + creates the marker; a stop
/// pulls DND only when the marker exists so user-enabled DND is untouched.
pub fn record_action_with_demo_force(
    ws: &mut Ws,
    mode: &str,
    demo: bool,
    force: bool,
) -> Result<serde_json::Value, String> {
    let mut val = record_action_with_force(ws, mode, force)?;
    let ok = val.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
    let act = val
        .get("action")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if ok {
        if let Some(add) = demo_dnd_apply(demo, &act) {
            mako_dnd(add);
            if let Some(obj) = val.as_object_mut() {
                obj.insert("demo_dnd".into(), serde_json::json!(add));
            }
        }
    }
    Ok(val)
}

/// Record action + optional Demo Safe Mode DND (`force: false` disk guard).
pub fn record_action_with_demo(
    ws: &mut Ws,
    mode: &str,
    demo: bool,
) -> Result<serde_json::Value, String> {
    record_action_with_demo_force(ws, mode, demo, false)
}

const CLIP_OPS: [&str; 13] = [
    "list",
    "probe",
    "remux",
    "web",
    "gif",
    "vertical",
    "blur",
    "sheet",
    "autocut",
    "trim",
    "bundle",
    "captions",
    "replay_quick",
];

/// Build `obs-clip` CLI args for `{op, path, ...}` payloads.
pub fn clip_action_args(v: &serde_json::Value) -> Result<Vec<String>, String> {
    let op = v
        .get("op")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !CLIP_OPS.contains(&op.as_str()) {
        return Err(format!("unknown clip op {op:?}"));
    }
    let path = json_string(v, "path").unwrap_or_default();
    let path = path.trim().to_string();
    if op != "list" && op != "replay_quick" && path.is_empty() {
        return Err(format!("clip {op} requires `path`"));
    }
    let mut args: Vec<String> = vec![op.clone()];
    if !path.is_empty() && op != "replay_quick" {
        args.push(path);
    }
    match op.as_str() {
        "blur" => {
            let mut had = false;
            if let Some(arr) = v.get("boxes").and_then(|x| x.as_array()) {
                for b in arr {
                    let s = b.as_str().map(str::trim).unwrap_or("");
                    if !s.is_empty() {
                        args.push("--box".into());
                        args.push(s.to_string());
                        had = true;
                    }
                }
            }
            if json_bool(v, "pick") {
                args.push("--pick".into());
                had = true;
            }
            let region = json_string(v, "region").unwrap_or_default();
            let region = region.trim().to_string();
            if !had && region.is_empty() {
                return Err("clip blur requires `region` (x:y:w:h), `boxes`, or `pick`".into());
            }
            if !region.is_empty() {
                args.push(region);
            }
        }
        "web" => {
            if let Some(res) = json_string(v, "res")
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
            {
                args.push("--res".into());
                args.push(res);
            }
            if let Some(mb) = json_string(v, "max_mb")
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
            {
                args.push("--max-mb".into());
                args.push(mb);
            }
            if json_bool(v, "copy") {
                args.push("--copy".into());
            }
        }
        "gif" => {
            for (key, flag) in [
                ("fps", "--fps"),
                ("width", "--width"),
                ("start", "--start"),
                ("end", "--end"),
            ] {
                if let Some(val) = json_string(v, key)
                    .map(|r| r.trim().to_string())
                    .filter(|r| !r.is_empty())
                {
                    args.push(flag.into());
                    args.push(val);
                }
            }
            if json_bool(v, "copy") {
                args.push("--copy".into());
            }
        }
        "replay_quick" => {
            for (key, flag) in [("last", "--last"), ("max_mb", "--max-mb")] {
                if let Some(val) = json_string(v, key)
                    .map(|r| r.trim().to_string())
                    .filter(|r| !r.is_empty())
                {
                    args.push(flag.into());
                    args.push(val);
                }
            }
            if json_bool(v, "copy") {
                args.push("--copy".into());
            }
        }
        "trim" => {
            let start = json_string(v, "start").unwrap_or_default();
            let end = json_string(v, "end").unwrap_or_default();
            let start = start.trim();
            let end = end.trim();
            if start.is_empty() || end.is_empty() {
                return Err("clip trim requires `start` and `end`".into());
            }
            args.push(start.to_string());
            args.push(end.to_string());
            if json_bool(v, "web") {
                args.push("--web".into());
            }
        }
        "autocut" => {
            if json_bool(v, "web") {
                args.push("--web".into());
            }
        }
        "bundle" => {
            if json_bool(v, "vertical") {
                args.push("--vertical".into());
            }
        }
        "captions" => {
            if json_bool(v, "burn") {
                args.push("--burn".into());
            }
            if let Some(model) = json_string(v, "model")
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty())
            {
                args.push("--model".into());
                args.push(model);
            }
        }
        _ => {}
    }
    Ok(args)
}

/// Spawn a command fully detached (stdio to /dev/null) and reap it in the
/// background so callers return immediately without leaving zombies.
pub fn spawn_detached(cmd: &mut Command) -> Result<u32, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

/// Ordered `xdg-open` candidate paths: `xdg-open` in each `PATH` directory,
/// then the standard absolute locations (Omarchy/Arch ship it in `/usr/sbin`),
/// deduplicated.
pub fn xdg_open_candidates(path_dirs: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |candidate: String| {
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    };
    for dir in path_dirs {
        push(dir.join("xdg-open").display().to_string());
    }
    for fixed in ["/usr/bin/xdg-open", "/usr/sbin/xdg-open", "/bin/xdg-open"] {
        push(fixed.to_string());
    }
    out
}

/// First candidate accepted by `exists` (pure test seam).
pub fn pick_first_existing(
    candidates: &[String],
    exists: impl Fn(&Path) -> bool,
) -> Option<String> {
    candidates.iter().find(|c| exists(Path::new(c))).cloned()
}

/// Resolve the desktop opener: `xdg-open` on `PATH`, standard absolute
/// locations, then `gio` (returned as `"gio"`, invoked as `gio open <path>`).
pub fn xdg_open_bin() -> Option<String> {
    let path_dirs = path_dirs_from(env_nonempty("PATH").as_deref());
    let candidates = xdg_open_candidates(&path_dirs);
    if let Some(hit) = pick_first_existing(&candidates, is_executable_file) {
        return Some(hit);
    }
    if which_in(&path_dirs, "gio").is_some() {
        return Some("gio".into());
    }
    None
}

/// Build the detached opener command: `gio open <path>`, or `<bin> <path>` for
/// an `xdg-open` candidate.
pub fn xdg_open_command(bin: &str, path: &Path) -> Command {
    let mut cmd = Command::new(bin);
    if Path::new(bin).file_name().and_then(|n| n.to_str()) == Some("gio") {
        cmd.arg("open");
    }
    cmd.arg(path);
    cmd
}

/// Open the recording clips folder (`videos_dir`) in the desktop file manager
/// with a detached discovered opener (`xdg-open` candidates, then `gio`).
pub fn open_videos_folder() -> Result<serde_json::Value, String> {
    let dir = videos_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let bin = xdg_open_bin().ok_or_else(|| "xdg-open/gio not found".to_string())?;
    let mut cmd = xdg_open_command(&bin, &dir);
    spawn_detached(&mut cmd).map_err(|e| format!("{bin} {}: {e}", dir.display()))?;
    Ok(serde_json::json!({
        "ok": true,
        "action": "open_folder",
        "path": dir.display().to_string(),
        "detail": format!("opened {}", dir.display()),
    }))
}

/// Spawn the `obs-studio-hud` desktop app detached (stdio to /dev/null).
pub fn spawn_hud() -> Result<serde_json::Value, String> {
    let bin = sibling_bin("obs-studio-hud");
    if !bin.is_file() {
        return Err(format!("obs-studio-hud not found at {}", bin.display()));
    }
    let mut cmd = Command::new(&bin);
    let pid = spawn_detached(&mut cmd).map_err(|e| format!("spawn {}: {e}", bin.display()))?;
    Ok(serde_json::json!({
        "ok": true,
        "action": "hud",
        "pid": pid,
        "bin": bin.display().to_string(),
    }))
}

/* ---------------- whisper.cpp discovery (captions + HUD readiness) ---------------- */

const WHISPER_NAMES: [&str; 3] = ["whisper-cli", "whisper-cpp", "main"];

pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn which_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    dirs.iter()
        .map(|d| d.join(name))
        .find(|cand| is_executable_file(cand))
}

pub fn path_dirs_from(env_path: Option<&str>) -> Vec<PathBuf> {
    env_path
        .map(|p| {
            std::env::split_paths(p)
                .filter(|d| !d.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Resolve an explicit binary setting: a path (with `/` or `~`) must be an
/// executable file; a bare name is looked up on PATH.
pub fn resolve_bin_value(raw: &str, path_dirs: &[PathBuf]) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.contains('/') {
        let p = expand_tilde(raw);
        if is_executable_file(&p) {
            return Some(p);
        }
        return None;
    }
    which_in(path_dirs, raw)
}

/// Binary discovery order: `OBS_WHISPER_BIN` env, config `whisper_bin`, then
/// `whisper-cli` / `whisper-cpp` / `main` on PATH.
pub fn discover_whisper_bin(
    env_bin: Option<&str>,
    cfg_bin: Option<&str>,
    path_dirs: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(p) = env_bin.and_then(|v| resolve_bin_value(v, path_dirs)) {
        return Some(p);
    }
    if let Some(p) = cfg_bin.and_then(|v| resolve_bin_value(v, path_dirs)) {
        return Some(p);
    }
    WHISPER_NAMES.iter().find_map(|n| which_in(path_dirs, n))
}

/// First non-empty model setting: `--model` flag, `OBS_WHISPER_MODEL` env,
/// config `whisper_model`.
pub fn declared_model(cli: Option<&str>, env: Option<&str>, cfg: Option<&str>) -> Option<String> {
    [cli, env, cfg]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(String::from)
}

/// Pure captions readiness: whisper binary discoverable AND the configured
/// model file exists on disk.
pub fn whisper_ready_from(
    env_bin: Option<&str>,
    cfg_bin: Option<&str>,
    env_model: Option<&str>,
    cfg_model: Option<&str>,
    path_dirs: &[PathBuf],
) -> bool {
    if discover_whisper_bin(env_bin, cfg_bin, path_dirs).is_none() {
        return false;
    }
    declared_model(None, env_model, cfg_model)
        .map(|m| expand_tilde(&m).is_file())
        .unwrap_or(false)
}

/// True when captions can run right now: whisper.cpp binary found and the
/// `whisper_model` file present.
pub fn whisper_ready() -> bool {
    let path_dirs = path_dirs_from(env_nonempty("PATH").as_deref());
    whisper_ready_from(
        env_nonempty("OBS_WHISPER_BIN").as_deref(),
        config_get("whisper_bin").as_deref(),
        env_nonempty("OBS_WHISPER_MODEL").as_deref(),
        config_get("whisper_model").as_deref(),
        &path_dirs,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sha256_vectors() {
        let hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn base64_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn state_dir_honours_xdg_state_home() {
        assert_eq!(
            state_dir_from(None, "/home/u"),
            PathBuf::from("/home/u/.local/state/obs-rust-omarchy")
        );
        assert_eq!(
            state_dir_from(Some(""), "/home/u"),
            PathBuf::from("/home/u/.local/state/obs-rust-omarchy")
        );
        assert_eq!(
            state_dir_from(Some("/tmp/state"), "/home/u"),
            PathBuf::from("/tmp/state/obs-rust-omarchy")
        );
    }

    #[test]
    fn state_dir_matches_env_plumbing() {
        assert_eq!(
            state_dir(),
            state_dir_from(env_nonempty("XDG_STATE_HOME").as_deref(), &home())
        );
        assert!(state_dir().ends_with("obs-rust-omarchy"));
        assert!(state_dir().is_absolute());
    }

    #[test]
    fn runtime_dir_never_hardcodes_a_uid() {
        assert_eq!(
            runtime_dir_from(Some("/tmp/rt"), Some(1000)),
            Some("/tmp/rt".to_string())
        );
        assert_eq!(
            runtime_dir_from(None, Some(1234)),
            Some("/run/user/1234".to_string())
        );
        assert_eq!(runtime_dir_from(None, None), None);
        assert_eq!(
            runtime_dir_from(Some(""), Some(7)),
            Some("/run/user/7".to_string())
        );
    }

    #[test]
    fn toml_kv_parser() {
        let cfg = "\
# comment line
capture_source = \"Screen Capture DP-1\"   # trailing comment
left_monitor = 'HDMI-A-1'
dock_workspace = 32
empty =
weird = \"a # not a comment\"
[section]
appimage = \"/opt/OBS-Studio-Rust-2.AppImage\"
";
        let m = parse_toml_kv(cfg);
        assert_eq!(
            m.get("capture_source").map(String::as_str),
            Some("Screen Capture DP-1")
        );
        assert_eq!(m.get("left_monitor").map(String::as_str), Some("HDMI-A-1"));
        assert_eq!(m.get("dock_workspace").map(String::as_str), Some("32"));
        assert_eq!(m.get("empty").map(String::as_str), Some(""));
        assert_eq!(
            m.get("weird").map(String::as_str),
            Some("a # not a comment")
        );
        assert_eq!(
            m.get("appimage").map(String::as_str),
            Some("/opt/OBS-Studio-Rust-2.AppImage")
        );
        assert!(!m.contains_key("section"));
        assert!(parse_toml_kv("").is_empty());
        assert!(parse_toml_kv("garbage without equals").is_empty());
    }

    #[test]
    fn toml_kv_escapes() {
        let m = parse_toml_kv("k = \"a\\tb\\nc\"\n");
        assert_eq!(m.get("k").map(String::as_str), Some("a\tb\nc"));
    }

    #[test]
    fn df_output_parses_available_bytes() {
        let normal = "Filesystem    1-blocks        Used   Available Capacity Mounted on\n/dev/mapper/root 2000000000000 450000000000 1550000000000 23% /home\n";
        assert_eq!(parse_df_avail_bytes(normal), Some(1_550_000_000_000));

        // POSIX `df -P` line-wraps a long filesystem name: its data line has 5 columns.
        let wrapped = "Filesystem 1-blocks Used Available Capacity Mounted on\n/dev/mapper/very-long-volume-name\n2000000000000 450000000000 900000000 23% /home\n";
        assert_eq!(parse_df_avail_bytes(wrapped), Some(900_000_000));

        assert_eq!(parse_df_avail_bytes(""), None);
        assert_eq!(
            parse_df_avail_bytes("Filesystem 1-blocks Used Available\n"),
            None
        );
        assert_eq!(
            parse_df_avail_bytes(
                "Filesystem 1-blocks Used Available Capacity Mounted on\n/dev/x 1 2 nope 3% /home"
            ),
            None
        );
    }

    #[test]
    fn disk_free_rounds_to_one_decimal_and_flags_low_threshold() {
        assert_eq!(bytes_to_gb(1_073_741_824), 1.0);
        assert_eq!(bytes_to_gb(1_610_612_736), 1.5);
        assert_eq!(bytes_to_gb(0), 0.0);
        assert_eq!(bytes_to_gb(1_550_000_000_000), 1443.5);

        assert_eq!(DISK_LOW_GB, 10.0);
        assert!(disk_low(Some(0.0)));
        assert!(disk_low(Some(9.9)));
        assert!(disk_low(Some(9.99)));
        assert!(!disk_low(Some(10.0)));
        assert!(!disk_low(Some(10.1)));
        assert!(!disk_low(Some(1436.2)));
        assert!(!disk_low(None));
    }

    #[test]
    fn audio_input_kinds_filter_and_parse() {
        assert!(is_audio_input_kind("pulse_input_capture"));
        assert!(is_audio_input_kind("pulse_output_capture"));
        assert!(is_audio_input_kind("alsa_input_capture"));
        assert!(is_audio_input_kind("pipewire_audio_capture"));
        assert!(is_audio_input_kind("wasapi_input_capture"));
        assert!(is_audio_input_kind("  Pulse_Input_Capture "));
        assert!(!is_audio_input_kind(""));
        assert!(!is_audio_input_kind("pipewire-screen-capture-source"));
        assert!(!is_audio_input_kind("v4l2_input"));
        assert!(!is_audio_input_kind("image_source"));
        assert!(!is_audio_input_kind("browser_source"));

        let list = serde_json::json!({
            "requestStatus": {"result": true, "code": 100},
            "responseData": {
                "inputs": [
                    {"inputName": "Mic/Aux", "inputKind": "pulse_input_capture"},
                    {"inputName": "Screen Capture DP-1", "inputKind": "pipewire-screen-capture-source"},
                    {"inputName": "Desktop Audio", "inputKind": "pulse_output_capture"},
                    {"inputName": "", "inputKind": "alsa_input_capture"},
                    {"inputName": "USB Mic", "inputKind": "alsa_input_capture"}
                ]
            }
        });
        assert_eq!(
            audio_inputs_from_list(&list),
            vec![
                ("Mic/Aux".to_string(), "pulse_input_capture".to_string()),
                (
                    "Desktop Audio".to_string(),
                    "pulse_output_capture".to_string()
                ),
                ("USB Mic".to_string(), "alsa_input_capture".to_string()),
            ]
        );
        assert!(audio_inputs_from_list(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn ws_addr_resolution() {
        assert_eq!(obs_ws_addr_from(None, None, None), "127.0.0.1:4455");
        assert_eq!(obs_ws_addr_from(None, None, Some(4460)), "127.0.0.1:4460");
        assert_eq!(
            obs_ws_addr_from(Some("10.0.0.2"), None, Some(4460)),
            "10.0.0.2:4460"
        );
        assert_eq!(
            obs_ws_addr_from(Some("10.0.0.2"), Some("5000"), Some(4460)),
            "10.0.0.2:5000"
        );
        assert_eq!(
            obs_ws_addr_from(None, Some("notaport"), Some(4460)),
            "127.0.0.1:4460"
        );
        assert_eq!(
            obs_ws_addr_from(Some(""), Some(""), Some(4460)),
            "127.0.0.1:4460"
        );
        assert_eq!(
            obs_ws_addr_from(Some(""), Some("70000"), Some(4460)),
            "127.0.0.1:4460"
        );
    }

    #[test]
    fn ws_addr_precedence_env_over_config_over_obs() {
        // config.toml ws_host/ws_port beats OBS config.json server_port.
        assert_eq!(
            obs_ws_addr_from_sources(None, None, Some("10.0.0.5"), Some("4500"), Some(4460)),
            "10.0.0.5:4500"
        );
        // Env host/port override config.toml completely.
        assert_eq!(
            obs_ws_addr_from_sources(
                Some("127.0.0.9"),
                Some("5001"),
                Some("10.0.0.5"),
                Some("4500"),
                Some(4460)
            ),
            "127.0.0.9:5001"
        );
        // Invalid/blank config values fall through to the next source.
        assert_eq!(
            obs_ws_addr_from_sources(None, None, Some("  "), Some("notaport"), Some(4460)),
            "127.0.0.1:4460"
        );
        // Config host with OBS config port (config port missing).
        assert_eq!(
            obs_ws_addr_from_sources(None, Some("bad"), Some("localhost"), None, Some(4456)),
            "localhost:4456"
        );
        // Nothing configured -> default.
        assert_eq!(
            obs_ws_addr_from_sources(None, None, None, None, None),
            "127.0.0.1:4455"
        );
    }

    #[test]
    fn muted_from_response_requires_ok_status() {
        let ok_muted = serde_json::json!({
            "requestStatus": {"result": true, "code": 100},
            "responseData": {"inputMuted": true}
        });
        assert!(muted_from_response(&ok_muted).unwrap());
        let ok_unmuted = serde_json::json!({
            "requestStatus": {"result": true, "code": 100},
            "responseData": {"inputMuted": false}
        });
        assert!(!muted_from_response(&ok_unmuted).unwrap());
        let failed = serde_json::json!({
            "requestStatus": {"result": false, "code": 600},
            "responseData": {}
        });
        let err = muted_from_response(&failed).unwrap_err();
        assert!(err.contains("GetInputMute failed"), "{err}");
    }

    #[test]
    fn start_record_disk_guard_refuses_low_disk_unless_forced() {
        assert!(start_record_disk_guard(None, false).is_ok());
        assert!(start_record_disk_guard(Some(50.0), false).is_ok());
        assert!(start_record_disk_guard(Some(10.0), false).is_ok());
        let err = start_record_disk_guard(Some(9.9), false).unwrap_err();
        assert_eq!(err, DISK_LOW_RECORD_MSG);
        assert_eq!(
            err,
            "Low disk space (< 10 GiB free) — free space before recording"
        );
        // force bypasses the refusal.
        assert!(start_record_disk_guard(Some(9.9), true).is_ok());
        assert!(start_record_disk_guard(Some(0.0), true).is_ok());
    }

    #[test]
    fn truncate_is_char_safe() {
        assert_eq!(truncate_chars("hello", 10), "hello");
        assert_eq!(truncate_chars("hello", 5), "hello");
        assert_eq!(truncate_chars("hello", 3), "hel");
        assert_eq!(truncate_chars("hello", 0), "");
        // 4-byte emoji and 2-byte accents must never be split mid-codepoint.
        let s = "é".repeat(300);
        let t = truncate_chars(&s, 220);
        assert_eq!(t.chars().count(), 220);
        assert_eq!(t.len(), 440);
        let e = "🎬".repeat(100);
        let te = truncate_chars(&e, 3);
        assert_eq!(te, "🎬🎬🎬");
    }

    #[test]
    fn wayland_and_x11_display_picking() {
        let names = vec![
            "wayland-1".to_string(),
            "wayland-1.lock".to_string(),
            "wayland-0".to_string(),
            "bus".to_string(),
        ];
        assert_eq!(pick_wayland_display(names), Some("wayland-0".to_string()));
        assert_eq!(
            pick_wayland_display(vec!["wayland-2".to_string(), "wayland-10".to_string()]),
            Some("wayland-2".to_string())
        );
        assert_eq!(pick_wayland_display(vec!["bus".to_string()]), None);

        assert_eq!(
            pick_x11_display(vec!["X0".to_string(), "X0_".to_string()]),
            Some(":0".to_string())
        );
        assert_eq!(
            pick_x11_display(vec!["X1".to_string(), "X0".to_string()]),
            Some(":1".to_string())
        );
        assert_eq!(pick_x11_display(Vec::<String>::new()), None);
    }

    #[test]
    fn obs_process_matching() {
        assert!(is_obs_exe(
            "/tmp/.mount_OBS-StGbIdCo/usr/bin/obs-studio-rust-gui"
        ));
        assert!(is_obs_exe("obs-studio-rust-gui"));
        assert!(is_obs_exe(
            "/home/u/Applications/OBS-Studio-Rust-1.1.3-beta.20261230.AppImage"
        ));
        assert!(!is_obs_exe("/home/u/.local/bin/obs-rust"));
        assert!(!is_obs_exe("/home/u/.local/bin/obs-ws"));
        assert!(!is_obs_exe("/home/u/.local/bin/obs-zoom"));
        assert!(!is_obs_exe(""));
    }

    #[test]
    fn unique_units_differ() {
        let a = unique_unit("obs-rust-app");
        let b = unique_unit("obs-rust-app");
        assert_ne!(a, b);
        assert!(a.starts_with("obs-rust-app-"));
    }

    #[test]
    fn home_is_absolute() {
        assert!(home().starts_with('/'));
    }

    #[test]
    fn base64_decode_vectors() {
        assert_eq!(base64_decode("").unwrap(), b"");
        assert_eq!(base64_decode("Zg==").unwrap(), b"f");
        assert_eq!(base64_decode("Zm8=").unwrap(), b"fo");
        assert_eq!(base64_decode("Zm9v").unwrap(), b"foo");
        assert_eq!(base64_decode("Zm9vYmFy").unwrap(), b"foobar");
        // Whitespace (line-wrapped base64) and missing padding are accepted.
        assert_eq!(base64_decode("Zm9v\nYmFy\r\n").unwrap(), b"foobar");
        assert_eq!(base64_decode("Zm8").unwrap(), b"fo");
        // Round-trip every byte value via the encoder.
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(base64_decode(&base64(&all)).unwrap(), all);
        // Errors: bad char, data after padding, truncated single char.
        assert!(base64_decode("Zm9v!").is_err());
        assert!(base64_decode("Zg==Zg==").is_err());
        assert!(base64_decode("Z").is_err());
    }

    #[test]
    fn data_url_prefix_is_stripped() {
        assert_eq!(strip_data_url_prefix("data:image/png;base64,Zm9v"), "Zm9v");
        assert_eq!(strip_data_url_prefix("  Zm9v  "), "Zm9v");
        assert_eq!(
            base64_decode(strip_data_url_prefix("data:image/png;base64,Zm9vYmFy")).unwrap(),
            b"foobar"
        );
    }

    #[test]
    fn proc_stat_starttime_parsing() {
        // comm may contain spaces and parentheses; field 22 is index 19 after ')'.
        let line = "1234 (xdg-desktop por) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 20 0 1 0 0 12345 0 0 0";
        assert_eq!(parse_proc_stat_starttime(line), Some(12345));
        let weird = "9 (a (b) c) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 0 999 0";
        assert_eq!(parse_proc_stat_starttime(weird), Some(999));
        assert_eq!(parse_proc_stat_starttime("no parens here"), None);
        assert_eq!(parse_proc_stat_starttime("1 (short) S 1"), None);
    }

    #[test]
    fn pipewire_picks_exact_comm_then_falls_back_to_pulse() {
        // Exact pipewire wins even when pipewire-pulse started later.
        let exact = [(100u32, 500u64)];
        let pulse = [(200u32, 900u64)];
        assert_eq!(pick_pipewire(&exact, &pulse), Some((100, 500)));
        // Multiple exact pipewire processes: newest start time wins.
        let exact_multi = [(101, 400), (102, 800), (103, 600)];
        assert_eq!(pick_pipewire(&exact_multi, &pulse), Some((102, 800)));
        // No exact pipewire -> fall back to pipewire-pulse.
        assert_eq!(pick_pipewire(&[], &pulse), Some((200, 900)));
        // Neither -> None.
        assert_eq!(pick_pipewire(&[], &[]), None);
        // Ties keep deterministic last-in candidate (same as previous helper).
        assert_eq!(pick_pipewire(&[(1, 5), (2, 5)], &[]), Some((2, 5)));
    }

    #[test]
    fn chapter_sidecar_paths_are_derived_from_recording() {
        let p = chapters_file_for(Path::new("/tmp/clips/2026-12-31 06-11-26.mkv"));
        assert_eq!(
            p,
            PathBuf::from("/tmp/clips/2026-12-31 06-11-26.chapters.json")
        );
        assert_eq!(
            chapters_file_for(Path::new("clip.mp4")),
            PathBuf::from("clip.chapters.json")
        );
        assert!(chapters_sidecar_path().ends_with("active-chapters.json"));
    }

    #[test]
    fn portal_staleness_rules() {
        // portal newer than pipewire -> healthy.
        assert!(!portal_stale_after_pipewire(
            Some(9_301_528),
            Some(8_721_235)
        ));
        // portal older than pipewire -> stale.
        assert!(portal_stale_after_pipewire(Some(100), Some(200)));
        assert!(!portal_stale_after_pipewire(Some(200), Some(200)));
        assert!(!portal_stale_after_pipewire(None, Some(200)));
        assert!(!portal_stale_after_pipewire(Some(100), None));
        assert!(!portal_stale_after_pipewire(None, None));
        let p = PortalStatus {
            portal_pid: Some(10),
            portal_start: Some(5),
            pipewire_pid: Some(11),
            pipewire_start: Some(6),
        };
        assert!(p.stale());
        let j = p.to_json();
        assert_eq!(j["portal_stale_after_pipewire_restart"], true);
        assert_eq!(j["portal_pid"], 10);
        assert_eq!(j["pipewire_pid"], 11);
    }

    #[test]
    fn sensors_tctl_parsing() {
        let text = "k10temp-pci-00c3\nAdapter: PCI adapter\nTctl:         +44.9°C\nTccd1:        +40.0°C\n";
        assert_eq!(parse_sensors_tctl(text), Some(44.9));
        assert_eq!(parse_sensors_tctl("Tctl: +87.0°C"), Some(87.0));
        assert_eq!(parse_sensors_tctl("no sensors here"), None);
        assert_eq!(parse_sensors_tctl("Tctl: +nan°C"), None);
    }

    #[test]
    fn ini_get_is_section_scoped() {
        let ini = "[General]\nName=x\n[Appearance]\nFontScale=12\nDensity=1\n";
        assert_eq!(
            ini_get(ini, "Appearance", "FontScale").as_deref(),
            Some("12")
        );
        assert_eq!(ini_get(ini, "General", "FontScale"), None);
        assert_eq!(ini_get(ini, "Missing", "FontScale"), None);
    }

    #[test]
    fn epoch_formatting_utc() {
        assert_eq!(format_epoch_utc(0), "1970-01-01 00:00");
        assert_eq!(format_epoch_utc(1_700_000_000), "2023-11-14 22:13");
        assert_eq!(format_epoch_utc(86_399), "1970-01-01 23:59");
        assert_eq!(format_epoch_utc(86_400), "1970-01-02 00:00");
    }

    #[test]
    fn tilde_expansion() {
        assert_eq!(expand_tilde("~"), PathBuf::from(home()));
        let p = expand_tilde("~/Videos/OBS-Rust");
        assert_eq!(p, PathBuf::from(home()).join("Videos/OBS-Rust"));
        assert_eq!(expand_tilde("/abs/path"), PathBuf::from("/abs/path"));
        assert_eq!(expand_tilde("rel/path"), PathBuf::from("rel/path"));
    }

    #[test]
    fn list_clips_filters_and_sorts() {
        let dir = std::env::temp_dir().join(format!("obs-clip-list-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.mkv"), b"x").unwrap();
        std::fs::write(dir.join("b.txt"), b"x").unwrap();
        std::fs::write(dir.join("c.MP4"), b"xx").unwrap();
        std::fs::write(dir.join("d.webm"), b"xxx").unwrap();
        let v = list_clips_in(&dir);
        assert_eq!(v["dir"], dir.display().to_string());
        let clips = v["clips"].as_array().unwrap();
        let mut names: Vec<&str> = clips.iter().map(|c| c["name"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, vec!["a.mkv", "c.MP4", "d.webm"]);
        for c in clips {
            assert!(c["path"]
                .as_str()
                .unwrap()
                .ends_with(c["name"].as_str().unwrap()));
            assert!(c["size"].as_u64().is_some());
            assert!(c["modified"].as_str().unwrap().len() == 16);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_preset_math() {
        // 2560x1440 logical monitor.
        assert_eq!(
            size_preset_dims("small", 2560, 1440, 1000, 800).unwrap(),
            ("small".to_string(), 1152, 605)
        );
        assert_eq!(
            size_preset_dims("medium", 2560, 1440, 1000, 800).unwrap(),
            ("medium".to_string(), 1664, 864)
        );
        assert_eq!(
            size_preset_dims("large", 2560, 1440, 1000, 800).unwrap(),
            ("large".to_string(), 2253, 1181)
        );
        assert_eq!(
            size_preset_dims("full", 2560, 1440, 1000, 800).unwrap(),
            ("full".to_string(), 2458, 1296)
        );
        // full toggles back to medium when already at full size.
        assert_eq!(
            size_preset_dims("full", 2560, 1440, 2458, 1296).unwrap(),
            ("medium".to_string(), 1664, 864)
        );
        // +/- scale current size by 12 % and clamp to the monitor.
        assert_eq!(
            size_preset_dims("+", 2560, 1440, 1000, 800).unwrap(),
            ("+".to_string(), 1120, 896)
        );
        assert_eq!(
            size_preset_dims("-", 2560, 1440, 1000, 800).unwrap(),
            ("-".to_string(), 880, 704)
        );
        assert_eq!(
            size_preset_dims("+", 1000, 800, 950, 760).unwrap(),
            ("+".to_string(), 1000, 800)
        );
        assert_eq!(
            size_preset_dims("-", 2560, 1440, 100, 100).unwrap(),
            ("-".to_string(), 320, 200)
        );
        assert!(size_preset_dims("bogus", 2560, 1440, 1, 1).is_err());
        // Transform-aware logical monitor size.
        let probe = serde_json::json!({"width": 2560, "height": 1440, "transform": 1});
        assert_eq!(monitor_logical_size(&probe), (1440, 2560));
        let normal = serde_json::json!({"width": 2560, "height": 1440, "transform": 0});
        assert_eq!(monitor_logical_size(&normal), (2560, 1440));
        let flipped = serde_json::json!({"width": 2560, "height": 1440, "transform": 3});
        assert_eq!(monitor_logical_size(&flipped), (1440, 2560));
        // Centered on a monitor with a non-zero origin.
        assert_eq!(centered_pos(1440, 0, 2560, 1440, 1664, 864), (1888, 288));
        assert_eq!(centered_pos(0, 0, 1000, 800, 1200, 900), (0, 0));
    }

    #[test]
    fn ws_pool_starts_disconnected() {
        let pool = WsPool::new();
        assert!(!pool.is_connected());
        let pool = WsPool::default();
        assert!(!pool.is_connected());
    }

    #[test]
    fn truthy_and_demo_flags() {
        assert!(truthy_value("true"));
        assert!(truthy_value(" 1 "));
        assert!(truthy_value("YES"));
        assert!(truthy_value("On"));
        assert!(!truthy_value("false"));
        assert!(!truthy_value("0"));
        assert!(!truthy_value(""));

        assert!(parse_demo_bool(Some(&serde_json::json!(true))));
        assert!(!parse_demo_bool(Some(&serde_json::json!(false))));
        assert!(parse_demo_bool(Some(&serde_json::json!("true"))));
        assert!(parse_demo_bool(Some(&serde_json::json!("1"))));
        assert!(!parse_demo_bool(Some(&serde_json::json!("no"))));
        assert!(parse_demo_bool(Some(&serde_json::json!(1))));
        assert!(!parse_demo_bool(Some(&serde_json::json!(0))));
        assert!(!parse_demo_bool(None));

        assert_eq!(dnd_action("StartRecord"), Some(true));
        assert_eq!(dnd_action("StopRecord"), Some(false));
        assert_eq!(dnd_action("ToggleRecordPause"), None);
        assert_eq!(dnd_action(""), None);

        // demo:true short-circuits to enabled regardless of config.
        assert!(demo_dnd_enabled(&serde_json::json!({"demo": true})));
        assert!(demo_dnd_enabled(&serde_json::json!({"demo": "yes"})));
        assert!(demo_dnd_enabled(&serde_json::json!({"demo": 1})));
    }

    #[test]
    fn replay_auto_start_config_and_launch_flag() {
        // [replay] auto_start is a flat key (section headers are ignored by the
        // tiny TOML reader), same convention as [demo] dnd_on_record.
        let cfg = "[replay]\nauto_start = true\n\n[demo]\ndnd_on_record = true\n";
        let m = parse_toml_kv(cfg);
        assert_eq!(m.get("auto_start").map(String::as_str), Some("true"));
        assert!(replay_auto_start_enabled(
            m.get("auto_start").map(String::as_str)
        ));
        for t in ["true", "TRUE", "1", "yes", "on"] {
            assert!(replay_auto_start_enabled(Some(t)), "{t}");
            assert!(cfg_truthy(Some(t)), "{t}");
        }
        for f in ["false", "0", "no", "off", "", "nope"] {
            assert!(!replay_auto_start_enabled(Some(f)), "{f}");
        }
        assert!(!replay_auto_start_enabled(None));

        // Launch passes --startreplaybuffer only when profile RecRB=true AND
        // auto_start is on AND the user did not already pass the flag.
        let none: Vec<String> = Vec::new();
        assert!(should_start_replay_buffer(true, Some("true"), &none));
        assert!(!should_start_replay_buffer(false, Some("true"), &none));
        assert!(!should_start_replay_buffer(true, Some("false"), &none));
        assert!(!should_start_replay_buffer(true, None, &none));
        let already = vec!["--startreplaybuffer".to_string()];
        assert!(!should_start_replay_buffer(true, Some("true"), &already));
        let other = vec!["--verbose".to_string()];
        assert!(should_start_replay_buffer(true, Some("true"), &other));

        // basic.ini RecRB readout follows the output mode section.
        let adv_on = "[Output]\nMode=Advanced\n[AdvOut]\nRecRB=true\n[SimpleOutput]\nRecRB=false\n";
        assert!(replay_enabled_from_basic_ini(adv_on));
        let simple_on =
            "[Output]\nMode=Simple\n[AdvOut]\nRecRB=false\n[SimpleOutput]\nRecRB=true\n";
        assert!(replay_enabled_from_basic_ini(simple_on));
        let adv_off =
            "[Output]\nMode=Advanced\n[AdvOut]\nRecRB=false\n[SimpleOutput]\nRecRB=true\n";
        assert!(!replay_enabled_from_basic_ini(adv_off));
        assert!(!replay_enabled_from_basic_ini(""));
        // Case-insensitive true in Advanced mode; section order is irrelevant.
        assert!(replay_enabled_from_basic_ini(
            "[AdvOut]\nRecRB=TRUE\n[Output]\nMode=advanced\n"
        ));
    }

    #[test]
    fn replay_saved_toast_is_filename_only() {
        assert_eq!(
            replay_saved_toast_body(Some(
                "/home/user/Videos/OBS-Rust/Replay 2027-01-02 09-00-00.mp4"
            )),
            "Replay 2027-01-02 09-00-00.mp4"
        );
        assert_eq!(replay_saved_toast_body(Some("")), "Replay buffer saved");
        assert_eq!(replay_saved_toast_body(None), "Replay buffer saved");
        // Never leak a directory into the toast body.
        let body = replay_saved_toast_body(Some("/secret/dir/Replay x.mkv"));
        assert!(!body.contains('/'), "{body}");
    }

    #[test]
    fn take_qa_json_shape_and_missing_fields() {
        let rec = serde_json::json!({
            "requestStatus": {"result": true, "code": 100},
            "responseData": {
                "outputActive": true,
                "outputDuration": 10_250,
                "outputTimecode": "00:00:10.250"
            }
        });
        let stats = serde_json::json!({
            "requestStatus": {"result": true, "code": 100},
            "responseData": {
                "activeFps": 60.0,
                "renderSkippedFrames": 3,
                "renderTotalFrames": 600,
                "outputSkippedFrames": 1,
                "outputTotalFrames": 615
            }
        });
        let qa = take_qa_from(&rec, &stats, Some(52.4));
        assert_eq!(
            qa,
            serde_json::json!({
                "duration_ms": 10_250,
                "skipped_frames": 1,
                "total_frames": 615,
                "render_lag_pct": 0.5,
                "tctl_c": 52.4
            })
        );
        let keys: Vec<&str> = qa.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec![
                "duration_ms",
                "render_lag_pct",
                "skipped_frames",
                "tctl_c",
                "total_frames"
            ],
            "qa carries exactly the 5 contract keys"
        );
        assert_eq!(
            qa_summary(&qa),
            "10.2s · 1/615 frames skipped · 0.50% render lag · Tctl 52.4°C"
        );

        // Missing fields stay null (never fabricated) and the summary skips them.
        let bare = take_qa_from(&serde_json::json!({}), &serde_json::json!({}), None);
        assert_eq!(
            bare,
            serde_json::json!({
                "duration_ms": null,
                "skipped_frames": null,
                "total_frames": null,
                "render_lag_pct": null,
                "tctl_c": null
            })
        );
        assert_eq!(qa_summary(&bare), "");
        // Duration falls back to outputTimecode when outputDuration is absent.
        let tc = take_qa_from(
            &serde_json::json!({"responseData": {"outputTimecode": "01:02:03.500"}}),
            &serde_json::json!({"responseData": {"renderSkippedFrames": 0, "renderTotalFrames": 0}}),
            Some(45.0),
        );
        assert_eq!(tc["duration_ms"], 3_723_500);
        assert!(tc["render_lag_pct"].is_null(), "0 total frames -> null lag");
        // responseData-less objects are accepted directly.
        let direct = take_qa_from(
            &serde_json::json!({"outputDuration": 1000}),
            &serde_json::json!({"outputSkippedFrames": 0, "outputTotalFrames": 60}),
            Some(40.0),
        );
        assert_eq!(direct["duration_ms"], 1000);
        assert_eq!(direct["total_frames"], 60);
    }

    #[test]
    fn uri_list_line_encodes_file_uris() {
        assert_eq!(
            uri_list_line(Path::new("/home/user/Videos/OBS-Rust/clip.mp4")),
            "file:///home/user/Videos/OBS-Rust/clip.mp4\r\n"
        );
        assert_eq!(
            uri_list_line(Path::new(
                "/home/user/Videos/OBS-Rust/Replay 2027-01-02 09-00-00.mp4"
            )),
            "file:///home/user/Videos/OBS-Rust/Replay%202027-01-02%2009-00-00.mp4\r\n"
        );
        assert_eq!(
            uri_list_line(Path::new("rel/clip.gif")),
            "file:///rel/clip.gif\r\n"
        );
    }

    #[test]
    fn clip_action_args_cover_all_ops() {
        let v = |body: serde_json::Value| clip_action_args(&body);
        assert_eq!(v(serde_json::json!({"op": "list"})).unwrap(), vec!["list"]);
        assert_eq!(
            v(serde_json::json!({"op": "bundle", "path": "clip.mkv"})).unwrap(),
            vec!["bundle", "clip.mkv"]
        );
        assert_eq!(
            v(serde_json::json!({"op": "bundle", "path": "clip.mkv", "vertical": true})).unwrap(),
            vec!["bundle", "clip.mkv", "--vertical"]
        );
        assert_eq!(
            v(serde_json::json!({"op": "captions", "path": "clip.mkv", "burn": true})).unwrap(),
            vec!["captions", "clip.mkv", "--burn"]
        );
        assert_eq!(
            v(serde_json::json!({
                "op": "captions",
                "path": "clip.mkv",
                "burn": "true",
                "model": "/models/ggml.bin"
            }))
            .unwrap(),
            vec![
                "captions",
                "clip.mkv",
                "--burn",
                "--model",
                "/models/ggml.bin"
            ]
        );
        assert_eq!(
            v(serde_json::json!({"op": "autocut", "path": "clip.mkv", "web": true})).unwrap(),
            vec!["autocut", "clip.mkv", "--web"]
        );
        assert_eq!(
            v(serde_json::json!({"op": "web", "path": "clip.mkv", "res": "1920x1080"})).unwrap(),
            vec!["web", "clip.mkv", "--res", "1920x1080"]
        );
        assert_eq!(
            v(serde_json::json!({"op": "web", "path": "clip.mkv", "res": 1080})).unwrap(),
            vec!["web", "clip.mkv", "--res", "1080"]
        );
        assert_eq!(
            v(serde_json::json!({
                "op": "web",
                "path": "clip.mkv",
                "max_mb": 8,
                "copy": true
            }))
            .unwrap(),
            vec!["web", "clip.mkv", "--max-mb", "8", "--copy"]
        );
        assert_eq!(
            v(serde_json::json!({
                "op": "gif",
                "path": "clip.mkv",
                "fps": 12,
                "width": 640,
                "start": "00:01",
                "end": "00:04",
                "copy": true
            }))
            .unwrap(),
            vec![
                "gif", "clip.mkv", "--fps", "12", "--width", "640", "--start", "00:01", "--end",
                "00:04", "--copy"
            ]
        );
        assert_eq!(
            v(serde_json::json!({"op": "replay_quick"})).unwrap(),
            vec!["replay_quick"]
        );
        assert_eq!(
            v(serde_json::json!({
                "op": "replay_quick",
                "last": 20,
                "max_mb": 8,
                "copy": true
            }))
            .unwrap(),
            vec!["replay_quick", "--last", "20", "--max-mb", "8", "--copy"]
        );
        assert_eq!(
            v(serde_json::json!({
                "op": "trim",
                "path": "clip.mkv",
                "start": "00:00",
                "end": "00:30",
                "web": true
            }))
            .unwrap(),
            vec!["trim", "clip.mkv", "00:00", "00:30", "--web"]
        );
        assert_eq!(
            v(serde_json::json!({"op": "blur", "path": "clip.mkv", "region": "1:2:3:4"})).unwrap(),
            vec!["blur", "clip.mkv", "1:2:3:4"]
        );
        assert!(v(serde_json::json!({"op": "bundle"})).is_err());
        assert!(v(serde_json::json!({"op": "captions"})).is_err());
        assert!(v(serde_json::json!({"op": "gif"})).is_err());
        assert!(v(serde_json::json!({"op": "nope"})).is_err());
        assert!(v(serde_json::json!({"op": "blur", "path": "a.mkv"})).is_err());
        assert!(v(serde_json::json!({"op": "trim", "path": "a.mkv"})).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn whisper_ready_needs_binary_and_model() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!(
            "obs-rust-lib-whisper-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bin_dir = root.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let model = root.join("ggml-base.bin");
        std::fs::write(&model, b"model").unwrap();
        let model_s = model.display().to_string();
        let dirs = vec![bin_dir.clone()];

        // Model present but no whisper binary -> not ready.
        assert!(!whisper_ready_from(None, None, Some(&model_s), None, &dirs));

        // Binary present but no model -> not ready.
        let bin = bin_dir.join("whisper-cli");
        std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!whisper_ready_from(None, None, None, None, &dirs));

        // Model path that does not exist -> not ready.
        assert!(!whisper_ready_from(
            None,
            None,
            Some("/nonexistent/ggml.bin"),
            None,
            &dirs
        ));

        // Binary via config + model via env -> ready.
        assert!(whisper_ready_from(
            None,
            Some(&bin.display().to_string()),
            Some(&model_s),
            None,
            &dirs
        ));

        // Model via config fallback -> ready.
        assert!(whisper_ready_from(
            Some("whisper-cli"),
            None,
            None,
            Some(&model_s),
            &dirs
        ));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn zoom_guard_blocks_while_recording() {
        assert!(zoom_blocked_while_recording(false).is_ok());
        let err = zoom_blocked_while_recording(true).unwrap_err();
        assert_eq!(
            err,
            "Stop recording before changing OBS text scale (restarts OBS)"
        );
    }

    #[test]
    fn universal_zoom_guard_uses_best_effort_recording_status() {
        assert!(zoom_guard_from_status(Some(false)).is_ok());
        assert!(zoom_guard_from_status(None).is_ok());
        let err = zoom_guard_from_status(Some(true)).unwrap_err();
        assert_eq!(
            err,
            "Stop recording before changing OBS text scale (restarts OBS)"
        );
    }

    #[test]
    fn live_theme_zoom_upserts_font_base_value_without_restart() {
        let dir = std::env::temp_dir().join(format!("obs-live-zoom-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let themes = dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(
            dir.join("user.ini"),
            "[Appearance]\nFontScale=10\nAutoReload=true\nTheme=com.obsproject.Yami.CyanHUD\n",
        )
        .unwrap();
        let theme = themes.join("CyanHUD.ovt");
        std::fs::write(
            &theme,
            "@OBSThemeVars {\n    --grey1: #5f808d;\n    --font_base_value: 13;\n}\n\nQMainWindow { color: var(--text); }\n",
        )
        .unwrap();
        assert_eq!(
            zoom_theme_filename_from_id("com.obsproject.Yami.CyanHUD").as_deref(),
            Some("CyanHUD.ovt")
        );
        assert_eq!(zoom_theme_filename_from_id("../../etc/passwd"), None);
        assert_eq!(
            zoom_active_theme_path(&dir, "[Appearance]\nTheme=com.obsproject.Yami.CyanHUD\n"),
            theme
        );
        assert!(zoom_auto_reload_enabled("[Appearance]\nAutoReload=true\n"));
        assert!(!zoom_auto_reload_enabled(
            "[Appearance]\nAutoReload=false\n"
        ));
        assert_eq!(effective_font_scale_in(&dir), 13);

        // Live write updates the theme override in place, no duplicate.
        let msg = zoom_live_write_in(&dir, "+").unwrap();
        assert_eq!(msg, "OBS font scale 13 -> 14 (140%)");
        let out = std::fs::read_to_string(&theme).unwrap();
        assert_eq!(out.matches("--font_base_value:").count(), 1);
        assert!(out.contains("    --font_base_value: 14;\n"), "{out}");
        assert!(out.contains("--grey1: #5f808d;"));
        assert!(out.contains("QMainWindow { color: var(--text); }"));
        assert_eq!(effective_font_scale_in(&dir), 14);
        assert_eq!(
            zoom_live_write_in(&dir, "14").unwrap(),
            "FontScale already 14"
        );
        assert_eq!(
            zoom_live_write_in(&dir, "reset").unwrap(),
            "OBS font scale 14 -> 10 (100%)"
        );
        assert_eq!(zoom_target_scale("+", 16).unwrap(), 16);
        assert_eq!(zoom_target_scale("-", 8).unwrap(), 8);
        assert!(zoom_target_scale("bogus", 10).is_err());

        // Theme without @OBSThemeVars is an error (never silently restarts).
        let bad = themes.join("Broken.ovt");
        std::fs::write(&bad, "QWidget { color: red; }\n").unwrap();
        assert!(zoom_apply_theme_scale(&bad, 12)
            .unwrap_err()
            .contains("no @OBSThemeVars"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rec_state_sync_writes_obs_rec_state() {
        assert_eq!(rec_state_for_action("StartRecord"), Some("rec"));
        assert_eq!(rec_state_for_action("StopRecord"), Some("idle"));
        assert_eq!(rec_state_for_action("ToggleRecordPause"), None);
        let dir = std::env::temp_dir().join(format!("obs-rec-state-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_rec_state_in(&dir, "rec");
        assert_eq!(
            std::fs::read_to_string(dir.join("obs-rec.state")).unwrap(),
            "rec\n"
        );
        write_rec_state_in(&dir, "idle");
        assert_eq!(
            std::fs::read_to_string(dir.join("obs-rec.state")).unwrap(),
            "idle\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rec_state_sync_start_stop_and_failed_start() {
        let dir = std::env::temp_dir().join(format!("obs-rec-sync-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = || std::fs::read_to_string(dir.join("obs-rec.state")).unwrap();

        // Successful start writes "rec\n" (creating the state dir).
        assert_eq!(sync_rec_state_in(&dir, "StartRecord", true), Some("rec"));
        assert_eq!(state(), "rec\n");

        // Successful stop writes "idle\n".
        assert_eq!(sync_rec_state_in(&dir, "StopRecord", true), Some("idle"));
        assert_eq!(state(), "idle\n");

        // Failed start must NOT write "rec": state stays "idle".
        assert_eq!(sync_rec_state_in(&dir, "StartRecord", false), None);
        assert_eq!(state(), "idle\n");

        // A failed start while already recording must keep "rec".
        assert_eq!(sync_rec_state_in(&dir, "StartRecord", true), Some("rec"));
        assert_eq!(sync_rec_state_in(&dir, "StartRecord", false), None);
        assert_eq!(state(), "rec\n");

        // Failed stop keeps "rec"; pause / unknown actions never touch it.
        assert_eq!(sync_rec_state_in(&dir, "StopRecord", false), None);
        assert_eq!(state(), "rec\n");
        assert_eq!(sync_rec_state_in(&dir, "ToggleRecordPause", true), None);
        assert_eq!(sync_rec_state_in(&dir, "bogus", true), None);
        assert_eq!(state(), "rec\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chapters_md_confinement_allows_only_markdown_in_videos_dir() {
        let base =
            std::env::temp_dir().join(format!("obs-chapters-confine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let videos = base.join("videos");
        std::fs::create_dir_all(&videos).unwrap();
        std::fs::write(videos.join("clip-chapters.md"), "# Chapters\n").unwrap();
        std::fs::write(videos.join("notes.txt"), "nope").unwrap();
        std::fs::write(base.join("escape.md"), "# escape\n").unwrap();

        // The HUD chapters viewer confines to videos_dir with the md extension.
        let ok = confine_to_videos_dir_in(
            &videos,
            &videos.join("clip-chapters.md").display().to_string(),
            &["md"],
        )
        .unwrap();
        assert_eq!(
            ok,
            std::fs::canonicalize(videos.join("clip-chapters.md")).unwrap()
        );
        let err = confine_to_videos_dir_in(
            &videos,
            &videos.join("notes.txt").display().to_string(),
            &["md"],
        )
        .unwrap_err();
        assert!(err.contains("extension not allowed"), "{err}");
        let err = confine_to_videos_dir_in(
            &videos,
            &base.join("escape.md").display().to_string(),
            &["md"],
        )
        .unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn repair_offline_messages_are_clean() {
        assert_eq!(
            repair_offline_message(false),
            "OBS is not running — click LAUNCH OBS first"
        );
        assert_eq!(
            repair_offline_message(true),
            "Portal reconnected; click LAUNCH OBS to pick your display"
        );
        assert!(!repair_offline_message(false).contains("os error 111"));
    }

    #[test]
    fn demo_dnd_state_machine_arms_on_demo_start_and_never_clobbers_user_dnd() {
        let armed = AtomicBool::new(false);
        // Start with demo -> arms and enables DND.
        let step = update_demo_dnd_state(&armed, true, "StartRecord");
        assert_eq!(step.dnd, Some(true));
        assert!(step.armed_after);
        assert!(armed.load(Ordering::SeqCst));

        // User unchecks demo mid-recording; stop still restores DND & disarms
        // because the marker proves WE armed DND.
        let step = update_demo_dnd_state(&armed, false, "StopRecord");
        assert_eq!(step.dnd, Some(false));
        assert!(!step.armed_after);
        assert!(!armed.load(Ordering::SeqCst));

        // Stop without ever arming must NOT pull user-enabled DND.
        let step = update_demo_dnd_state(&armed, false, "StopRecord");
        assert_eq!(step.dnd, None);
        assert!(!step.armed_after);
        assert!(!armed.load(Ordering::SeqCst));

        // Pause transitions leave the armed state untouched.
        let step = demo_dnd_step(false, true, "ToggleRecordPause");
        assert_eq!(step.dnd, None);
        assert!(!step.armed_after);

        // Start without demo does not arm or touch DND.
        let step = demo_dnd_step(false, false, "StartRecord");
        assert_eq!(step.dnd, None);
        assert!(!step.armed_after);
    }

    #[test]
    fn demo_dnd_marker_file_is_cross_surface_and_non_clobbering() {
        let root =
            std::env::temp_dir().join(format!("obs-demo-dnd-marker-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let marker = root.join("obs-rust-omarchy/demo-dnd.active");

        // Stop without marker: never touches DND (user may have enabled it).
        assert_eq!(demo_dnd_apply_in(&marker, false, "StopRecord"), None);
        assert!(!demo_dnd_marker_exists_in(&marker));

        // Demo start creates the marker and enables DND.
        assert_eq!(demo_dnd_apply_in(&marker, true, "StartRecord"), Some(true));
        assert!(demo_dnd_marker_exists_in(&marker));

        // Another surface (demo=false on stop) sees the marker and restores.
        assert_eq!(demo_dnd_apply_in(&marker, false, "StopRecord"), Some(false));
        assert!(!demo_dnd_marker_exists_in(&marker));

        // Second stop without marker is a no-op (non-clobbering).
        assert_eq!(demo_dnd_apply_in(&marker, false, "StopRecord"), None);

        // Pause never creates/removes the marker.
        assert_eq!(demo_dnd_apply_in(&marker, true, "ToggleRecordPause"), None);
        assert!(!demo_dnd_marker_exists_in(&marker));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn portal_repair_reports_restart_accurately_without_double_check() {
        let stale = PortalStatus {
            portal_pid: Some(100),
            portal_start: Some(10),
            pipewire_pid: Some(200),
            pipewire_start: Some(20),
        };
        let fresh = PortalStatus {
            portal_pid: Some(300),
            portal_start: Some(30),
            pipewire_pid: Some(200),
            pipewire_start: Some(20),
        };
        assert!(stale.stale());
        assert!(!fresh.stale());

        // Pre-restart snapshot stays `before`; the restart is reported true.
        let outcome = repair_portal_with(stale.clone(), true, || Ok(true), || fresh.clone());
        assert!(outcome.before.stale());
        assert!(!outcome.after.stale());
        assert!(outcome.restarted);
        assert!(outcome.restart_error.is_none());

        // Restart requested but portal was already fresh -> false.
        let outcome = repair_portal_with(fresh.clone(), true, || Ok(false), || fresh.clone());
        assert!(!outcome.restarted);

        // Restart error is surfaced without claiming success.
        let outcome =
            repair_portal_with(stale.clone(), true, || Err("boom".into()), || stale.clone());
        assert!(!outcome.restarted);
        assert_eq!(outcome.restart_error.as_deref(), Some("boom"));

        // restart_portal=false never calls the restart closure.
        let outcome = repair_portal_with(
            stale,
            false,
            || panic!("restart must not run"),
            || fresh.clone(),
        );
        assert!(!outcome.restarted);
        assert_eq!(outcome.after, fresh);
    }

    #[test]
    fn status_telemetry_matches_hud_schema() {
        let snap = attach_status_telemetry(
            state_snapshot_offline(false, None),
            vec![
                serde_json::json!({"name": "Mic/Aux", "kind": "pulse_input_capture", "muted": true}),
            ],
            Some(42.5),
            "HUD_Game",
            "hevc_ffmpeg_vaapi_tex",
            true,
        );
        assert_eq!(snap["audio"][0]["name"], "Mic/Aux");
        assert_eq!(snap["disk_free_gb"], 42.5);
        assert_eq!(snap["disk_low"], false);
        assert_eq!(snap["profile"], "HUD_Game");
        assert_eq!(snap["encoder"], "hevc_ffmpeg_vaapi_tex");
        assert_eq!(snap["whisper_ready"], true);
        let low = attach_status_telemetry(
            state_snapshot_offline(false, None),
            Vec::new(),
            Some(9.9),
            "",
            "none",
            false,
        );
        assert_eq!(low["disk_low"], true);
        assert_eq!(low["whisper_ready"], false);
        let unknown = attach_status_telemetry(
            state_snapshot_offline(false, None),
            Vec::new(),
            None,
            "",
            "none",
            false,
        );
        assert_eq!(unknown["disk_free_gb"], serde_json::Value::Null);
        assert_eq!(unknown["disk_low"], false);
    }

    #[test]
    fn profile_and_encoder_helpers_parse_basic_ini_and_dir_names() {
        let basic = "[SimpleOutput]\nRecEncoder=x264\n[AdvOut]\nRecEncoder=hevc_ffmpeg_vaapi_tex\n";
        assert_eq!(
            encoder_from_basic_ini(basic).as_deref(),
            Some("hevc_ffmpeg_vaapi_tex")
        );
        assert_eq!(
            encoder_from_basic_ini("[SimpleOutput]\nRecEncoder=obs_x264\n").as_deref(),
            Some("obs_x264")
        );
        assert_eq!(encoder_from_basic_ini("[AdvOut]\nRecEncoder=\n"), None);
        assert_eq!(
            profile_name_from_dir(Path::new("/x/basic/profiles/HUD_Game")),
            "HUD_Game"
        );
        assert_eq!(profile_name_from_dir(Path::new("/")), "");

        let root = std::env::temp_dir().join(format!("obs-profile-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("basic/profiles/HUD_Game")).unwrap();
        std::fs::create_dir_all(root.join("basic/profiles/Untitled")).unwrap();
        std::fs::write(root.join("user.ini"), "[Basic]\nProfileDir=HUD_Game\n").unwrap();
        std::fs::write(root.join("basic/profiles/HUD_Game/basic.ini"), basic).unwrap();
        assert_eq!(
            profile_dir_in(&root),
            Some(root.join("basic/profiles/HUD_Game"))
        );
        let dir = profile_dir_in(&root).unwrap();
        let enc = encoder_from_basic_ini(&std::fs::read_to_string(dir.join("basic.ini")).unwrap());
        assert_eq!(enc.as_deref(), Some("hevc_ffmpeg_vaapi_tex"));

        // Fallback to the newest profile dir when ProfileDir is missing.
        std::fs::write(root.join("user.ini"), "[Basic]\nProfileDir=Nope\n").unwrap();
        assert_eq!(
            profile_dir_in(&root),
            Some(root.join("basic/profiles/Untitled"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn confine_to_videos_dir_guards_traversal_outside_and_extensions() {
        let base = std::env::temp_dir().join(format!("obs-confine-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let videos = base.join("videos");
        std::fs::create_dir_all(videos.join("sub")).unwrap();
        std::fs::write(videos.join("clip.png"), b"png").unwrap();
        std::fs::write(videos.join("PHOTO.PNG"), b"png").unwrap();
        std::fs::write(videos.join("notes.txt"), b"txt").unwrap();
        std::fs::write(videos.join("sub/deep.jpg"), b"jpg").unwrap();
        std::fs::write(base.join("escape.png"), b"png").unwrap();
        let exts = ["png", "jpg", "jpeg", "webp"];

        // Valid file in the temp videos dir returns its canonical path.
        let ok = confine_to_videos_dir_in(
            &videos,
            &videos.join("clip.png").display().to_string(),
            &exts,
        )
        .unwrap();
        assert_eq!(ok, std::fs::canonicalize(videos.join("clip.png")).unwrap());
        // Extension matching is case-insensitive.
        assert!(confine_to_videos_dir_in(
            &videos,
            &videos.join("PHOTO.PNG").display().to_string(),
            &exts
        )
        .is_ok());
        // A file in a subdirectory of the videos dir is allowed.
        assert!(confine_to_videos_dir_in(
            &videos,
            &videos.join("sub/deep.jpg").display().to_string(),
            &exts
        )
        .is_ok());
        // Leading dots in allowed_exts are tolerated.
        assert!(confine_to_videos_dir_in(
            &videos,
            &videos.join("clip.png").display().to_string(),
            &[".png"]
        )
        .is_ok());

        // `..` traversal out of the videos dir is rejected.
        let err = confine_to_videos_dir_in(
            &videos,
            &format!("{}/../escape.png", videos.display()),
            &exts,
        )
        .unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");
        let trav = videos.join("sub/../../escape.png").display().to_string();
        let err = confine_to_videos_dir_in(&videos, &trav, &exts).unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");

        // An outside absolute path (even with an allowed extension) is rejected.
        let err = confine_to_videos_dir_in(
            &videos,
            &base.join("escape.png").display().to_string(),
            &exts,
        )
        .unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");
        let err = confine_to_videos_dir_in(&videos, "/etc/passwd", &exts).unwrap_err();
        assert!(err.contains("outside videos dir"), "{err}");

        // Disallowed extension and missing files are rejected.
        let err = confine_to_videos_dir_in(
            &videos,
            &videos.join("notes.txt").display().to_string(),
            &exts,
        )
        .unwrap_err();
        assert!(err.contains("extension not allowed"), "{err}");
        let miss = videos.join("missing.png").display().to_string();
        let err = confine_to_videos_dir_in(&videos, &miss, &exts).unwrap_err();
        assert!(err.contains("file not found"), "{err}");
        assert!(confine_to_videos_dir_in(&videos, "   ", &exts).is_err());
        // A directory never passes the extension check.
        assert!(confine_to_videos_dir_in(&videos, &videos.display().to_string(), &exts).is_err());

        // A symlink inside videos_dir pointing outside is rejected.
        #[cfg(unix)]
        {
            let link = videos.join("link.png");
            std::os::unix::fs::symlink(base.join("escape.png"), &link).unwrap();
            let err =
                confine_to_videos_dir_in(&videos, &link.display().to_string(), &exts).unwrap_err();
            assert!(err.contains("outside videos dir"), "{err}");
        }

        // The public wrapper applies the same guard against the live videos_dir().
        assert!(confine_to_videos_dir("/etc/passwd", &exts).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ini_set_updates_keys_without_disturbing_other_lines() {
        let ini = "[General]\nName=HUD Game\n\n[AdvOut]\nRecEncoder=none\nRecFormat2=mp4\n\n[Video]\nBaseCX=2560\n";
        let out = ini_set(ini, "AdvOut", "RecEncoder", "hevc_ffmpeg_vaapi_tex");
        assert!(out.contains("RecEncoder=hevc_ffmpeg_vaapi_tex\n"));
        assert!(!out.contains("RecEncoder=none"));
        assert_eq!(
            ini_get(&out, "AdvOut", "RecEncoder").as_deref(),
            Some("hevc_ffmpeg_vaapi_tex")
        );
        assert!(out.contains("[Video]\nBaseCX=2560\n"));

        // An existing key keeps its position in the section.
        let out = ini_set(&out, "AdvOut", "RecFormat2", "mkv");
        assert!(out.find("RecEncoder=").unwrap() < out.find("RecFormat2=mkv").unwrap());

        // A new key is appended to its section, not to the file tail.
        let out = ini_set(&out, "AdvOut", "RecFilePath", "/v");
        assert!(out.contains("RecFormat2=mkv\nRecFilePath=/v\n\n[Video]"));

        // A missing section is appended at the end.
        let out = ini_set(&out, "Output", "Mode", "Advanced");
        assert!(out.ends_with("\n[Output]\nMode=Advanced\n"));

        // Empty text creates the section.
        assert_eq!(
            ini_set("", "Basic", "ProfileDir", "HUD_Game"),
            "[Basic]\nProfileDir=HUD_Game\n"
        );

        // Keys that merely share a prefix are left alone.
        let out = ini_set("[AdvOut]\nEncoder=obs_x264\n", "AdvOut", "Rec", "x");
        assert!(out.contains("Encoder=obs_x264"));
        assert!(out.contains("Rec=x"));
    }

    fn apply_profile_fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("obs-apply-profile-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cfg = root.join("obs-config");
        let videos = root.join("videos");
        let pdir = cfg.join("basic/profiles/HUD_Game");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::create_dir_all(&videos).unwrap();
        std::fs::write(
            cfg.join("user.ini"),
            "[General]\nFirstRun=true\n\n[Basic]\nProfileDir=HUD_Game\n",
        )
        .unwrap();
        std::fs::write(
            pdir.join("basic.ini"),
            "[General]\nName=HUD Game\n\n[Output]\nMode=Simple\n\n[SimpleOutput]\nFilePath=/old\nRecFormat2=hybrid_mp4\nRecEncoder=x264\n\n[AdvOut]\nEncoder=obs_x264\nRecFormat2=hybrid_mp4\nRecFilePath=/old\nRecEncoder=none\n\n[Video]\nBaseCX=2560\n",
        )
        .unwrap();
        std::fs::write(
            pdir.join("recordEncoder.json"),
            "{\"vaapi_device\":\"/dev/dri/renderD128\",\"profile\":\"main\",\"bitrate\":6000}",
        )
        .unwrap();
        (cfg, videos, root)
    }

    fn json_strings(v: &serde_json::Value, key: &str) -> Vec<String> {
        v[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn apply_profile_dry_run_plans_without_writing() {
        let (cfg, videos, root) = apply_profile_fixture("dry");
        let pdir = cfg.join("basic/profiles/HUD_Game");
        let basic_path = pdir.join("basic.ini");
        let rec_path = pdir.join("recordEncoder.json");
        let before_basic = std::fs::read_to_string(&basic_path).unwrap();
        let before_rec = std::fs::read_to_string(&rec_path).unwrap();

        // Empty preset defaults to x264-1080.
        let v = apply_profile_in(&cfg, &videos, "", true, false, 1_700_000_000).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["dry_run"], true);
        assert_eq!(v["preset"], "x264-1080");
        assert_eq!(v["color_format"], "NV12");
        assert_eq!(v["obs_running"], false);
        assert_eq!(v["profile_dir"], pdir.display().to_string());
        assert_eq!(
            json_strings(&v, "updated_files"),
            vec![
                basic_path.display().to_string(),
                rec_path.display().to_string()
            ]
        );
        let backups = json_strings(&v, "backups");
        assert_eq!(
            backups,
            vec![
                pdir.join("basic.ini.bak-1700000000").display().to_string(),
                pdir.join("recordEncoder.json.bak-1700000000")
                    .display()
                    .to_string()
            ]
        );

        // Nothing was written and no backup file appeared.
        assert_eq!(std::fs::read_to_string(&basic_path).unwrap(), before_basic);
        assert_eq!(std::fs::read_to_string(&rec_path).unwrap(), before_rec);
        assert!(!pdir.join("basic.ini.bak-1700000000").exists());
        assert!(!pdir.join("recordEncoder.json.bak-1700000000").exists());

        // A dry run never fails while OBS is running: it reports the flag.
        let busy =
            apply_profile_in(&cfg, &videos, "vaapi-hevc", true, true, 1_700_000_000).unwrap();
        assert_eq!(busy["ok"], true);
        assert_eq!(busy["dry_run"], true);
        assert_eq!(busy["obs_running"], true);
        assert_eq!(std::fs::read_to_string(&basic_path).unwrap(), before_basic);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_profile_refuses_while_obs_is_running() {
        let (cfg, videos, root) = apply_profile_fixture("guard");
        let pdir = cfg.join("basic/profiles/HUD_Game");
        let basic_path = pdir.join("basic.ini");
        let rec_path = pdir.join("recordEncoder.json");
        let before_basic = std::fs::read_to_string(&basic_path).unwrap();
        let before_rec = std::fs::read_to_string(&rec_path).unwrap();

        let err =
            apply_profile_in(&cfg, &videos, "vaapi-hevc", false, true, 1_700_000_000).unwrap_err();
        assert_eq!(err, "Close OBS before applying encoder profile");
        assert_eq!(err, OBS_RUNNING_APPLY_ERR);
        assert_eq!(std::fs::read_to_string(&basic_path).unwrap(), before_basic);
        assert_eq!(std::fs::read_to_string(&rec_path).unwrap(), before_rec);
        assert!(!pdir.join("basic.ini.bak-1700000000").exists());
        assert!(!pdir.join("recordEncoder.json.bak-1700000000").exists());

        // Unknown presets are rejected before any filesystem work.
        let err = apply_profile_in(
            Path::new("/nonexistent-obs-config"),
            Path::new("/nonexistent-videos"),
            "bogus",
            false,
            false,
            1,
        )
        .unwrap_err();
        assert!(err.contains("unknown preset"), "{err}");
        assert_eq!(normalize_preset("").unwrap(), "x264-1080");
        assert_eq!(normalize_preset(" VAAPI-HEVC ").unwrap(), "vaapi-hevc");
        assert_eq!(normalize_preset("vaapi-h264").unwrap(), "vaapi-h264");
        assert_eq!(normalize_preset("nvenc").unwrap(), "nvenc");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_profile_writes_backups_and_integer_hevc_profile() {
        let (cfg, videos, root) = apply_profile_fixture("write");
        let pdir = cfg.join("basic/profiles/HUD_Game");
        let basic_path = pdir.join("basic.ini");
        let rec_path = pdir.join("recordEncoder.json");
        let before_basic = std::fs::read_to_string(&basic_path).unwrap();
        let before_rec = std::fs::read_to_string(&rec_path).unwrap();

        let v = apply_profile_in(&cfg, &videos, "vaapi-hevc", false, false, 1_700_000_000).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["dry_run"], false);
        assert_eq!(v["preset"], "vaapi-hevc");
        assert_eq!(v["profile_dir"], pdir.display().to_string());
        assert_eq!(v["obs_running"], false);
        assert_eq!(
            json_strings(&v, "updated_files"),
            vec![
                basic_path.display().to_string(),
                rec_path.display().to_string()
            ]
        );
        assert_eq!(
            json_strings(&v, "backups"),
            vec![
                pdir.join("basic.ini.bak-1700000000").display().to_string(),
                pdir.join("recordEncoder.json.bak-1700000000")
                    .display()
                    .to_string()
            ]
        );

        // Backups hold the exact pre-write contents.
        assert_eq!(
            std::fs::read_to_string(pdir.join("basic.ini.bak-1700000000")).unwrap(),
            before_basic
        );
        assert_eq!(
            std::fs::read_to_string(pdir.join("recordEncoder.json.bak-1700000000")).unwrap(),
            before_rec
        );

        // basic.ini: Advanced output, VAAPI HEVC read encoder, MKV, videos dir.
        let basic = std::fs::read_to_string(&basic_path).unwrap();
        assert_eq!(
            ini_get(&basic, "Output", "Mode").as_deref(),
            Some("Advanced")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "Encoder").as_deref(),
            Some("ffmpeg_vaapi_tex")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecEncoder").as_deref(),
            Some("hevc_ffmpeg_vaapi_tex")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecFormat2").as_deref(),
            Some("mkv")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecFilePath").map(PathBuf::from),
            Some(videos.clone())
        );
        assert_eq!(
            ini_get(&basic, "SimpleOutput", "RecFormat2").as_deref(),
            Some("mkv")
        );
        assert!(basic.contains("[Video]\nBaseCX=2560"));
        assert_eq!(
            ini_get(&basic, "Video", "ColorFormat").as_deref(),
            Some("P010")
        );

        // recordEncoder.json: integer "profile": 2 (Main10), CQP 20 constant
        // quality, 2 s keyint, 0 B-frames, MKV path is in basic.ini.
        let raw = std::fs::read_to_string(&rec_path).unwrap();
        let rec: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(
            rec["profile"].is_i64(),
            "profile must be an integer, got {}",
            rec["profile"]
        );
        assert_eq!(rec["profile"], 2);
        assert_eq!(rec["rate_control"], "CQP");
        assert_eq!(rec["qp"], 20);
        assert!(rec.get("bitrate").is_none(), "{raw}");
        assert!(rec.get("maxrate").is_none(), "{raw}");
        assert_eq!(rec["keyint_sec"], 2);
        assert_eq!(rec["bframes"], 0);
        assert!(rec["vaapi_device"].as_str().is_some_and(|d| !d.is_empty()));
        assert!(raw.contains("\"profile\":2"), "{raw}");
        assert!(!raw.contains("\"profile\":\""), "{raw}");

        // A second run is a no-op: nothing updated, no extra backups.
        let again =
            apply_profile_in(&cfg, &videos, "vaapi-hevc", false, false, 1_700_000_001).unwrap();
        assert_eq!(again["ok"], true);
        assert!(json_strings(&again, "updated_files").is_empty());
        assert!(json_strings(&again, "backups").is_empty());
        assert_eq!(std::fs::read_to_string(&basic_path).unwrap(), basic);
        assert!(!pdir.join("basic.ini.bak-1700000001").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_profile_vaapi_hevc_main10_cqp_20_p010() {
        let (cfg, videos, root) = apply_profile_fixture("main10");
        let v = apply_profile_in(&cfg, &videos, "vaapi-hevc", false, false, 1_700_000_000).unwrap();
        assert_eq!(v["preset"], "vaapi-hevc");
        assert_eq!(v["color_format"], "P010");
        assert_eq!(v["record_encoder"]["rate_control"], "CQP");
        assert_eq!(v["record_encoder"]["qp"], 20);
        assert!(v["record_encoder"]["profile"].is_i64());
        assert_eq!(v["record_encoder"]["profile"], 2);
        let pdir = cfg.join("basic/profiles/HUD_Game");
        let basic = std::fs::read_to_string(pdir.join("basic.ini")).unwrap();
        assert_eq!(
            ini_get(&basic, "Video", "ColorFormat").as_deref(),
            Some("P010")
        );
        let raw = std::fs::read_to_string(pdir.join("recordEncoder.json")).unwrap();
        let rec: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(rec["rate_control"], "CQP");
        assert_eq!(rec["qp"], 20);
        assert!(rec["profile"].is_i64(), "profile must be integer: {raw}");
        assert_eq!(rec["profile"], 2);
        assert_eq!(rec["keyint_sec"], 2);
        assert_eq!(rec["bframes"], 0);
        assert!(raw.contains("\"profile\":2"), "{raw}");
        assert!(!raw.contains("\"profile\":\"main10\""), "{raw}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_profile_presets_cover_vaapi_h264_and_nvenc() {
        for (preset, encoder) in [("vaapi-h264", "ffmpeg_vaapi_tex"), ("nvenc", "jim_nvenc")] {
            let (cfg, videos, root) = apply_profile_fixture(preset);
            let v = apply_profile_in(&cfg, &videos, preset, false, false, 1_700_000_000).unwrap();
            assert_eq!(v["preset"], preset);
            let pdir = cfg.join("basic/profiles/HUD_Game");
            let basic = std::fs::read_to_string(pdir.join("basic.ini")).unwrap();
            assert_eq!(
                ini_get(&basic, "AdvOut", "RecEncoder").as_deref(),
                Some(encoder)
            );
            assert_eq!(
                ini_get(&basic, "Output", "Mode").as_deref(),
                Some("Advanced")
            );
            assert_eq!(
                ini_get(&basic, "AdvOut", "RecFormat2").as_deref(),
                Some("mkv")
            );
            assert_eq!(
                ini_get(&basic, "Video", "ColorFormat").as_deref(),
                Some("NV12")
            );
            let rec: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(pdir.join("recordEncoder.json")).unwrap(),
            )
            .unwrap();
            if preset == "vaapi-h264" {
                assert_eq!(rec["rate_control"], "CBR");
                assert_eq!(rec["bitrate"], 30000);
                assert_eq!(rec["maxrate"], 30000);
                assert_eq!(rec["keyint_sec"], 2);
                assert_eq!(rec["bframes"], 0);
                assert!(
                    rec.get("profile").is_none(),
                    "H.264 preset must not pin the HEVC profile enum"
                );
            } else {
                assert_eq!(rec["rate_control"], "CQP");
                assert_eq!(rec["cqp"], 18);
                assert_eq!(rec["keyint_sec"], 2);
                assert!(rec["vaapi_device"].is_null());
            }
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn normalize_preset_accepts_x264_presets_and_error_lists_all_presets() {
        assert_eq!(DEFAULT_PROFILE_PRESET, "x264-1080");
        assert!(PROFILE_PRESETS.contains(&DEFAULT_PROFILE_PRESET));
        assert_eq!(PROFILE_PRESETS.len(), 5);
        assert!(PROFILE_PRESETS.contains(&"x264-1440"));
        assert_eq!(normalize_preset("").unwrap(), "x264-1080");
        assert_eq!(normalize_preset("").unwrap(), DEFAULT_PROFILE_PRESET);
        assert_eq!(normalize_preset(" X264-1080 ").unwrap(), "x264-1080");
        assert_eq!(normalize_preset(" X264-1440 ").unwrap(), "x264-1440");
        assert_eq!(normalize_preset("x264-1440").unwrap(), "x264-1440");
        assert_eq!(normalize_preset(" VAAPI-HEVC ").unwrap(), "vaapi-hevc");
        let err = normalize_preset("bogus").unwrap_err();
        assert!(
            err.contains("use vaapi-hevc|vaapi-h264|nvenc|x264-1080|x264-1440"),
            "{err}"
        );
        assert!(err.contains("default x264-1080"), "{err}");
        for preset in PROFILE_PRESETS {
            assert!(err.contains(preset), "missing {preset} in {err}");
        }
    }

    #[test]
    fn record_encoder_settings_x264_1080_matches_live_shape_and_nv12() {
        let v = record_encoder_settings("x264-1080", Some("/dev/dri/renderD128"));
        assert_eq!(
            v,
            serde_json::json!({
                "rate_control": "CRF",
                "crf": 18,
                "preset": "veryfast",
                "profile": "high",
                "keyint_sec": 2,
                "tune": "",
            })
        );
        assert_eq!(v.as_object().map(|o| o.len()), Some(6));
        assert!(v.get("vaapi_device").is_none());
        assert_eq!(v["profile"], "high");
        assert_eq!(v["tune"], "");
        assert_eq!(preset_encoders("x264-1080"), ("obs_x264", "obs_x264"));
        assert_eq!(preset_color_format("x264-1080"), "NV12");
        assert_eq!(preset_color_format("vaapi-hevc"), "P010");
    }

    #[test]
    fn record_encoder_settings_x264_1440_matches_x264_shape_and_nv12() {
        let v1440 = record_encoder_settings("x264-1440", Some("/dev/dri/renderD128"));
        assert_eq!(
            v1440,
            serde_json::json!({
                "rate_control": "CRF",
                "crf": 18,
                "preset": "veryfast",
                "profile": "high",
                "keyint_sec": 2,
                "tune": "",
            })
        );
        assert_eq!(v1440.as_object().map(|o| o.len()), Some(6));
        assert!(v1440.get("vaapi_device").is_none());
        assert_eq!(
            v1440,
            record_encoder_settings("x264-1080", Some("/dev/dri/renderD128"))
        );
        assert_eq!(preset_encoders("x264-1440"), ("obs_x264", "obs_x264"));
        assert_eq!(preset_color_format("x264-1440"), "NV12");
        // x264-1440 is a desktop preset: no replay buffer default.
        assert_eq!(effective_replay_buffer_secs("x264-1440", None), None);
        assert_eq!(
            effective_replay_buffer_secs("x264-1080", None),
            Some(REPLAY_BUFFER_DEFAULT_SECS)
        );
    }

    #[test]
    fn basic_ini_output_size_for_x264_presets() {
        let ini = "[Output]\nMode=Advanced\n\n[Video]\nBaseCX=2560\nBaseCY=1440\nOutputCX=2560\nOutputCY=1440\nColorFormat=P010\n";
        let out = basic_ini_for_preset(ini, "x264-1080", Path::new("/v/OBS-Rust"), None);
        assert_eq!(ini_get(&out, "Video", "OutputCX").as_deref(), Some("1920"));
        assert_eq!(ini_get(&out, "Video", "OutputCY").as_deref(), Some("1080"));
        assert_eq!(ini_get(&out, "Video", "BaseCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&out, "Video", "BaseCY").as_deref(), Some("1440"));
        assert_eq!(
            ini_get(&out, "Video", "ColorFormat").as_deref(),
            Some("NV12")
        );
        // x264-1440 keeps the output at the base canvas (no rescale).
        let out = basic_ini_for_preset(ini, "x264-1440", Path::new("/v/OBS-Rust"), None);
        assert_eq!(ini_get(&out, "Video", "OutputCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&out, "Video", "OutputCY").as_deref(), Some("1440"));
        assert_eq!(ini_get(&out, "Video", "BaseCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&out, "Video", "BaseCY").as_deref(), Some("1440"));
        assert_eq!(
            ini_get(&out, "Video", "ColorFormat").as_deref(),
            Some("NV12")
        );
        // Switching from a 1080p profile back to x264-1440 restores the base size.
        let scaled = "[Output]\nMode=Advanced\n\n[Video]\nBaseCX=2560\nBaseCY=1440\nOutputCX=1920\nOutputCY=1080\nColorFormat=NV12\n";
        let out = basic_ini_for_preset(scaled, "x264-1440", Path::new("/v/OBS-Rust"), None);
        assert_eq!(ini_get(&out, "Video", "OutputCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&out, "Video", "OutputCY").as_deref(), Some("1440"));
        assert_eq!(ini_get(&out, "Video", "BaseCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&out, "Video", "BaseCY").as_deref(), Some("1440"));
        assert!(ini_get(&out, "AdvOut", "RecRB").is_none());
        assert!(ini_get(&out, "SimpleOutput", "RecRB").is_none());
        for preset in ["vaapi-hevc", "vaapi-h264", "nvenc"] {
            let out = basic_ini_for_preset(ini, preset, Path::new("/v/OBS-Rust"), None);
            assert_eq!(
                ini_get(&out, "Video", "OutputCX").as_deref(),
                Some("2560"),
                "{preset} must leave OutputCX untouched"
            );
            assert_eq!(
                ini_get(&out, "Video", "OutputCY").as_deref(),
                Some("1440"),
                "{preset} must leave OutputCY untouched"
            );
            assert_eq!(ini_get(&out, "Video", "BaseCX").as_deref(), Some("2560"));
        }
        // Absent output size: non-x264 presets must not add it; x264-1080 adds 1080p
        // while x264-1440 adds the 2560x1440 base size, leaving BaseCX/BaseCY alone.
        let bare = "[Output]\nMode=Advanced\n\n[Video]\nBaseCX=2560\nBaseCY=1440\n";
        for preset in ["vaapi-hevc", "vaapi-h264", "nvenc"] {
            let out = basic_ini_for_preset(bare, preset, Path::new("/v/OBS-Rust"), None);
            assert!(ini_get(&out, "Video", "OutputCX").is_none(), "{preset}");
            assert!(ini_get(&out, "Video", "OutputCY").is_none(), "{preset}");
        }
        let out = basic_ini_for_preset(bare, "x264-1080", Path::new("/v/OBS-Rust"), None);
        assert_eq!(ini_get(&out, "Video", "OutputCX").as_deref(), Some("1920"));
        assert_eq!(ini_get(&out, "Video", "OutputCY").as_deref(), Some("1080"));
        assert_eq!(ini_get(&out, "Video", "BaseCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&out, "Video", "BaseCY").as_deref(), Some("1440"));
        let out = basic_ini_for_preset(bare, "x264-1440", Path::new("/v/OBS-Rust"), None);
        assert_eq!(ini_get(&out, "Video", "OutputCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&out, "Video", "OutputCY").as_deref(), Some("1440"));
        assert_eq!(ini_get(&out, "Video", "BaseCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&out, "Video", "BaseCY").as_deref(), Some("1440"));
    }

    #[test]
    fn apply_profile_x264_1080_writes_gameplay_shape_and_is_idempotent() {
        let (cfg, videos, root) = apply_profile_fixture("x264");
        let v = apply_profile_in(&cfg, &videos, "x264-1080", false, false, 1_700_000_000).unwrap();
        assert_eq!(v["preset"], "x264-1080");
        assert_eq!(v["color_format"], "NV12");
        assert_eq!(
            v["record_encoder"],
            serde_json::json!({
                "rate_control": "CRF",
                "crf": 18,
                "preset": "veryfast",
                "profile": "high",
                "keyint_sec": 2,
                "tune": "",
            })
        );
        let pdir = cfg.join("basic/profiles/HUD_Game");
        let basic = std::fs::read_to_string(pdir.join("basic.ini")).unwrap();
        assert_eq!(
            ini_get(&basic, "AdvOut", "Encoder").as_deref(),
            Some("obs_x264")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecEncoder").as_deref(),
            Some("obs_x264")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecFormat2").as_deref(),
            Some("mkv")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecFilePath").map(PathBuf::from),
            Some(videos.clone())
        );
        assert_eq!(
            ini_get(&basic, "Video", "ColorFormat").as_deref(),
            Some("NV12")
        );
        assert_eq!(
            ini_get(&basic, "Video", "OutputCX").as_deref(),
            Some("1920")
        );
        assert_eq!(
            ini_get(&basic, "Video", "OutputCY").as_deref(),
            Some("1080")
        );
        assert_eq!(ini_get(&basic, "Video", "BaseCX").as_deref(), Some("2560"));
        // x264-1080 enables the replay buffer in both output sections.
        for section in ["AdvOut", "SimpleOutput"] {
            assert_eq!(ini_get(&basic, section, "RecRB").as_deref(), Some("true"));
            assert_eq!(ini_get(&basic, section, "RecRBTime").as_deref(), Some("60"));
            assert_eq!(
                ini_get(&basic, section, "RecRBSize").as_deref(),
                Some("1024")
            );
            assert_eq!(
                ini_get(&basic, section, "RecRBPrefix").as_deref(),
                Some("Replay")
            );
        }
        let rec: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(pdir.join("recordEncoder.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(rec["rate_control"], "CRF");
        assert_eq!(rec["crf"], 18);
        assert_eq!(rec["preset"], "veryfast");
        assert_eq!(rec["profile"], "high");
        assert_eq!(rec["keyint_sec"], 2);
        assert_eq!(rec["tune"], "");
        assert!(rec.get("vaapi_device").is_none());

        // A second run is a no-op (nothing updated, no extra backups).
        let again =
            apply_profile_in(&cfg, &videos, "x264-1080", false, false, 1_700_000_001).unwrap();
        assert!(json_strings(&again, "updated_files").is_empty());
        assert!(json_strings(&again, "backups").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_profile_x264_1080_dry_run_is_noop_on_live_style_profile() {
        let root = std::env::temp_dir().join(format!("obs-apply-x264-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cfg = root.join("obs-config");
        let videos = root.join("videos");
        let pdir = cfg.join("basic/profiles/HUD_Game");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::create_dir_all(&videos).unwrap();
        std::fs::write(
            cfg.join("user.ini"),
            "[General]\nFirstRun=false\n\n[Basic]\nProfile=HUD Game\nProfileDir=HUD_Game\n",
        )
        .unwrap();
        let basic = format!(
            "[General]\nName=HUD Game\n\n[Output]\nMode=Advanced\n\n[SimpleOutput]\nFilePath={v}\nRecFormat2=hybrid_mp4\nRecRB=true\nRecRBTime=60\nRecRBSize=1024\nRecRBPrefix=Replay\n\n[AdvOut]\nEncoder=ffmpeg_vaapi_tex\nRecFilePath={v}\nRecFormat2=mkv\nRecEncoder=obs_x264\nRecRB=true\nRecRBTime=60\nRecRBSize=1024\nRecRBPrefix=Replay\n\n[Video]\nBaseCX=2560\nBaseCY=1440\nOutputCX=1920\nOutputCY=1080\nColorFormat=NV12\n",
            v = videos.display()
        );
        let rec = r#"{"rate_control": "CRF", "crf": 18, "preset": "veryfast", "profile": "high", "keyint_sec": 2, "tune": ""}"#;
        std::fs::write(pdir.join("basic.ini"), &basic).unwrap();
        std::fs::write(pdir.join("recordEncoder.json"), rec).unwrap();

        assert!(profile_matches_preset_in(
            &basic,
            rec,
            "x264-1080",
            &videos,
            None
        ));
        let plan =
            apply_profile_in(&cfg, &videos, "x264-1080", true, false, 1_700_000_000).unwrap();
        assert_eq!(plan["preset"], "x264-1080");
        assert_eq!(plan["color_format"], "NV12");
        assert!(json_strings(&plan, "updated_files").is_empty());
        assert!(json_strings(&plan, "backups").is_empty());
        // Files are untouched byte-for-byte.
        assert_eq!(
            std::fs::read_to_string(pdir.join("basic.ini")).unwrap(),
            basic
        );
        assert_eq!(
            std::fs::read_to_string(pdir.join("recordEncoder.json")).unwrap(),
            rec
        );
        // Changing the output size breaks the match.
        let sized_down = basic.replace("OutputCX=1920", "OutputCX=2560");
        assert!(!profile_matches_preset_in(
            &sized_down,
            rec,
            "x264-1080",
            &videos,
            None
        ));
        // A live-style 1080p profile does NOT match x264-1440: the desktop
        // preset must re-plan OutputCX/CY (never an accidental no-op).
        assert!(!profile_matches_preset_in(
            &basic,
            rec,
            "x264-1440",
            &videos,
            None
        ));
        let plan1440 =
            apply_profile_in(&cfg, &videos, "x264-1440", true, false, 1_700_000_000).unwrap();
        assert_eq!(plan1440["preset"], "x264-1440");
        assert_eq!(plan1440["color_format"], "NV12");
        assert_eq!(
            json_strings(&plan1440, "updated_files"),
            vec![pdir.join("basic.ini").display().to_string()]
        );
        assert_eq!(
            json_strings(&plan1440, "backups"),
            vec![pdir.join("basic.ini.bak-1700000000").display().to_string()]
        );
        // Still untouched (dry run only).
        assert_eq!(
            std::fs::read_to_string(pdir.join("basic.ini")).unwrap(),
            basic
        );
        // Restoring OutputCX/CY to the 2560x1440 base makes it an x264-1440
        // match and breaks the x264-1080 match.
        let sized_up = basic
            .replace("OutputCX=1920", "OutputCX=2560")
            .replace("OutputCY=1080", "OutputCY=1440");
        assert!(profile_matches_preset_in(
            &sized_up,
            rec,
            "x264-1440",
            &videos,
            None
        ));
        assert!(!profile_matches_preset_in(
            &sized_up,
            rec,
            "x264-1080",
            &videos,
            None
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_profile_x264_1440_dry_run_plans_without_writing() {
        let (cfg, videos, root) = apply_profile_fixture("x264-1440-dry");
        let pdir = cfg.join("basic/profiles/HUD_Game");
        let basic_path = pdir.join("basic.ini");
        let rec_path = pdir.join("recordEncoder.json");
        let before_basic = std::fs::read_to_string(&basic_path).unwrap();
        let before_rec = std::fs::read_to_string(&rec_path).unwrap();

        let v = apply_profile_in(&cfg, &videos, "x264-1440", true, false, 1_700_000_000).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["dry_run"], true);
        assert_eq!(v["preset"], "x264-1440");
        assert_eq!(v["color_format"], "NV12");
        assert_eq!(v["obs_running"], false);
        assert!(v["replay_buffer_secs"].is_null(), "{v}");
        assert_eq!(
            v["record_encoder"],
            serde_json::json!({
                "rate_control": "CRF",
                "crf": 18,
                "preset": "veryfast",
                "profile": "high",
                "keyint_sec": 2,
                "tune": "",
            })
        );
        assert_eq!(
            json_strings(&v, "updated_files"),
            vec![
                basic_path.display().to_string(),
                rec_path.display().to_string()
            ]
        );
        // Nothing was written and no backup file appeared.
        assert_eq!(std::fs::read_to_string(&basic_path).unwrap(), before_basic);
        assert_eq!(std::fs::read_to_string(&rec_path).unwrap(), before_rec);
        assert!(!pdir.join("basic.ini.bak-1700000000").exists());
        assert!(!pdir.join("recordEncoder.json.bak-1700000000").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_profile_x264_1440_writes_desktop_shape_and_is_idempotent() {
        let (cfg, videos, root) = apply_profile_fixture("x264-1440");
        let v = apply_profile_in(&cfg, &videos, "x264-1440", false, false, 1_700_000_000).unwrap();
        assert_eq!(v["preset"], "x264-1440");
        assert_eq!(v["color_format"], "NV12");
        assert!(v["replay_buffer_secs"].is_null(), "{v}");
        assert_eq!(
            v["record_encoder"],
            serde_json::json!({
                "rate_control": "CRF",
                "crf": 18,
                "preset": "veryfast",
                "profile": "high",
                "keyint_sec": 2,
                "tune": "",
            })
        );
        let pdir = cfg.join("basic/profiles/HUD_Game");
        let basic = std::fs::read_to_string(pdir.join("basic.ini")).unwrap();
        assert_eq!(
            ini_get(&basic, "AdvOut", "Encoder").as_deref(),
            Some("obs_x264")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecEncoder").as_deref(),
            Some("obs_x264")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecFormat2").as_deref(),
            Some("mkv")
        );
        assert_eq!(
            ini_get(&basic, "AdvOut", "RecFilePath").map(PathBuf::from),
            Some(videos.clone())
        );
        assert_eq!(
            ini_get(&basic, "Video", "ColorFormat").as_deref(),
            Some("NV12")
        );
        assert_eq!(
            ini_get(&basic, "Video", "OutputCX").as_deref(),
            Some("2560")
        );
        assert_eq!(
            ini_get(&basic, "Video", "OutputCY").as_deref(),
            Some("1440")
        );
        assert_eq!(ini_get(&basic, "Video", "BaseCX").as_deref(), Some("2560"));
        // x264-1440 does not enable the replay buffer.
        for section in ["AdvOut", "SimpleOutput"] {
            assert!(
                ini_get(&basic, section, "RecRB").is_none(),
                "{section} must not gain RecRB keys"
            );
        }
        let rec: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(pdir.join("recordEncoder.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(rec["rate_control"], "CRF");
        assert_eq!(rec["crf"], 18);
        assert_eq!(rec["preset"], "veryfast");
        assert_eq!(rec["profile"], "high");
        assert_eq!(rec["keyint_sec"], 2);
        assert_eq!(rec["tune"], "");
        assert!(rec.get("vaapi_device").is_none());

        // A second run is a no-op (nothing updated, no extra backups).
        let again =
            apply_profile_in(&cfg, &videos, "x264-1440", false, false, 1_700_000_001).unwrap();
        assert!(json_strings(&again, "updated_files").is_empty());
        assert!(json_strings(&again, "backups").is_empty());

        // Switching to x264-1080 caps the output at 1920x1080 and enables the
        // replay buffer; switching back restores 2560x1440.
        let to1080 =
            apply_profile_in(&cfg, &videos, "x264-1080", false, false, 1_700_000_002).unwrap();
        assert!(!json_strings(&to1080, "updated_files").is_empty());
        let basic = std::fs::read_to_string(pdir.join("basic.ini")).unwrap();
        assert_eq!(
            ini_get(&basic, "Video", "OutputCX").as_deref(),
            Some("1920")
        );
        assert_eq!(
            ini_get(&basic, "Video", "OutputCY").as_deref(),
            Some("1080")
        );
        assert_eq!(ini_get(&basic, "Video", "BaseCX").as_deref(), Some("2560"));
        assert_eq!(ini_get(&basic, "AdvOut", "RecRB").as_deref(), Some("true"));
        let back =
            apply_profile_in(&cfg, &videos, "x264-1440", false, false, 1_700_000_003).unwrap();
        assert_eq!(
            json_strings(&back, "updated_files"),
            vec![pdir.join("basic.ini").display().to_string()]
        );
        let basic = std::fs::read_to_string(pdir.join("basic.ini")).unwrap();
        assert_eq!(
            ini_get(&basic, "Video", "OutputCX").as_deref(),
            Some("2560")
        );
        assert_eq!(
            ini_get(&basic, "Video", "OutputCY").as_deref(),
            Some("1440")
        );
        assert_eq!(ini_get(&basic, "Video", "BaseCX").as_deref(), Some("2560"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_profile_creates_hud_game_when_profile_dir_is_unset() {
        let root = std::env::temp_dir().join(format!("obs-apply-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cfg = root.join("obs-config");
        let videos = root.join("videos");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&videos).unwrap();
        std::fs::write(cfg.join("user.ini"), "[General]\nFirstRun=true\n").unwrap();

        let v = apply_profile_in(&cfg, &videos, "vaapi-hevc", false, false, 1_700_000_000).unwrap();
        let pdir = cfg.join("basic/profiles/HUD_Game");
        assert_eq!(v["profile_dir"], pdir.display().to_string());
        assert!(pdir.is_dir());
        let user_ini = std::fs::read_to_string(cfg.join("user.ini")).unwrap();
        assert_eq!(
            ini_get(&user_ini, "Basic", "ProfileDir").as_deref(),
            Some("HUD_Game")
        );
        assert!(user_ini.contains("[General]\nFirstRun=true"));
        assert!(pdir.join("basic.ini").is_file());
        assert!(pdir.join("recordEncoder.json").is_file());
        // user.ini existed, so it was backed up before the ProfileDir write.
        assert_eq!(
            std::fs::read_to_string(cfg.join("user.ini.bak-1700000000")).unwrap(),
            "[General]\nFirstRun=true\n"
        );
        assert!(json_strings(&v, "backups")
            .iter()
            .any(|b| b.ends_with("user.ini.bak-1700000000")));

        // ProfileDir values that could escape basic/profiles are ignored.
        assert_eq!(
            profile_dir_name_from_ini("[Basic]\nProfileDir=../evil\n"),
            None
        );
        assert_eq!(profile_dir_name_from_ini("[Basic]\nProfileDir=a/b\n"), None);
        assert_eq!(profile_dir_name_from_ini("[Basic]\nProfileDir=\n"), None);
        assert_eq!(
            profile_dir_name_from_ini("[Basic]\nProfileDir=HUD_Game\n").as_deref(),
            Some("HUD_Game")
        );

        // A dry run on a bare config plans HUD_Game but creates nothing.
        let root2 = std::env::temp_dir().join(format!("obs-apply-bare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root2);
        let cfg2 = root2.join("obs-config");
        std::fs::create_dir_all(&cfg2).unwrap();
        let plan = apply_profile_in(&cfg2, &videos, "nvenc", true, false, 1_700_000_000).unwrap();
        let pdir2 = cfg2.join("basic/profiles/HUD_Game");
        assert_eq!(plan["profile_dir"], pdir2.display().to_string());
        assert_eq!(
            json_strings(&plan, "updated_files"),
            vec![
                cfg2.join("user.ini").display().to_string(),
                pdir2.join("basic.ini").display().to_string(),
                pdir2.join("recordEncoder.json").display().to_string()
            ]
        );
        assert!(json_strings(&plan, "backups").is_empty());
        assert!(!cfg2.join("basic").exists());
        assert!(!cfg2.join("user.ini").exists());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn scene_sources_parsing_maps_items_and_rejects_failures() {
        let resp = json!({
            "requestStatus": {"result": true, "code": 100},
            "responseData": {
                "sceneItems": [
                    {"sceneItemId": 3, "sourceName": "Display", "sceneItemEnabled": true},
                    {"sceneItemId": 7, "sourceName": "Webcam", "sceneItemEnabled": false}
                ]
            }
        });
        let items = scene_sources_from_response(&resp).unwrap();
        assert_eq!(
            items,
            vec![
                json!({"id": 3, "name": "Display", "enabled": true}),
                json!({"id": 7, "name": "Webcam", "enabled": false}),
            ]
        );

        // Empty scene yields an empty list (not an error).
        let empty = json!({"requestStatus": {"result": true}, "responseData": {"sceneItems": []}});
        assert_eq!(
            scene_sources_from_response(&empty).unwrap(),
            Vec::<serde_json::Value>::new()
        );

        // Failed requestStatus is an error (never silently empty).
        let failed =
            json!({"requestStatus": {"result": false, "code": 600, "comment": "no scene"}});
        let err = scene_sources_from_response(&failed).unwrap_err();
        assert!(err.contains("GetSceneItemList failed"), "{err}");

        // Missing responseData / malformed items are rejected, not fabricated.
        assert!(scene_sources_from_response(&json!({"requestStatus": {"result": true}})).is_err());
        let bad_id = json!({
            "requestStatus": {"result": true},
            "responseData": {"sceneItems": [{"sourceName": "X"}]}
        });
        assert!(scene_sources_from_response(&bad_id)
            .unwrap_err()
            .contains("sceneItemId"));
        let bad_name = json!({
            "requestStatus": {"result": true},
            "responseData": {"sceneItems": [{"sceneItemId": 1}]}
        });
        assert!(scene_sources_from_response(&bad_name)
            .unwrap_err()
            .contains("sourceName"));

        // find_scene_source resolves id -> (name, enabled).
        let list = items;
        assert_eq!(
            find_scene_source(&list, 7),
            Some(("Webcam".to_string(), false))
        );
        assert_eq!(
            find_scene_source(&list, 3),
            Some(("Display".to_string(), true))
        );
        assert_eq!(find_scene_source(&list, 99), None);
    }

    #[test]
    fn parse_max_minutes_bounds() {
        assert_eq!(parse_max_minutes(None).unwrap(), None);
        assert_eq!(parse_max_minutes(Some(&json!(null))).unwrap(), None);
        assert_eq!(parse_max_minutes(Some(&json!(0))).unwrap(), None);
        assert_eq!(parse_max_minutes(Some(&json!("0"))).unwrap(), None);
        assert_eq!(parse_max_minutes(Some(&json!(""))).unwrap(), None);
        assert_eq!(parse_max_minutes(Some(&json!(15))).unwrap(), Some(15));
        assert_eq!(parse_max_minutes(Some(&json!(30))).unwrap(), Some(30));
        assert_eq!(parse_max_minutes(Some(&json!("450"))).unwrap(), Some(450));
        assert_eq!(parse_max_minutes(Some(&json!(480))).unwrap(), Some(480));
        assert_eq!(AUTO_STOP_MAX_MINUTES, 480);

        for bad in [
            json!(481),
            json!("481"),
            json!(-1),
            json!(1.5),
            json!(true),
            json!("abc"),
            json!({}),
        ] {
            assert!(
                parse_max_minutes(Some(&bad)).is_err(),
                "{bad} should be rejected"
            );
        }
        let err = parse_max_minutes(Some(&json!(481))).unwrap_err();
        assert!(err.contains("exceeds the maximum"), "{err}");
        assert!(err.contains("480"), "{err}");
    }

    #[test]
    fn remaining_auto_stop_s_countdown_and_expiry() {
        let t0 = Instant::now();
        assert_eq!(remaining_auto_stop_s(None, t0), None);
        let deadline = t0 + Duration::from_secs(90);
        assert_eq!(remaining_auto_stop_s(Some(deadline), t0), Some(90));
        assert_eq!(
            remaining_auto_stop_s(Some(deadline), t0 + Duration::from_millis(500)),
            Some(90)
        );
        assert_eq!(
            remaining_auto_stop_s(Some(deadline), t0 + Duration::from_secs(89)),
            Some(1)
        );
        assert_eq!(
            remaining_auto_stop_s(Some(deadline), t0 + Duration::from_millis(89_001)),
            Some(1)
        );
        assert_eq!(remaining_auto_stop_s(Some(deadline), deadline), Some(0));
        assert_eq!(
            remaining_auto_stop_s(Some(deadline), deadline + Duration::from_secs(120)),
            Some(0)
        );
    }

    #[test]
    fn dnd_parsers_handle_omarchy_mako_and_dunst_outputs() {
        assert_eq!(parse_omarchy_dnd_output("on\n"), Some(true));
        assert_eq!(parse_omarchy_dnd_output(" off "), Some(false));
        assert_eq!(parse_omarchy_dnd_output("true"), Some(true));
        assert_eq!(parse_omarchy_dnd_output("1\n"), Some(true));
        assert_eq!(parse_omarchy_dnd_output("false"), Some(false));
        assert_eq!(parse_omarchy_dnd_output("maybe"), None);

        assert!(parse_mako_mode_output("do-not-disturb\n"));
        assert!(parse_mako_mode_output("default\ndo-not-disturb\n"));
        assert!(!parse_mako_mode_output("default\n"));

        assert_eq!(parse_dunst_paused_output("true\n"), Some(true));
        assert_eq!(parse_dunst_paused_output("false"), Some(false));
        assert_eq!(parse_dunst_paused_output(""), None);

        assert!(matches!(
            dnd_backend(),
            "omarchy-shell" | "makoctl" | "dunstctl" | "none"
        ));
        assert_eq!(dnd_supported(), dnd_backend() != "none");
    }

    #[test]
    fn record_output_dir_parses_advanced_and_simple_modes() {
        let advanced = "[Output]\nMode=Advanced\n[SimpleOutput]\nFilePath=/simple\n[AdvOut]\nRecFilePath=/advanced\n";
        assert_eq!(
            record_output_dir_from_ini(advanced).as_deref(),
            Some("/advanced")
        );
        let lower = "[Output]\nMode=advanced\n[SimpleOutput]\nFilePath=/simple\n[AdvOut]\nRecFilePath=/advanced\n";
        assert_eq!(
            record_output_dir_from_ini(lower).as_deref(),
            Some("/advanced")
        );
        let fallback =
            "[Output]\nMode=Advanced\n[SimpleOutput]\nFilePath=/simple\n[AdvOut]\nRecFilePath=\n";
        assert_eq!(
            record_output_dir_from_ini(fallback).as_deref(),
            Some("/simple")
        );
        let simple = "[Output]\nMode=Simple\n[SimpleOutput]\nFilePath=/simple\n[AdvOut]\nRecFilePath=/advanced\n";
        assert_eq!(
            record_output_dir_from_ini(simple).as_deref(),
            Some("/simple")
        );
        let no_mode = "[SimpleOutput]\nFilePath=/simple\n";
        assert_eq!(
            record_output_dir_from_ini(no_mode).as_deref(),
            Some("/simple")
        );
        assert_eq!(record_output_dir_from_ini(""), None);
    }

    #[test]
    fn record_dir_ok_requires_matching_canonical_videos_dir() {
        let root = std::env::temp_dir().join(format!("obs-record-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let videos = root.join("videos");
        let other = root.join("other");
        std::fs::create_dir_all(&videos).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let vstr = videos.display().to_string();

        assert!(record_dir_ok_in(Some(&vstr), &videos));
        assert!(record_dir_ok_in(Some(&format!("{vstr}/.")), &videos));
        assert!(!record_dir_ok_in(
            Some(&other.display().to_string()),
            &videos
        ));
        assert!(!record_dir_ok_in(Some("$HOME/Videos/OBS-Rust"), &videos));
        assert!(!record_dir_ok_in(Some("videos"), &videos));
        assert!(!record_dir_ok_in(
            Some(&root.join("missing").display().to_string()),
            &videos
        ));
        assert!(!record_dir_ok_in(None, &videos));
        assert!(!record_dir_ok_in(Some("  "), &videos));
        #[cfg(unix)]
        {
            let link = root.join("videos-link");
            std::os::unix::fs::symlink(&videos, &link).unwrap();
            assert!(record_dir_ok_in(Some(&link.display().to_string()), &videos));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn xdg_open_candidate_list_prefers_path_then_standard_dirs_and_gio() {
        let dirs = vec![PathBuf::from("/opt/bin"), PathBuf::from("/usr/sbin")];
        let cands = xdg_open_candidates(&dirs);
        assert_eq!(
            cands,
            vec![
                "/opt/bin/xdg-open",
                "/usr/sbin/xdg-open",
                "/usr/bin/xdg-open",
                "/bin/xdg-open"
            ]
        );
        assert_eq!(
            xdg_open_candidates(&[]),
            vec!["/usr/bin/xdg-open", "/usr/sbin/xdg-open", "/bin/xdg-open"]
        );
        assert_eq!(
            pick_first_existing(&cands, |p| p == Path::new("/usr/sbin/xdg-open")),
            Some("/usr/sbin/xdg-open".to_string())
        );
        assert_eq!(pick_first_existing(&cands, |_| false), None);

        let gio_args: Vec<String> = xdg_open_command("gio", Path::new("/v/clip.mp4"))
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(gio_args, vec!["open", "/v/clip.mp4"]);
        let xdo_args: Vec<String> =
            xdg_open_command("/usr/sbin/xdg-open", Path::new("/v/clip.mp4"))
                .get_args()
                .map(|a| a.to_string_lossy().to_string())
                .collect();
        assert_eq!(xdo_args, vec!["/v/clip.mp4"]);

        if let Some(bin) = xdg_open_bin() {
            assert!(bin == "gio" || bin.ends_with("xdg-open"), "{bin}");
        }
    }

    #[test]
    fn pause_verdict_and_polling_require_active_and_paused() {
        assert!(pause_verdict(true, true));
        assert!(!pause_verdict(true, false));
        assert!(!pause_verdict(false, true));
        assert!(!pause_verdict(false, false));

        let mut calls = 0;
        let mut seq = [
            Err("status failed".to_string()),
            Ok((true, false)),
            Ok((true, true)),
        ]
        .into_iter();
        assert!(pause_confirmed(
            || {
                calls += 1;
                seq.next().unwrap()
            },
            5,
            Duration::ZERO
        ));
        assert_eq!(calls, 3);

        let mut tries = 0;
        assert!(!pause_confirmed(
            || {
                tries += 1;
                Ok((true, false))
            },
            8,
            Duration::ZERO
        ));
        assert_eq!(tries, 8);
    }

    #[test]
    fn stream_modes_and_state_shape_from_mock_replies() {
        assert_eq!(parse_stream_mode(None).unwrap(), "state");
        assert_eq!(parse_stream_mode(Some("")).unwrap(), "state");
        assert_eq!(parse_stream_mode(Some(" START ")).unwrap(), "start");
        assert_eq!(parse_stream_mode(Some("stop")).unwrap(), "stop");
        assert_eq!(parse_stream_mode(Some("toggle")).unwrap(), "toggle");
        assert!(parse_stream_mode(Some("bogus"))
            .unwrap_err()
            .contains("unknown stream action"));

        // Mock GetStreamStatus WS reply: state projects exactly the 8 fields.
        let ws_reply = serde_json::json!({
            "requestType": "GetStreamStatus",
            "requestId": "r1",
            "requestStatus": {"result": true, "code": 100},
            "responseData": {
                "outputActive": true,
                "outputReconnecting": false,
                "outputTimecode": "00:01:02.500",
                "outputDuration": 62500,
                "outputCongestion": 0.25,
                "outputBytes": 123456,
                "outputSkippedFrames": 3,
                "outputTotalFrames": 3750,
                "ignoredExtra": "drop me"
            }
        });
        let st = stream_state_from_response(&ws_reply).unwrap();
        assert_eq!(
            st,
            serde_json::json!({
                "outputActive": true,
                "outputReconnecting": false,
                "outputTimecode": "00:01:02.500",
                "outputDuration": 62500,
                "outputCongestion": 0.25,
                "outputBytes": 123456,
                "outputSkippedFrames": 3,
                "outputTotalFrames": 3750,
            })
        );
        assert!(stream_state_from_response(&serde_json::json!({
            "requestStatus": {"result": false, "code": 600},
        }))
        .unwrap_err()
        .contains("GetStreamStatus failed"));

        // Start/stop/toggle short receipts.
        let ok_reply = serde_json::json!({
            "requestType": "StartStream",
            "requestStatus": {"result": true, "code": 100}
        });
        let r = stream_action_receipt("StartStream", &ok_reply);
        assert_eq!(r["ok"], true);
        assert_eq!(r["action"], "StartStream");
        assert_eq!(r["requestType"], "StartStream");
        assert!(r.get("outputActive").is_none());
        let tog = serde_json::json!({
            "requestType": "ToggleStream",
            "requestStatus": {"result": true, "code": 100},
            "responseData": {"outputActive": false}
        });
        let r = stream_action_receipt("ToggleStream", &tog);
        assert_eq!(r["outputActive"], false);
        let failed = stream_action_receipt(
            "StopStream",
            &serde_json::json!({"requestStatus": {"result": false, "code": 500}}),
        );
        assert_eq!(failed["ok"], false);
    }

    #[test]
    fn replay_modes_state_save_and_last_shapes_from_mock_replies() {
        assert_eq!(parse_replay_mode(None).unwrap(), "state");
        assert_eq!(parse_replay_mode(Some("save")).unwrap(), "save");
        assert_eq!(parse_replay_mode(Some("LAST")).unwrap(), "last");
        for m in ["start", "stop", "toggle", "save", "state", "last"] {
            assert_eq!(parse_replay_mode(Some(m)).unwrap(), m);
        }
        assert!(parse_replay_mode(Some("replay"))
            .unwrap_err()
            .contains("unknown replay action"));

        let state_reply = serde_json::json!({
            "requestType": "GetReplayBufferStatus",
            "requestStatus": {"result": true, "code": 100},
            "responseData": {"outputActive": true, "ignoredExtra": 1}
        });
        let st = replay_state_from_response(&state_reply).unwrap();
        assert_eq!(st, serde_json::json!({"outputActive": true}));
        // GetReplayBufferStatus has no outputBytes field in obs-websocket v5.
        assert!(st.get("outputBytes").is_none());
        assert_eq!(
            replay_state_from_response(&serde_json::json!({
                "requestStatus": {"result": true, "code": 100},
                "responseData": {"outputActive": false}
            }))
            .unwrap(),
            serde_json::json!({"outputActive": false})
        );
        let err = replay_state_from_response(&serde_json::json!({
            "requestStatus": {"result": false, "code": 204}
        }))
        .unwrap_err();
        assert!(err.contains("GetReplayBufferStatus failed"));

        let save_ok = serde_json::json!({
            "requestType": "SaveReplayBuffer",
            "requestStatus": {"result": true, "code": 100}
        });
        let last_ok = serde_json::json!({
            "requestType": "GetLastReplayBufferReplay",
            "requestStatus": {"result": true, "code": 100},
            "responseData": {"savedReplayPath": "/home/user/Videos/OBS-Rust/Replay 2027-01-02 09-00-00.mp4"}
        });
        let r = replay_save_receipt(&save_ok, Some(&last_ok));
        assert_eq!(r["ok"], true);
        assert_eq!(r["action"], "SaveReplayBuffer");
        assert_eq!(
            r["saved_path"],
            "/home/user/Videos/OBS-Rust/Replay 2027-01-02 09-00-00.mp4"
        );
        // GetLastReplayBufferReplay unavailable → save still ok, saved_path null.
        let r = replay_save_receipt(&save_ok, None);
        assert_eq!(r["ok"], true);
        assert!(r["saved_path"].is_null());
        // Failed SaveReplayBuffer ignores any last reply.
        let save_bad = serde_json::json!({"requestStatus": {"result": false, "code": 600}});
        let r = replay_save_receipt(&save_bad, Some(&last_ok));
        assert_eq!(r["ok"], false);
        assert!(r["saved_path"].is_null());

        let last = replay_last_receipt(&last_ok);
        assert_eq!(last["ok"], true);
        assert_eq!(
            last["saved_path"],
            "/home/user/Videos/OBS-Rust/Replay 2027-01-02 09-00-00.mp4"
        );
        assert_eq!(last["responseData"]["savedReplayPath"], last["saved_path"]);
        assert_eq!(last["requestType"], "GetLastReplayBufferReplay");
        let last_bad =
            replay_last_receipt(&serde_json::json!({"requestStatus": {"result": false}}));
        assert_eq!(last_bad["ok"], false);
        assert!(last_bad["saved_path"].is_null());
        assert_eq!(
            last_replay_path_from_response(&last_ok).as_deref(),
            Some("/home/user/Videos/OBS-Rust/Replay 2027-01-02 09-00-00.mp4")
        );

        let toggle = replay_action_receipt(
            "ToggleReplayBuffer",
            &serde_json::json!({
                "requestStatus": {"result": true, "code": 100},
                "responseData": {"outputActive": true}
            }),
        );
        assert_eq!(toggle["ok"], true);
        assert_eq!(toggle["outputActive"], true);
    }

    #[test]
    fn apply_profile_replay_buffer_flag_and_preset_keys() {
        // x264-1080 enables the replay buffer with 60 s default in both sections.
        let ini = "[Output]\nMode=Advanced\n\n[SimpleOutput]\nFilePath=/v\nRecRB=false\nRecRBTime=20\nRecRBSize=512\nRecRBPrefix=Old\n\n[AdvOut]\nRecRB=false\nRecRBTime=20\nRecRBSize=512\n";
        let out = basic_ini_for_preset(ini, "x264-1080", Path::new("/v/OBS-Rust"), None);
        for section in ["AdvOut", "SimpleOutput"] {
            assert_eq!(ini_get(&out, section, "RecRB").as_deref(), Some("true"));
            assert_eq!(ini_get(&out, section, "RecRBTime").as_deref(), Some("60"));
            assert_eq!(ini_get(&out, section, "RecRBSize").as_deref(), Some("1024"));
            assert_eq!(
                ini_get(&out, section, "RecRBPrefix").as_deref(),
                Some("Replay")
            );
        }
        // Explicit lookback overrides RecRBTime only.
        let out = basic_ini_for_preset(ini, "x264-1080", Path::new("/v/OBS-Rust"), Some(30));
        assert_eq!(ini_get(&out, "AdvOut", "RecRBTime").as_deref(), Some("30"));
        assert_eq!(
            ini_get(&out, "SimpleOutput", "RecRBTime").as_deref(),
            Some("30")
        );
        // Non-x264 presets leave replay keys untouched unless explicit.
        let out = basic_ini_for_preset(ini, "vaapi-hevc", Path::new("/v/OBS-Rust"), None);
        assert_eq!(ini_get(&out, "AdvOut", "RecRB").as_deref(), Some("false"));
        assert_eq!(ini_get(&out, "AdvOut", "RecRBTime").as_deref(), Some("20"));
        // x264-1440 is a desktop preset: replay keys stay untouched too.
        let out = basic_ini_for_preset(ini, "x264-1440", Path::new("/v/OBS-Rust"), None);
        assert_eq!(ini_get(&out, "AdvOut", "RecRB").as_deref(), Some("false"));
        assert_eq!(ini_get(&out, "AdvOut", "RecRBTime").as_deref(), Some("20"));
        assert_eq!(
            ini_get(&out, "SimpleOutput", "RecRB").as_deref(),
            Some("false")
        );
        assert_eq!(ini_get(&out, "Video", "OutputCX").as_deref(), Some("2560"));
        let out = basic_ini_for_preset(ini, "vaapi-hevc", Path::new("/v/OBS-Rust"), Some(45));
        assert_eq!(ini_get(&out, "AdvOut", "RecRB").as_deref(), Some("true"));
        assert_eq!(
            ini_get(&out, "SimpleOutput", "RecRBTime").as_deref(),
            Some("45")
        );
        // A profile without replay keys no longer matches x264-1080.
        let no_replay = "[Output]\nMode=Advanced\n\n[AdvOut]\nRecFilename=/v/OBS-Rust\n";
        assert!(!profile_matches_preset_in(
            no_replay,
            "",
            "x264-1080",
            Path::new("/v/OBS-Rust"),
            None
        ));
    }

    #[test]
    fn apply_profile_replay_buffer_in_dry_run_reports_secs() {
        let (cfg, videos, root) = apply_profile_fixture("replay");
        let plan = apply_profile_with_replay_in(
            &cfg,
            &videos,
            "x264-1080",
            true,
            false,
            1_700_000_000,
            Some(90),
        )
        .unwrap();
        assert_eq!(plan["replay_buffer_secs"], 90);
        assert_eq!(plan["preset"], "x264-1080");
        let err = apply_profile_with_replay_in(
            &cfg,
            &videos,
            "x264-1080",
            true,
            false,
            1_700_000_000,
            Some(0),
        )
        .unwrap_err();
        assert!(err.contains("positive"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cover_mode_parsing_defaults_to_status() {
        assert_eq!(parse_cover_mode(None).unwrap(), "status");
        assert_eq!(parse_cover_mode(Some("")).unwrap(), "status");
        assert_eq!(parse_cover_mode(Some(" ON ")).unwrap(), "on");
        assert_eq!(parse_cover_mode(Some("off")).unwrap(), "off");
        assert_eq!(parse_cover_mode(Some("toggle")).unwrap(), "toggle");
        assert_eq!(parse_cover_mode(Some("status")).unwrap(), "status");
        assert!(parse_cover_mode(Some("bogus")).is_err());
    }

    #[test]
    fn cover_snapshot_and_state_round_trip() {
        let audio = vec![
            serde_json::json!({"name":"Mic/Aux","kind":"pulse_default_input_capture","muted":false}),
            serde_json::json!({"name":"Desktop Audio","kind":"pulse_output_capture","muted":true}),
            serde_json::json!({"name":"  ","kind":"alsa_input_capture","muted":false}),
        ];
        let snap = cover_snapshot(" Game ", &audio);
        assert_eq!(snap["version"], 1);
        assert_eq!(snap["covered"], true);
        assert_eq!(snap["done"], false);
        assert_eq!(snap["cover_scene"], "Cover");
        assert_eq!(snap["saved_scene"], "Game");
        assert_eq!(
            snap["audio"],
            serde_json::json!([
                {"name":"Mic/Aux","muted":false},
                {"name":"Desktop Audio","muted":true}
            ])
        );
        // No secret-looking keys are stored: exactly the documented six fields.
        let obj = snap.as_object().unwrap();
        assert_eq!(obj.len(), 6);
        for key in [
            "version",
            "covered",
            "done",
            "cover_scene",
            "saved_scene",
            "audio",
        ] {
            assert!(obj.contains_key(key), "missing {key}");
        }

        let dir = std::env::temp_dir().join(format!("obs-cover-test-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("cover.state.json");
        write_cover_state_in(&path, &snap).unwrap();
        let back = read_cover_state_in(&path).unwrap();
        assert_eq!(back, snap);
        assert_eq!(
            cover_status_from_state(Some(&back)),
            serde_json::json!({
                "ok": true, "covered": true, "scene": "Cover",
                "muted": ["Mic/Aux", "Desktop Audio"]
            })
        );

        // Done state (off) -> covered:false.
        let mut done = back.clone();
        done["covered"] = serde_json::json!(false);
        done["done"] = serde_json::json!(true);
        write_cover_state_in(&path, &done).unwrap();
        assert_eq!(
            cover_status_from_state(read_cover_state_in(&path).as_ref()),
            serde_json::json!({"ok": true, "covered": false})
        );
        assert_eq!(
            cover_status_from_state(None),
            serde_json::json!({"ok": true, "covered": false})
        );

        // Malformed state file is treated as "not covered", never guessed.
        std::fs::write(&path, "not json").unwrap();
        assert!(read_cover_state_in(&path).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn cover_mock_req<'a>(
        log: &'a mut Vec<(String, serde_json::Value)>,
        scenes: Vec<String>,
        current: String,
        recording: bool,
    ) -> impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, String> + 'a {
        let mut paused_flag = false;
        move |ty: &str, data: serde_json::Value| {
            log.push((ty.to_string(), data.clone()));
            let ok = serde_json::json!({"requestStatus": {"result": true, "code": 100}});
            match ty {
                "GetSceneList" => Ok(serde_json::json!({
                    "requestStatus": {"result": true, "code": 100},
                    "responseData": {
                        "currentProgramSceneName": current,
                        "scenes": scenes.iter().map(|s| serde_json::json!({"sceneName": s})).collect::<Vec<_>>()
                    }
                })),
                "GetInputList" => Ok(serde_json::json!({
                    "requestStatus": {"result": true, "code": 100},
                    "responseData": {"inputs": [
                        {"inputName": "Mic/Aux", "inputKind": "pulse_default_input_capture"},
                        {"inputName": "Desktop Audio", "inputKind": "pulse_output_capture"},
                        {"inputName": "Display Capture", "inputKind": "pipewire-screen-capture-source"},
                    ]}
                })),
                "GetInputMute" => {
                    let name = data.get("inputName").and_then(|v| v.as_str()).unwrap_or("");
                    Ok(serde_json::json!({
                        "requestStatus": {"result": true, "code": 100},
                        "responseData": {"inputMuted": name == "Desktop Audio"}
                    }))
                }
                "GetRecordStatus" => Ok(serde_json::json!({
                    "requestStatus": {"result": true, "code": 100},
                    "responseData": {"outputActive": recording, "outputPaused": paused_flag}
                })),
                "ToggleRecordPause" => {
                    paused_flag = true;
                    Ok(ok)
                }
                "CreateScene" | "SetCurrentProgramScene" | "SetInputMute" => Ok(ok),
                other => Err(format!("unexpected mock request {other}")),
            }
        }
    }

    #[test]
    fn cover_on_off_flow_with_mocked_replies() {
        let dir = std::env::temp_dir().join(format!("obs-cover-test-onoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("cover.state.json");

        let mut log = Vec::new();
        let mut req = cover_mock_req(
            &mut log,
            vec!["Game".into(), "Demo".into()],
            "Game".into(),
            false,
        );
        let on = cover_action_mock("on", false, &path, &mut req).unwrap();
        assert_eq!(on["ok"], true);
        assert_eq!(on["covered"], true);
        assert_eq!(on["scene"], "Cover");
        assert_eq!(on["saved_scene"], "Game");
        assert_eq!(on["created_scene"], true);
        assert_eq!(on["paused"], false);
        assert_eq!(on["muted"], serde_json::json!(["Mic/Aux", "Desktop Audio"]));
        drop(req);
        let types: Vec<&str> = log.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            types,
            vec![
                "GetSceneList",
                "GetInputList",
                "GetInputMute",
                "GetInputMute",
                "CreateScene",
                "SetCurrentProgramScene",
                "SetInputMute",
                "SetInputMute"
            ]
        );
        assert_eq!(log[4].1["sceneName"], "Cover");
        assert_eq!(log[5].1["sceneName"], "Cover");
        assert_eq!(
            log[6].1,
            serde_json::json!({"inputName": "Mic/Aux", "inputMuted": true})
        );
        assert_eq!(
            log[7].1,
            serde_json::json!({"inputName": "Desktop Audio", "inputMuted": true})
        );

        let saved = read_cover_state_in(&path).unwrap();
        assert_eq!(saved["covered"], true);
        assert_eq!(saved["saved_scene"], "Game");
        assert_eq!(
            saved["audio"],
            serde_json::json!([
                {"name": "Mic/Aux", "muted": false},
                {"name": "Desktop Audio", "muted": true}
            ])
        );

        // status reads the state file only (mock must not be called).
        let mut never = |_: &str, _: serde_json::Value| -> Result<serde_json::Value, String> {
            Err("status must not query OBS".into())
        };
        assert_eq!(
            cover_action_mock("status", false, &path, &mut never).unwrap(),
            serde_json::json!({
                "ok": true, "covered": true, "scene": "Cover",
                "muted": ["Mic/Aux", "Desktop Audio"]
            })
        );
        // ON again is idempotent and never overwrites the saved scene with "Cover".
        let again = cover_action_mock("on", false, &path, &mut never).unwrap();
        assert_eq!(again["already_covered"], true);
        assert_eq!(again["covered"], true);
        assert_eq!(read_cover_state_in(&path).unwrap()["saved_scene"], "Game");

        // OFF restores the saved scene + exact per-input mute states.
        let mut log2 = Vec::new();
        let mut req2 = cover_mock_req(
            &mut log2,
            vec!["Game".into(), "Demo".into(), "Cover".into()],
            "Cover".into(),
            false,
        );
        let off = cover_action_mock("off", false, &path, &mut req2).unwrap();
        assert_eq!(off["covered"], false);
        assert_eq!(off["restored_scene"], "Game");
        assert_eq!(
            off["restored_muted"],
            serde_json::json!([
                {"name": "Mic/Aux", "muted": false},
                {"name": "Desktop Audio", "muted": true}
            ])
        );
        drop(req2);
        let types2: Vec<&str> = log2.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            types2,
            vec!["SetCurrentProgramScene", "SetInputMute", "SetInputMute"]
        );
        assert_eq!(log2[0].1["sceneName"], "Game");
        assert_eq!(
            log2[1].1,
            serde_json::json!({"inputName": "Mic/Aux", "inputMuted": false})
        );
        assert_eq!(
            log2[2].1,
            serde_json::json!({"inputName": "Desktop Audio", "inputMuted": true})
        );

        let done = read_cover_state_in(&path).unwrap();
        assert_eq!(done["covered"], false);
        assert_eq!(done["done"], true);
        assert_eq!(done["restored_scene"], "Game");
        assert_eq!(
            cover_action_mock("status", false, &path, &mut never).unwrap(),
            serde_json::json!({"ok": true, "covered": false})
        );
        let noop = cover_action_mock("off", false, &path, &mut never).unwrap();
        assert_eq!(noop["noop"], true);
        assert_eq!(noop["covered"], false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cover_reuses_existing_scene_toggles_and_optional_pause() {
        let dir = std::env::temp_dir().join(format!("obs-cover-test-tog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("cover.state.json");

        let mut log = Vec::new();
        let mut req = cover_mock_req(
            &mut log,
            vec!["Game".into(), "Cover".into()],
            "Game".into(),
            true,
        );
        let on = cover_action_mock("toggle", true, &path, &mut req).unwrap();
        assert_eq!(on["action"], "on");
        assert_eq!(on["covered"], true);
        assert_eq!(on["created_scene"], false);
        assert_eq!(on["paused"], true);
        drop(req);
        let types: Vec<&str> = log.iter().map(|(t, _)| t.as_str()).collect();
        assert!(!types.contains(&"CreateScene"), "{types:?}");
        assert!(types.contains(&"ToggleRecordPause"));
        assert!(types.contains(&"GetRecordStatus"));

        let mut log2 = Vec::new();
        let mut req2 = cover_mock_req(
            &mut log2,
            vec!["Game".into(), "Cover".into()],
            "Cover".into(),
            true,
        );
        let off = cover_action_mock("toggle", false, &path, &mut req2).unwrap();
        assert_eq!(off["action"], "off");
        assert_eq!(off["covered"], false);
        assert_eq!(off["restored_scene"], "Game");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cover_pause_skips_when_not_recording() {
        let dir = std::env::temp_dir().join(format!("obs-cover-test-nop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("cover.state.json");
        let mut log = Vec::new();
        let mut req = cover_mock_req(&mut log, vec!["Game".into()], "Game".into(), false);
        let on = cover_action_mock("on", true, &path, &mut req).unwrap();
        assert_eq!(on["paused"], false);
        drop(req);
        let types: Vec<&str> = log.iter().map(|(t, _)| t.as_str()).collect();
        assert!(types.contains(&"GetRecordStatus"));
        assert!(!types.contains(&"ToggleRecordPause"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
