//! Moteur de transfert : serveur HTTP, demandes (Bluetooth ou réseau local),
//! réseau temporaire, envoi et réception. L'interface lit `status()`.

use crate::ble;
use crate::net::{self, Devices};
use crate::proto::*;
use crate::wfd;
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    /// Quelqu'un veut nous envoyer quelque chose : l'interface affiche la question.
    Asking { from: String, kind: u8, summary: String },
    /// Attente de la réponse de l'autre appareil.
    Waiting { to: String },
    Sending { name: String, index: usize, total: usize, sent: u64, size: u64 },
    Receiving { name: String, index: usize, total: usize, got: u64, size: u64 },
    Done { ok: bool, text: String, folder: Option<PathBuf> },
}

struct Outgoing {
    files: Vec<PathBuf>,
    served: Vec<bool>,
    last: Instant,
}

/// Transfert accepté dont on attend les fichiers (POST /upload).
struct Incoming {
    /// Fichiers acceptés (nom, taille) : rien d'autre ne sera écrit.
    files: Vec<(String, u64)>,
    count: usize,
    from: String,
    /// Un seul envoi à la fois par jeton.
    busy: bool,
    expires: Instant,
}

const MAX_CONNECTIONS: usize = 24;

pub struct Engine {
    pub ident: Arc<Identity>,
    pub devices: Devices,
    status: Mutex<Status>,
    status_at: Mutex<Instant>,
    decision: Mutex<Option<Sender<bool>>>,
    outgoing: Mutex<HashMap<String, Outgoing>>,
    incoming: Mutex<HashMap<String, Incoming>>,
    hotspot: Mutex<Option<wfd::Hotspot>>,
    /// Réseau d'un téléphone rejoint pour recevoir ses fichiers (plan B).
    peer_net: Mutex<Option<PeerNet>>,
    wake: Box<dyn Fn() + Send + Sync>,
    pub ble_ok: Mutex<Option<String>>,
    _ble: Mutex<Option<SendBle>>,
    /// Une seule demande affichée à la fois.
    asking: AtomicBool,
    connections: AtomicUsize,
}

