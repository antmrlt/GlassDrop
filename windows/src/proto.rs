//! Types partagés du protocole v2 (voir PROTOCOLE.md) et identité de l'appareil.

use serde::{Deserialize, Serialize};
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

/// Aléa cryptographique du système (BCryptGenRandom).
pub fn random_hex(bytes: usize) -> String {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut b = vec![0u8; bytes];
    let st = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(st.is_ok(), "générateur aléatoire indisponible");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Limites appliquées à tout ce qui vient d'un autre appareil.
pub const MAX_FILES: usize = 1000;
pub const MAX_NAME: usize = 200;
pub const MAX_TEXT: usize = 4096;

impl Request {
    /// Rejette les demandes malformées ou abusives.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.token.len() < 16 || self.token.len() > 64 || !self.token.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("jeton invalide");
        }
        if self.files.len() > MAX_FILES || (self.files.is_empty() && self.text.is_none()) {
            return Err("liste de fichiers invalide");
        }
        if self.name.chars().count() > 64 || self.files.iter().any(|f| f.0.chars().count() > 1024) {
            return Err("nom trop long");
        }
        if self.text.as_ref().map(|t| t.len() > MAX_TEXT).unwrap_or(false) {
            return Err("texte trop long");
        }
        if self.lan.len() > 8 {
            return Err("trop d'adresses");
        }
        if let Some(h) = &self.host {
            h.validate()?;
        }
        Ok(())
    }
}

impl HostInfo {
    /// Le réseau temporaire doit être un réseau GlassDrop : sinon une demande
    /// piégée pourrait remplacer le profil Wi-Fi de la maison, ou nous faire
    /// joindre une adresse arbitraire.
    pub fn validate(&self) -> Result<(), &'static str> {
        let ssid_ok = self.ssid.starts_with("DIRECT-GD-")
            && self.ssid.len() <= 32
            && self.ssid.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
        if !ssid_ok {
            return Err("réseau temporaire invalide");
        }
        if self.pass.len() < 8 || self.pass.len() > 63 || !self.pass.bytes().all(|c| (0x20..0x7f).contains(&c)) {
            return Err("mot de passe Wi-Fi invalide");
        }
        if self.port != PORT {
            return Err("port invalide");
        }
        if !self.ip.is_empty() && self.ip.parse::<Ipv4Addr>().map(|a| !is_local_peer(&IpAddr::V4(a))).unwrap_or(true) {
            return Err("adresse invalide");
        }
        Ok(())
    }

    /// Réseau créé par le téléphone destinataire (SSID choisi par Android) :
    /// accepté seulement en réponse à notre propre demande, avec son adresse.
    pub fn validate_peer(&self) -> Result<(), &'static str> {
        if self.ssid.is_empty() || self.ssid.len() > 32 || self.ssid.chars().any(|c| c.is_control()) {
            return Err("réseau temporaire invalide");
        }
        if self.pass.len() < 8 || self.pass.len() > 63 || !self.pass.bytes().all(|c| (0x20..0x7f).contains(&c)) {
            return Err("mot de passe Wi-Fi invalide");
        }
        if self.port != PORT {
            return Err("port invalide");
        }
        match self.ip.parse::<Ipv4Addr>() {
            Ok(a) if is_local_peer(&IpAddr::V4(a)) => Ok(()),
            _ => Err("adresse du téléphone inconnue"),
        }
    }
}

/// Adresses acceptées pour un pair : réseaux privés et lien local uniquement
/// (pas Internet, pas de VPN à adresses publiques, pas la boucle locale).
pub fn is_local_peer(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_link_local(),
        IpAddr::V6(v) => (v.segments()[0] & 0xffc0) == 0xfe80 || v.to_ipv4_mapped().map(|m| m.is_private() || m.is_link_local()).unwrap_or(false),
    }
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."));
    let d = base.join("GlassDrop");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Identité stable : identifiant aléatoire (8 hex) et nom affiché.
