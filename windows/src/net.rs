//! Réseau local : découverte UDP et fonctions client HTTP (demande, envoi, récupération).

use crate::proto::{Device, Identity, Reply, Request, KIND_PC};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DISCOVERY_PORT: u16 = 53318;
pub type Devices = Arc<Mutex<HashMap<String, Device>>>;

/// Répond aux diffusions des autres appareils GlassDrop.
pub fn spawn_responder(ident: Arc<Identity>) {
    std::thread::spawn(move || {
        let Ok(sock) = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)) else { return };
        let mut buf = [0u8; 512];
        loop {
            if let Ok((n, from)) = sock.recv_from(&mut buf) {
                if &buf[..n] == b"GLASSDROP_DISCOVER" && crate::proto::is_local_peer(&from.ip()) {
                    let msg = format!("GLASSDROP_HERE|{}|{}|{}|{}", ident.name.replace('|', " "), crate::proto::PORT, ident.id, KIND_PC);
                    let _ = sock.send_to(msg.as_bytes(), from);
                }
            }
        }
    });
}

/// Diffuse régulièrement pour trouver les appareils du même réseau.
pub fn spawn_discovery(ident: Arc<Identity>, devices: Devices) {
    std::thread::spawn(move || loop {
        if let Ok(found) = discover_once(Duration::from_millis(1200)) {
            let mut map = devices.lock().unwrap();
            for d in found {
                if d.id == ident.id {
                    continue;
                }
                let e = map.entry(d.id.clone()).or_insert(d.clone());
                e.lan = d.lan;
                e.name = d.name.clone();
                e.kind = d.kind;
                e.seen = Instant::now();
            }
        }
        std::thread::sleep(Duration::from_secs(3));
    });
}

pub fn discover_once(wait: Duration) -> std::io::Result<Vec<Device>> {
    // Une diffusion par carte réseau : sinon Windows l'envoie seulement sur
    // l'interface "principale", souvent un VPN ou une carte virtuelle.
    let mut socks: Vec<UdpSocket> = Vec::new();
    for ip in crate::proto::local_ipv4s() {
        if let Ok(s) = UdpSocket::bind((ip, 0)) {
            let _ = s.set_broadcast(true);
            let _ = s.set_nonblocking(true);
            let o = ip.octets();
            let _ = s.send_to(b"GLASSDROP_DISCOVER", ("255.255.255.255", DISCOVERY_PORT));
            let _ = s.send_to(b"GLASSDROP_DISCOVER", (std::net::Ipv4Addr::new(o[0], o[1], o[2], 255), DISCOVERY_PORT));
            socks.push(s);
        }
    }
    if socks.is_empty() {
        let s = UdpSocket::bind("0.0.0.0:0")?;
        s.set_broadcast(true)?;
        s.set_nonblocking(true)?;
        let _ = s.send_to(b"GLASSDROP_DISCOVER", ("255.255.255.255", DISCOVERY_PORT));
        socks.push(s);
    }
    let start = Instant::now();
    let mut out: Vec<Device> = Vec::new();
    let mut buf = [0u8; 512];
    while start.elapsed() < wait {
        let got = socks.iter().find_map(|s| s.recv_from(&mut buf).ok());
        let Some((n, from)) = got else {
            std::thread::sleep(Duration::from_millis(30));
            continue;
        };
        if out.iter().any(|d| d.lan.map(|a| a.ip()) == Some(from.ip())) {
            continue;
        }
        {
            let msg = String::from_utf8_lossy(&buf[..n]).to_string();
            let p: Vec<&str> = msg.trim().split('|').collect();
            if p.len() >= 3 && p[0] == "GLASSDROP_HERE" && crate::proto::is_local_peer(&from.ip()) {
                if let Ok(port) = p[2].parse::<u16>() {
                    if port != crate::proto::PORT {
                        continue;
                    }
                    let id = p.get(3).filter(|s| s.len() == 8 && s.bytes().all(|c| c.is_ascii_hexdigit())).map(|s| s.to_string()).unwrap_or_else(|| format!("lan-{}", from.ip()));
                    let kind = p.get(4).and_then(|k| k.parse().ok()).unwrap_or(2);
                    out.push(Device {
                        id,
                        name: p[1].chars().filter(|c| !c.is_control()).take(40).collect(),
                        kind,
                        ble: None,
                        ble_random: false,
                        lan: Some(SocketAddr::new(from.ip(), port)),
                        rssi: 0,
                        seen: Instant::now(),
                    });
                }
            }
        }
    }
    Ok(out)
}

pub fn percent_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Lit une ligne HTTP de 8 Ko au plus (au-delà : refus, pas d'allocation sans fin).
pub fn read_line_limited(r: &mut impl BufRead, out: &mut String) -> std::io::Result<usize> {
    let mut buf = Vec::new();
    let n = r.by_ref().take(8192).read_until(b'\n', &mut buf)?;
    if n == 8192 && buf.last() != Some(&b'\n') {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "ligne trop longue"));
    }
    out.push_str(&String::from_utf8_lossy(&buf));
    Ok(n)
}

