//! Types partagés du protocole v2 (voir PROTOCOLE.md) et identité de l'appareil.

use serde::{Deserialize, Serialize};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::time::Instant;

pub const PORT: u16 = 53317;
pub const KIND_PC: u8 = 1;
pub const KIND_PHONE: u8 = 2;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct HostInfo {
    pub ssid: String,
    pub pass: String,
    pub ip: String,
    pub port: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub v: u8,
    pub token: String,
    pub id: String,
    pub name: String,
    pub kind: String,
    /// (nom, taille en octets)
    pub files: Vec<(String, u64)>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub host: Option<HostInfo>,
    #[serde(default)]
    pub lan: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub token: String,
    pub ok: bool,
    #[serde(default)]
    pub host: Option<HostInfo>,
    #[serde(default)]
    pub lan: Vec<String>,
}

/// Un appareil vu à proximité, par Bluetooth et/ou sur le réseau local.
#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: u8,
    pub ble: Option<u64>,
    /// Adresse Bluetooth aléatoire (cas des téléphones) ou publique.
    pub ble_random: bool,
    pub lan: Option<SocketAddr>,
    pub rssi: i16,
    pub seen: Instant,
}

impl Device {
    pub fn kind_str(&self) -> &'static str {
        if self.kind == KIND_PHONE { "phone" } else { "pc" }
    }
}

pub fn random_hex(bytes: usize) -> String {
    let mut out = String::new();
    while out.len() < bytes * 2 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out.truncate(bytes * 2);
    out
}

fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."));
    let d = base.join("GlassDrop");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Identité stable : identifiant (8 hex) et mot de passe du réseau temporaire.
pub struct Identity {
    pub id: String,
    pub name: String,
    pub wifi_pass: String,
}

impl Identity {
    pub fn load() -> Identity {
        // GLASSDROP_PROFILE permet de simuler un second appareil sur le même PC (tests).
        let f = data_dir().join(match std::env::var("GLASSDROP_PROFILE") {
            Ok(p) => format!("identite-{p}.txt"),
            Err(_) => "identite.txt".into(),
        });
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        let mut lines = text.lines();
        let (id, pass) = match (lines.next(), lines.next()) {
            (Some(a), Some(b)) if a.len() == 8 && b.len() >= 12 => (a.to_string(), b.to_string()),
            _ => {
                let id = random_hex(4);
                let pass = random_hex(8);
                let _ = std::fs::write(&f, format!("{id}\n{pass}\n"));
                (id, pass)
            }
        };
        let name = std::env::var("GLASSDROP_NAME").ok().unwrap_or_else(|| {
            let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
            let mut c = host.to_lowercase().chars().collect::<Vec<_>>();
            if let Some(f) = c.first_mut() {
                *f = f.to_ascii_uppercase();
            }
            c.into_iter().collect()
        });
        Identity { id, name, wifi_pass: pass }
    }

    pub fn ssid(&self) -> String {
        format!("DIRECT-GD-{}", &self.id[..4])
    }

    pub fn id_bytes(&self) -> [u8; 4] {
        let mut b = [0u8; 4];
        for i in 0..4 {
            b[i] = u8::from_str_radix(&self.id[i * 2..i * 2 + 2], 16).unwrap_or(0);
        }
        b
    }
}

pub fn downloads_dir() -> PathBuf {
    let base = std::env::var("USERPROFILE").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."));
    let d = base.join("Downloads").join("GlassDrop");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Adresses IPv4 locales (privées) de ce PC, la principale en premier.
pub fn lan_ips() -> Vec<String> {
    let mut out = Vec::new();
    // Astuce : l'adresse source choisie pour joindre une IP externe = interface principale.
    if let Ok(s) = UdpSocket::bind("0.0.0.0:0") {
        if s.connect("8.8.8.8:80").is_ok() {
            if let Ok(a) = s.local_addr() {
                if let IpAddr::V4(v4) = a.ip() {
                    if v4.is_private() {
                        out.push(v4.to_string());
                    }
                }
            }
        }
    }
    out
}

pub fn same_subnet_reachable(ips: &[String], port: u16) -> Option<SocketAddr> {
    for ip in ips {
        if let Ok(v4) = ip.parse::<Ipv4Addr>() {
            let addr = SocketAddr::new(IpAddr::V4(v4), port);
            if std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(900)).is_ok() {
                return Some(addr);
            }
        }
    }
    None
}

/// Nom de fichier sûr pour le disque.
pub fn safe_name(n: &str) -> String {
    let s: String = n.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).collect();
    if s.trim().is_empty() { "fichier".into() } else { s }
}

/// Chemin libre dans le dossier : "nom (2).ext" si besoin.
pub fn unique_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for k in 2.. {
        let q = dir.join(format!("{stem} ({k}){ext}"));
        if !q.exists() {
            return q;
        }
    }
    unreachable!()
}