pub struct Identity {
    pub id: String,
    pub name: String,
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
        let id = match lines.next() {
            Some(a) if a.len() == 8 && a.bytes().all(|c| c.is_ascii_hexdigit()) => {
                if lines.next().is_some() {
                    // Ancien format : un mot de passe Wi-Fi permanent suivait. On l'efface.
                    let _ = std::fs::write(&f, format!("{a}\n"));
                }
                a.to_string()
            }
            _ => {
                let id = random_hex(4);
                // L'ancien fichier contenait aussi un mot de passe Wi-Fi : on l'écrase.
                let _ = std::fs::write(&f, format!("{id}\n"));
                id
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
        let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
        Identity { id, name }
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

/// Adresses IPv4 privées de toutes les cartes réseau de ce PC, les réseaux
/// domestiques (192.168.x) d'abord. On ne se fie pas à la route par défaut :
/// un VPN (Cloudflare WARP, Tailscale…) la détourne vers sa propre adresse.
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    use std::net::ToSocketAddrs;
    let mut out: Vec<Ipv4Addr> = Vec::new();
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".into());
    if let Ok(addrs) = (host.as_str(), 0).to_socket_addrs() {
        for a in addrs {
            if let IpAddr::V4(v4) = a.ip() {
                if v4.is_private() && !out.contains(&v4) {
                    out.push(v4);
                }
            }
        }
    }
    // Route par défaut en secours (si le nom ne se résout pas).
    if let Ok(s) = UdpSocket::bind("0.0.0.0:0") {
        if s.connect("8.8.8.8:80").is_ok() {
            if let Ok(SocketAddr::V4(a)) = s.local_addr() {
                if a.ip().is_private() && !out.contains(a.ip()) {
                    out.push(*a.ip());
                }
            }
        }
    }
    let rank = |ip: &Ipv4Addr| match ip.octets() {
        [192, 168, ..] => 0,
        [10, ..] => 1,
        _ => 2,
    };
    out.sort_by_key(rank);
    out
}

/// Adresses à annoncer à l'autre appareil pour qu'il nous joigne.
pub fn lan_ips() -> Vec<String> {
    local_ipv4s().into_iter().take(8).map(|ip| ip.to_string()).collect()
}

pub fn same_subnet_reachable(ips: &[String], port: u16) -> Option<SocketAddr> {
    if port != PORT {
        return None;
    }
    for ip in ips.iter().take(8) {
        if let Ok(v4) = ip.parse::<Ipv4Addr>() {
            if !is_local_peer(&IpAddr::V4(v4)) {
                continue;
            }
            let addr = SocketAddr::new(IpAddr::V4(v4), port);
            if std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(900)).is_ok() {
                return Some(addr);
            }
        }
    }
    None
}

/// Nom de fichier sûr pour le disque : pas de dossier (.., \\, /), pas de nom
/// réservé de Windows (CON, NUL, COM1…), pas de point ou d'espace final.
pub fn safe_name(n: &str) -> String {
    let mut s: String = n
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() || c == '\u{202e}' { '_' } else { c })
        .take(MAX_NAME)
        .collect();
    s = s.trim().trim_end_matches(['.', ' ']).trim_start_matches('.').to_string();
    let stem = s.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    if s.is_empty() { "fichier".into() } else { s }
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
    for k in 2..10_000 {
        let q = dir.join(format!("{stem} ({k}){ext}"));
        if !q.exists() {
            return q;
        }
    }
    dir.join(format!("{}-{}", random_hex(4), name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noms_de_fichier_surs() {
        assert_eq!(safe_name("..\\..\\Windows\\evil.dll"), "_.._Windows_evil.dll");
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(".."), "fichier");
        assert_eq!(safe_name("CON"), "_CON");
        assert_eq!(safe_name("nul.txt"), "_nul.txt");
        assert_eq!(safe_name("com1.jpg"), "_com1.jpg");
        assert_eq!(safe_name("rapport.pdf. . "), "rapport.pdf");
        assert_eq!(safe_name("C:\\x"), "C__x");
        assert_eq!(safe_name("photo\u{202e}gpj.exe"), "photo_gpj.exe");
        assert!(safe_name(&"a".repeat(5000)).len() <= MAX_NAME);
        assert_eq!(safe_name("vacances.jpg"), "vacances.jpg");
    }

    fn req(host: Option<HostInfo>) -> Request {
        Request { v: 2, token: "0123456789abcdef".into(), id: "aabbccdd".into(), name: "PC".into(), kind: "pc".into(), files: vec![("a.txt".into(), 3)], text: None, host, lan: vec![] }
    }

    #[test]
    fn validation_des_demandes() {
        assert!(req(None).validate().is_ok());
        let h = |ssid: &str, ip: &str, port: u16| Some(HostInfo { ssid: ssid.into(), pass: "abcdefgh12345678".into(), ip: ip.into(), port });
        assert!(req(h("DIRECT-GD-ab12", "192.168.137.1", PORT)).validate().is_ok());
        // Un profil Wi-Fi existant ne doit jamais pouvoir être remplacé.
        assert!(req(h("Livebox-1234", "192.168.137.1", PORT)).validate().is_err());
        assert!(req(h("DIRECT-GD-<x/>", "192.168.137.1", PORT)).validate().is_err());
        assert!(req(h("DIRECT-GD-ab12", "8.8.8.8", PORT)).validate().is_err());
        assert!(req(h("DIRECT-GD-ab12", "127.0.0.1", PORT)).validate().is_err());
        assert!(req(h("DIRECT-GD-ab12", "192.168.137.1", 445)).validate().is_err());
        let mut r = req(None);
        r.token = "court".into();
        assert!(r.validate().is_err());
        r = req(None);
        r.files = vec![("x".into(), 1); MAX_FILES + 1];
        assert!(r.validate().is_err());
    }

    #[test]
    fn pairs_locaux_seulement() {
        assert!(is_local_peer(&"192.168.1.5".parse().unwrap()));
        assert!(is_local_peer(&"10.0.0.2".parse().unwrap()));
        assert!(!is_local_peer(&"25.49.168.6".parse().unwrap()));
        assert!(!is_local_peer(&"127.0.0.1".parse().unwrap()));
        assert!(!is_local_peer(&"8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn alea() {
        let a = random_hex(16);
        assert_eq!(a.len(), 32);
        assert_ne!(a, random_hex(16));
    }
}