/// Lit les en-têtes (100 au plus).
pub fn read_headers(r: &mut impl BufRead) -> std::io::Result<HashMap<String, String>> {
    let mut headers = HashMap::new();
    for _ in 0..100 {
        let mut h = String::new();
        if read_line_limited(r, &mut h)? == 0 || h.trim().is_empty() {
            return Ok(headers);
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "trop d'en-têtes"))
}

fn read_status_and_headers(stream: &TcpStream) -> Result<(u16, HashMap<String, String>, BufReader<TcpStream>), String> {
    let mut r = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    read_line_limited(&mut r, &mut line).map_err(|_| "pas de réponse".to_string())?;
    let code = line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let headers = read_headers(&mut r).map_err(|e| e.to_string())?;
    Ok((code, headers, r))
}

/// Demande sur le réseau local (POST /ask) : bloque jusqu'à la décision.
pub fn ask(addr: SocketAddr, req: &Request) -> Result<Reply, String> {
    let body = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|_| "appareil injoignable".to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(75))).ok();
    let head = format!("POST /ask HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    s.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    s.write_all(&body).map_err(|e| e.to_string())?;
    let (code, h, mut r) = read_status_and_headers(&s)?;
    if code != 200 {
        return Err(format!("demande refusée ({code})"));
    }
    let len: usize = h.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
    if len > 64 * 1024 {
        return Err("réponse trop grande".into());
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    serde_json::from_slice(&buf).map_err(|e| e.to_string())
}

/// Lit la réponse d'erreur que l'appareil a envoyée avant de couper.
fn read_reason(stream: &TcpStream) -> Option<String> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let (code, h, mut r) = read_status_and_headers(stream).ok()?;
    let len: usize = h.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0).min(512);
    let mut body = vec![0u8; len];
    let _ = r.read_exact(&mut body);
    let text = String::from_utf8_lossy(&body).trim().to_string();
    Some(match code {
        403 => format!("transfert non autorisé par l'appareil ({text})"),
        507 => "stockage de l'appareil plein".into(),
        _ => format!("refusé par l'appareil ({code}) : {text}"),
    })
}

/// Envoie un fichier (POST /upload) ; `progress(envoyés, total)`.
pub fn push(addr: SocketAddr, token: &str, path: &Path, mut progress: impl FnMut(u64, u64)) -> Result<(), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "fichier".into());
    let mut file = std::fs::File::open(path).map_err(|e| format!("lecture impossible : {e}"))?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(4)).map_err(|_| "appareil injoignable".to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(20))).ok();
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
    let head = format!(
        "POST /upload HTTP/1.1\r\nHost: {addr}\r\nX-Token: {token}\r\nX-Filename: {}\r\nX-Sender: {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n",
        percent_encode(&name),
        percent_encode(&host)
    );
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut sent = 0u64;
    progress(0, size);
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if stream.write_all(&buf[..n]).is_err() {
            // L'appareil a coupé avant la fin : il a souvent répondu pourquoi.
            return Err(match read_reason(&stream) {
                Some(why) => why,
                None => format!("connexion coupée pendant l'envoi ({} / {} octets)", sent, size),
            });
        }
        sent += n as u64;
        progress(sent, size);
    }
    stream.flush().ok();
    let (code, _, _) = read_status_and_headers(&stream)?;
    match code {
        200 => Ok(()),
        507 => Err("stockage de l'appareil plein".into()),
        403 => Err("transfert non autorisé".into()),
        c => Err(format!("refusé par l'appareil ({c})")),
    }
}

/// Récupère le fichier n° `i` (GET /pull) dans `dir` ; renvoie le chemin écrit.
pub fn pull(addr: SocketAddr, token: &str, i: usize, expected: u64, dir: &Path, mut progress: impl FnMut(&str, u64, u64)) -> Result<PathBuf, String> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(4)).map_err(|_| "appareil injoignable".to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(30))).ok();
    let head = format!("GET /pull?token={token}&i={i} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    s.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    let (code, h, mut r) = read_status_and_headers(&s)?;
    if code != 200 {
        return Err(format!("fichier indisponible ({code})"));
    }
    let size: u64 = h.get("content-length").and_then(|l| l.parse().ok()).ok_or("taille manquante")?;
    // L'expéditeur ne peut pas envoyer plus que ce qui a été accepté.
    if size != expected {
        return Err("taille différente de celle annoncée".into());
    }
    let name = crate::proto::safe_name(&percent_decode(h.get("x-filename").map(|s| s.as_str()).unwrap_or("fichier")));
    let path = crate::proto::unique_path(dir, &name);
    let tmp = dir.join(format!(".{}.glassdrop-partiel", crate::proto::random_hex(6)));
    let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    progress(&name, 0, size);
    while got < size {
        let n = r.read(&mut buf[..(size - got).min(256 * 1024) as usize]).map_err(|_| "connexion coupée".to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        got += n as u64;
        progress(&name, got, size);
    }
    drop(out);
    if got != size {
        let _ = std::fs::remove_file(&tmp);
        return Err("transfert interrompu".into());
    }
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(path)
}