/// Connexion WLAN temporaire : la poignée reste valable d'un fil à l'autre.
struct PeerNet(#[allow(dead_code)] wfd::Joined);
unsafe impl Send for PeerNet {}

/// Demande de relais : l'expéditeur n'a pas pu rejoindre notre réseau et
/// propose le sien, pour une demande déjà acceptée.
pub const RELAY_PREFIX: &str = "glassdrop-relay:";

/// Les objets WinRT sont utilisables depuis n'importe quel fil (appartement MTA).
struct SendBle(#[allow(dead_code)] ble::Ble);
unsafe impl Send for SendBle {}

fn human(n: u64) -> String {
    let f = n as f64;
    if f >= 1e9 {
        format!("{:.1} Go", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.1} Mo", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.0} Ko", f / 1e3)
    } else {
        format!("{n} o")
    }
}

impl Engine {
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> Arc<Engine> {
        let ident = Arc::new(Identity::load());
        let devices: Devices = Arc::new(Mutex::new(HashMap::new()));
        let e = Arc::new(Engine {
            ident: ident.clone(),
            devices: devices.clone(),
            status: Mutex::new(Status::Idle),
            status_at: Mutex::new(Instant::now()),
            decision: Mutex::new(None),
            outgoing: Mutex::new(HashMap::new()),
            incoming: Mutex::new(HashMap::new()),
            hotspot: Mutex::new(None),
            peer_net: Mutex::new(None),
            wake: Box::new(wake),
            ble_ok: Mutex::new(None),
            _ble: Mutex::new(None),
            asking: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
        });
        net::spawn_responder(ident.clone());
        net::spawn_discovery(ident.clone(), devices.clone());
        let srv = e.clone();
        std::thread::spawn(move || srv.serve());

        let eb = e.clone();
        let on_req: ble::OnRequest = Arc::new(move |req: Request| eb.handle_request(req, false));
        match ble::start(&ident, devices.clone(), on_req) {
            Ok(b) => *e._ble.lock().unwrap() = Some(SendBle(b)),
            Err(err) => *e.ble_ok.lock().unwrap() = Some(format!("Bluetooth indisponible : {}", err.message())),
        }
        // Oublie les appareils qui ne se manifestent plus.
        let ep = e.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(4));
            ep.devices.lock().unwrap().retain(|_, d| d.seen.elapsed() < Duration::from_secs(20));
            ep.incoming.lock().unwrap().retain(|_, i| i.expires > Instant::now());
        });
        e
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn status_age(&self) -> Duration {
        self.status_at.lock().unwrap().elapsed()
    }

    fn set(&self, s: Status) {
        let mut cur = self.status.lock().unwrap();
        let kind_changed = std::mem::discriminant(&*cur) != std::mem::discriminant(&s);
        *cur = s;
        drop(cur);
        if kind_changed {
            *self.status_at.lock().unwrap() = Instant::now();
        }
        (self.wake)();
    }

    pub fn clear_done(&self) {
        if matches!(self.status(), Status::Done { .. }) {
            self.set(Status::Idle);
        }
    }

    /// Appareils proches, les plus récents et les plus proches d'abord.
    pub fn nearby(&self) -> Vec<Device> {
        let mut v: Vec<Device> = self.devices.lock().unwrap().values().cloned().collect();
        v.sort_by(|a, b| b.lan.is_some().cmp(&a.lan.is_some()).then(b.rssi.cmp(&a.rssi)).then(a.name.cmp(&b.name)));
        v
    }

    /// Réponse de l'utilisateur à la question affichée.
    pub fn decide(&self, accept: bool) {
        if let Some(tx) = self.decision.lock().unwrap().take() {
            let _ = tx.send(accept);
        }
    }

    // ------------------------------------------------------------ réception

    fn handle_request(self: &Arc<Self>, req: Request, via_lan: bool) -> Reply {
        let refuse = Reply { token: req.token.clone(), ok: false, host: None, lan: vec![] };
        if let Some(old) = req.text.as_deref().and_then(|t| t.strip_prefix(RELAY_PREFIX)) {
            if via_lan {
                return refuse;
            }
            let old = old.to_string();
            return self.handle_relay(req, &old).unwrap_or_else(|e| {
                journal(&format!("réception (réseau du téléphone) : {e}"));
                self.incoming.lock().unwrap().remove(&old);
                self.set(Status::Done { ok: false, text: e, folder: None });
                refuse
            });
        }
        if req.validate().is_err() {
            return refuse;
        }
        // Une seule demande à la fois, et jamais pendant un transfert.
        if !matches!(self.status(), Status::Idle | Status::Done { .. }) || self.asking.swap(true, Ordering::SeqCst) {
            return refuse;
        }
        let r = self.handle_request_inner(req, via_lan);
        self.asking.store(false, Ordering::SeqCst);
        r
    }

    fn handle_request_inner(self: &Arc<Self>, req: Request, via_lan: bool) -> Reply {
        let refuse = Reply { token: req.token.clone(), ok: false, host: None, lan: vec![] };
        let name: String = req.name.chars().filter(|c| !c.is_control()).take(40).collect();
        let total: u64 = req.files.iter().map(|f| f.1).sum();
        let summary = match req.files.len() {
            0 => req.text.clone().unwrap_or_default(),
            1 => format!("{} · {}", safe_name(&req.files[0].0), human(total)),
            n => format!("{n} fichiers · {}", human(total)),
        };
        let (tx, rx) = channel();
        *self.decision.lock().unwrap() = Some(tx);
        self.set(Status::Asking { from: name.clone(), kind: if req.kind == "phone" { KIND_PHONE } else { KIND_PC }, summary });
        // Acceptation automatique : uniquement dans les versions de test.
        #[cfg(debug_assertions)]
        if std::env::var("GLASSDROP_AUTO_ACCEPT").is_ok() {
            self.decide(true);
        }
        let accepted = rx.recv_timeout(Duration::from_secs(60)).unwrap_or(false);
        *self.decision.lock().unwrap() = None;
        if !accepted {
            self.set(Status::Idle);
            return refuse;
        }
        self.set(Status::Receiving { name: req.files.first().map(|f| f.0.clone()).unwrap_or_default(), index: 0, total: req.files.len(), got: 0, size: 0 });

        if let Some(host) = req.host.clone() {
            // L'expéditeur héberge (PC → PC) : on va chercher les fichiers.
            let me = self.clone();
            std::thread::spawn(move || me.pull_all(req, host));
            return Reply { token: refuse.token, ok: true, host: None, lan: lan_ips() };
        }
        // L'expéditeur va déposer les fichiers : seul ce jeton y est autorisé, 10 min.
        self.incoming.lock().unwrap().insert(
            req.token.clone(),
            Incoming { files: req.files.clone(), count: 0, from: name, busy: false, expires: Instant::now() + Duration::from_secs(600) },
        );
        if via_lan {
            return Reply { token: refuse.token, ok: true, host: None, lan: lan_ips() };
        }
        // L'expéditeur (un téléphone) viendra déposer les fichiers sur notre réseau temporaire.
        match wfd::host(&self.ident) {
            Ok(h) => {
                let info = h.info.clone();
                *self.hotspot.lock().unwrap() = Some(h);
                self.stop_hotspot_later(Duration::from_secs(300));
                Reply { token: refuse.token, ok: true, host: Some(info), lan: lan_ips() }
            }
            Err(e) => {
                self.incoming.lock().unwrap().remove(&req.token);
                self.set(Status::Done { ok: false, text: e, folder: None });
                refuse
            }
        }
    }

    /// Plan B de la réception : le téléphone n'a pas pu rejoindre notre réseau
    /// Wi-Fi Direct. Il a créé le sien ; on le rejoint, et on lui donne notre
    /// adresse sur ce réseau pour qu'il dépose les fichiers.
    fn handle_relay(self: &Arc<Self>, req: Request, old: &str) -> Result<Reply, String> {
        let ok_token = |t: &str| t.len() >= 16 && t.len() <= 64 && t.bytes().all(|c| c.is_ascii_hexdigit());
        if !ok_token(&req.token) || !ok_token(old) {
            return Err("demande invalide".into());
        }
        // Seulement pour une demande que l'utilisateur a déjà acceptée, pas encore commencée.
        let known = self.incoming.lock().unwrap().get(old).map(|i| i.count == 0 && i.expires > Instant::now()).unwrap_or(false);
        if !known {
            return Err("demande inconnue".into());
        }
        let host = req.host.clone().ok_or("réseau du téléphone manquant")?;
        host.validate_peer().map_err(|e| e.to_string())?;
        self.hotspot.lock().unwrap().take();
        self.set(Status::Waiting { to: format!("{} (Wi-Fi)", req.name.chars().filter(|c| !c.is_control()).take(40).collect::<String>()) });
        let joined = wfd::join_peer(&host)?;
        // Notre adresse sur le réseau du téléphone : celle qui sert à le joindre.
        let phone: std::net::Ipv4Addr = host.ip.parse().map_err(|_| "adresse invalide".to_string())?;
        let mut mine = None;
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(8) {
            if let Ok(u) = std::net::UdpSocket::bind("0.0.0.0:0") {
                if u.connect((phone, host.port)).is_ok() {
                    if let Ok(SocketAddr::V4(a)) = u.local_addr() {
                        if a.ip().octets()[..3] == phone.octets()[..3] {
                            mine = Some(a.ip().to_string());
                            break;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        let mine = mine.ok_or("adresse sur le réseau du téléphone introuvable")?;
        *self.peer_net.lock().unwrap() = Some(PeerNet(joined));
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(300));
            me.peer_net.lock().unwrap().take();
        });
        if let Some(name) = self.incoming.lock().unwrap().get(old).map(|i| i.files.first().map(|f| f.0.clone()).unwrap_or_default()) {
            self.set(Status::Receiving { name, index: 0, total: req.files.len(), got: 0, size: 0 });
        }
        Ok(Reply { token: req.token, ok: true, host: None, lan: vec![mine] })
    }

    fn pull_all(self: Arc<Self>, req: Request, host: HostInfo) {
        let dir = downloads_dir();
        let mut _joined = None;
        let addr = match same_subnet_reachable(&req.lan, host.port) {
            Some(a) => a,
            None => match wfd::join(&host) {
                Ok(j) => {
                    _joined = Some(j);
                    match format!("{}:{}", host.ip, host.port).parse::<SocketAddr>() {
                        Ok(a) => a,
                        Err(_) => return self.set(Status::Done { ok: false, text: "adresse invalide".into(), folder: None }),
                    }
                }
                Err(e) => return self.set(Status::Done { ok: false, text: e, folder: None }),
            },
        };
        let total = req.files.len();
        for i in 0..total {
            let me = self.clone();
            let mut last = Instant::now() - Duration::from_secs(1);
            let r = net::pull(addr, &req.token, i, req.files[i].1, &dir, |name, got, size| {
                if last.elapsed() > Duration::from_millis(40) || got == size {
                    last = Instant::now();
                    me.set(Status::Receiving { name: name.to_string(), index: i, total, got, size });
                }
            });
            if let Err(e) = r {
                return self.set(Status::Done { ok: false, text: e, folder: None });
            }
        }
        let from: String = req.name.chars().filter(|c| !c.is_control()).take(40).collect();
        let text = if total > 1 { format!("{total} fichiers reçus de {from}") } else { format!("Reçu de {from}") };
        self.set(Status::Done { ok: true, text, folder: Some(dir) });
    }

    fn stop_hotspot_later(self: &Arc<Self>, after: Duration) {
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(after);
            me.hotspot.lock().unwrap().take();
        });
    }

    // ------------------------------------------------------------ envoi

    pub fn send(self: &Arc<Self>, target: Device, files: Vec<PathBuf>) {
        let me = self.clone();
        std::thread::spawn(move || {
            let r = me.send_inner(&target, files);
            if let Err(e) = r {
                journal(&format!("envoi à {} ({}) : {e}", target.name, if target.lan.is_some() { "même Wi-Fi" } else { "Bluetooth" }));
                me.set(Status::Done { ok: false, text: e, folder: None });
            }
            // Laisse le temps à l'autre appareil de finir avant de couper le réseau.
            std::thread::sleep(Duration::from_secs(2));
            me.hotspot.lock().unwrap().take();
        });
    }

    fn send_inner(self: &Arc<Self>, target: &Device, files: Vec<PathBuf>) -> Result<(), String> {
        let metas: Vec<(String, u64)> = files
            .iter()
            .map(|p| (p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)))
            .collect();
        let mut req = Request {
            v: 2,
            token: random_hex(8),
            id: self.ident.id.clone(),
            name: self.ident.name.clone(),
            kind: "pc".into(),
            files: metas,
            text: None,
            host: None,
            lan: lan_ips(),
        };
        self.set(Status::Waiting { to: target.name.clone() });

        // Même réseau : tout passe par HTTP, sans Bluetooth ni réseau temporaire.
        if let Some(addr) = target.lan {
            let reply = net::ask(addr, &req)?;
            if !reply.ok {
                return Err(format!("{} a refusé", target.name));
            }
            return self.push_all(addr, &req.token, &files, &target.name);
        }

        // Un PC héberge toujours le réseau temporaire quand il envoie.
        let hs = wfd::host(&self.ident)?;
        req.host = Some(hs.info.clone());
        *self.hotspot.lock().unwrap() = Some(hs);
        self.outgoing.lock().unwrap().insert(req.token.clone(), Outgoing { served: vec![false; files.len()], files: files.clone(), last: Instant::now() });
        // Décision (60 s max), puis le téléphone tente de rejoindre notre réseau.
        let reply = ble::send_request(target, &req, Duration::from_secs(150))?;
        if !reply.ok {
            self.outgoing.lock().unwrap().remove(&req.token);
            return Err(format!("{} a refusé", target.name));
        }
        if let Some(h) = reply.host.clone() {
            // Le téléphone n'a pas pu rejoindre notre réseau : il a créé le
            // sien. On le rejoint et on dépose les fichiers.
            self.outgoing.lock().unwrap().remove(&req.token);
            self.hotspot.lock().unwrap().take();
            self.set(Status::Waiting { to: format!("{} (Wi-Fi)", target.name) });
            let joined = wfd::join_peer(&h)?;
            let addr: SocketAddr = format!("{}:{}", h.ip, h.port).parse().map_err(|_| "adresse invalide".to_string())?;
            let r = self.push_all(addr, &req.token, &files, &target.name);
            drop(joined);
            return r;
        }
        // Le destinataire vient chercher les fichiers : on attend la fin.
        self.set(Status::Sending { name: req.files[0].0.clone(), index: 0, total: files.len(), sent: 0, size: req.files[0].1 });
        loop {
            std::thread::sleep(Duration::from_millis(300));
            let mut out = self.outgoing.lock().unwrap();
            let Some(o) = out.get(&req.token) else { return Err("transfert annulé".into()) };
            if o.served.iter().all(|s| *s) {
                out.remove(&req.token);
                drop(out);
                let text = if files.len() > 1 { format!("{} fichiers envoyés à {}", files.len(), target.name) } else { format!("Envoyé à {}", target.name) };
                self.set(Status::Done { ok: true, text, folder: None });
                return Ok(());
            }
            if o.last.elapsed() > Duration::from_secs(60) {
                out.remove(&req.token);
                return Err(format!("{} ne répond plus", target.name));
            }
        }
    }

    fn push_all(self: &Arc<Self>, addr: SocketAddr, token: &str, files: &[PathBuf], to: &str) -> Result<(), String> {
        let total = files.len();
        for (i, f) in files.iter().enumerate() {
            let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let mut last = Instant::now() - Duration::from_secs(1);
            net::push(addr, token, f, |sent, size| {
                if last.elapsed() > Duration::from_millis(40) || sent == size {
                    last = Instant::now();
                    self.set(Status::Sending { name: name.clone(), index: i, total, sent, size });
                }
            })?;
        }
        let text = if total > 1 { format!("{total} fichiers envoyés à {to}") } else { format!("Envoyé à {to}") };
        self.set(Status::Done { ok: true, text, folder: None });
        Ok(())
    }

    // ------------------------------------------------------------ serveur HTTP

    fn serve(self: Arc<Self>) {
        let Ok(l) = TcpListener::bind(("0.0.0.0", PORT)) else { return };
        for s in l.incoming().flatten() {
            // Seuls les pairs du réseau local (ou du réseau temporaire) sont servis.
            // (La boucle locale n'est acceptée que dans les versions de test.)
            let local = s.peer_addr().map(|a| is_local_peer(&a.ip()) || (cfg!(debug_assertions) && a.ip().is_loopback())).unwrap_or(false);
            if !local || self.connections.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                continue;
            }
            self.connections.fetch_add(1, Ordering::SeqCst);
            let me = self.clone();
            std::thread::spawn(move || {
                let _ = me.handle_conn(s);
                me.connections.fetch_sub(1, Ordering::SeqCst);
            });
        }
    }

    fn handle_conn(self: &Arc<Self>, mut s: TcpStream) -> std::io::Result<()> {
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
        let mut r = BufReader::with_capacity(256 * 1024, s.try_clone()?);
        let mut line = String::new();
        net::read_line_limited(&mut r, &mut line)?;
        let h: HashMap<String, String> = net::read_headers(&mut r)?;
        let mut parts = line.split_whitespace();
        let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let respond = |s: &mut TcpStream, code: &str, ctype: &str, body: &[u8]| -> std::io::Result<()> {
            write!(s, "HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
            s.write_all(body)
        };
        let len: u64 = h.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);

        match (method, path.split('?').next().unwrap_or("")) {
            ("GET", "/ping") => respond(&mut s, "200 OK", "text/plain", b"GlassDrop"),
            ("POST", "/ask") => {
                if len > 64 * 1024 {
                    return respond(&mut s, "413 Payload Too Large", "text/plain", b"demande trop grande");
                }
                let mut body = vec![0u8; len as usize];
                r.read_exact(&mut body)?;
                match serde_json::from_slice::<Request>(&body) {
                    Ok(req) => {
                        let reply = self.handle_request(req, true);
                        respond(&mut s, "200 OK", "application/json", &serde_json::to_vec(&reply).unwrap_or_default())
                    }
                    Err(_) => respond(&mut s, "400 Bad Request", "text/plain", b"demande illisible"),
                }
            }
            ("POST", "/upload") => {
                let token = h.get("x-token").cloned().unwrap_or_default();
                // Le jeton doit être connu, et le fichier doit être le suivant de
                // la liste acceptée, à la taille exacte annoncée.
                let (index, total, from, name) = {
                    let mut inc = self.incoming.lock().unwrap();
                    let Some(i) = inc.get_mut(&token).filter(|i| !i.busy && i.expires > Instant::now()) else {
                        return respond(&mut s, "403 Forbidden", "text/plain", b"non autorise");
                    };
                    let Some((expected_name, expected_size)) = i.files.get(i.count).cloned() else {
                        return respond(&mut s, "403 Forbidden", "text/plain", b"non autorise");
                    };
                    if h.get("content-length").is_none() || len != expected_size {
                        return respond(&mut s, "400 Bad Request", "text/plain", b"taille differente de l'annonce");
                    }
                    i.busy = true;
                    (i.count, i.files.len(), i.from.clone(), safe_name(&expected_name))
                };
                let release = |me: &Self| {
                    if let Some(i) = me.incoming.lock().unwrap().get_mut(&token) {
                        i.busy = false;
                    }
                };
                let dir = downloads_dir();
                let tmp = dir.join(format!(".{}.glassdrop-partiel", random_hex(6)));
                let mut out = match std::fs::File::create(&tmp) {
                    Ok(f) => f,
                    Err(e) => {
                        release(self);
                        return Err(e);
                    }
                };
                let mut buf = vec![0u8; 256 * 1024];
                let mut got = 0u64;
                let mut last = Instant::now() - Duration::from_secs(1);
                while got < len {
                    let n = match r.read(&mut buf[..(len - got).min(256 * 1024) as usize]) {
                        Ok(n) => n,
                        Err(_) => 0,
                    };
                    if n == 0 || out.write_all(&buf[..n]).is_err() {
                        break;
                    }
                    got += n as u64;
                    if last.elapsed() > Duration::from_millis(40) || got == len {
                        last = Instant::now();
                        self.set(Status::Receiving { name: name.clone(), index, total, got, size: len });
                    }
                }
                drop(out);
                if got != len {
                    let _ = std::fs::remove_file(&tmp);
                    self.incoming.lock().unwrap().remove(&token);
                    self.set(Status::Done { ok: false, text: "transfert interrompu".into(), folder: None });
                    self.peer_net.lock().unwrap().take();
                    return Ok(());
                }
                let path = unique_path(&dir, &name);
                if let Err(e) = std::fs::rename(&tmp, &path) {
                    let _ = std::fs::remove_file(&tmp);
                    release(self);
                    return Err(e);
                }
                respond(&mut s, "200 OK", "text/plain", b"OK")?;
                let finished = {
                    let mut inc = self.incoming.lock().unwrap();
                    match inc.get_mut(&token) {
                        Some(e) => {
                            e.count += 1;
                            e.busy = false;
                            e.count >= e.files.len()
                        }
                        None => false,
                    }
                };
                if finished {
                    self.incoming.lock().unwrap().remove(&token);
                    let text = if total > 1 { format!("{total} fichiers reçus de {from}") } else { format!("Reçu de {from}") };
                    self.set(Status::Done { ok: true, text, folder: Some(dir) });
                    self.hotspot.lock().unwrap().take();
                    // Laisse partir la réponse « 200 OK » avant de quitter son réseau.
                    let me = self.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(800));
                        me.peer_net.lock().unwrap().take();
                    });
                }
                Ok(())
            }
            ("GET", "/pull") => {
                let q: HashMap<String, String> = path
                    .split_once('?')
                    .map(|(_, q)| q.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect())
                    .unwrap_or_default();
                let token = q.get("token").cloned().unwrap_or_default();
                let i: usize = q.get("i").and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
                let (file, total) = {
                    let out = self.outgoing.lock().unwrap();
                    match out.get(&token).and_then(|o| o.files.get(i).map(|f| (f.clone(), o.files.len()))) {
                        Some(x) => x,
                        None => return respond(&mut s, "403 Forbidden", "text/plain", b"non autorise"),
                    }
                };
                let mut f = std::fs::File::open(&file)?;
                let size = f.metadata()?.len();
                let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nX-Filename: {}\r\nConnection: close\r\n\r\n", net::percent_encode(&name))?;
                let mut buf = vec![0u8; 256 * 1024];
                let mut sent = 0u64;
                let mut last = Instant::now() - Duration::from_secs(1);
                loop {
                    let n = f.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    s.write_all(&buf[..n])?;
                    sent += n as u64;
                    if last.elapsed() > Duration::from_millis(40) || sent == size {
                        last = Instant::now();
                        if let Some(o) = self.outgoing.lock().unwrap().get_mut(&token) {
                            o.last = Instant::now();
                        }
                        self.set(Status::Sending { name: name.clone(), index: i, total, sent, size });
                    }
                }
                if sent == size {
                    if let Some(o) = self.outgoing.lock().unwrap().get_mut(&token) {
                        o.served[i] = true;
                    }
                }
                Ok(())
            }
            _ => respond(&mut s, "404 Not Found", "text/plain", b"inconnu"),
        }
    }
}

/// Journal des échecs : %APPDATA%\GlassDrop\journal.txt (gardé court).
pub fn journal(line: &str) {
    let path = crate::proto::data_dir().join("journal.txt");
    let mut old = std::fs::read_to_string(&path).unwrap_or_default();
    if old.len() > 64 * 1024 {
        old = old[old.len() - 32 * 1024..].to_string();
        if let Some(i) = old.find('\n') {
            old = old[i + 1..].to_string();
        }
    }
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = std::fs::write(&path, format!("{old}[{t}] {line}\n"));
}
