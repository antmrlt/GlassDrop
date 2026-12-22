//! Moteur de transfert : serveur HTTP, demandes (Bluetooth ou réseau local),
//! réseau temporaire, envoi et réception. L'interface lit `status()`.

use crate::ble;
use crate::net::{self, Devices};
use crate::proto::*;
use crate::wfd;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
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

struct Incoming {
    total: usize,
    count: usize,
    from: String,
}

pub struct Engine {
    pub ident: Arc<Identity>,
    pub devices: Devices,
    status: Mutex<Status>,
    status_at: Mutex<Instant>,
    decision: Mutex<Option<Sender<bool>>>,
    outgoing: Mutex<HashMap<String, Outgoing>>,
    incoming: Mutex<HashMap<String, Incoming>>,
    hotspot: Mutex<Option<wfd::Hotspot>>,
    wake: Box<dyn Fn() + Send + Sync>,
    pub ble_ok: Mutex<Option<String>>,
    _ble: Mutex<Option<SendBle>>,
}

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
            wake: Box::new(wake),
            ble_ok: Mutex::new(None),
            _ble: Mutex::new(None),
        });
        net::spawn_responder(ident.clone());
        net::spawn_discovery(ident.clone(), devices.clone());
        let srv = e.clone();
        std::thread::spawn(move || srv.serve());

        let eb = e.clone();
        let on_req: ble::OnRequest = Arc::new(move |req: Request| {
            let reply = eb.handle_request(req, false);
            ble::set_reply(&reply);
        });
        match ble::start(&ident, devices.clone(), on_req) {
            Ok(b) => *e._ble.lock().unwrap() = Some(SendBle(b)),
            Err(err) => *e.ble_ok.lock().unwrap() = Some(format!("Bluetooth indisponible : {}", err.message())),
        }
        // Oublie les appareils qui ne se manifestent plus.
        let ep = e.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(4));
            ep.devices.lock().unwrap().retain(|_, d| d.seen.elapsed() < Duration::from_secs(20));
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
        if !matches!(self.status(), Status::Idle | Status::Done { .. }) {
            return refuse;
        }
        let total: u64 = req.files.iter().map(|f| f.1).sum();
        let summary = match req.files.len() {
            0 => req.text.clone().unwrap_or_default(),
            1 => format!("{} · {}", req.files[0].0, human(total)),
            n => format!("{n} fichiers · {}", human(total)),
        };
        let (tx, rx) = channel();
        *self.decision.lock().unwrap() = Some(tx);
        self.set(Status::Asking { from: req.name.clone(), kind: if req.kind == "phone" { KIND_PHONE } else { KIND_PC }, summary });
        if std::env::var("GLASSDROP_AUTO_ACCEPT").is_ok() {
            self.decide(true);
        }
        let accepted = rx.recv_timeout(Duration::from_secs(60)).unwrap_or(false);
        *self.decision.lock().unwrap() = None;
        if !accepted {
            self.set(Status::Idle);
            return refuse;
        }
        self.incoming.lock().unwrap().insert(req.token.clone(), Incoming { total: req.files.len(), count: 0, from: req.name.clone() });
        self.set(Status::Receiving { name: req.files.first().map(|f| f.0.clone()).unwrap_or_default(), index: 0, total: req.files.len(), got: 0, size: 0 });

        if let Some(host) = req.host.clone() {
            // L'expéditeur héberge (PC → PC) : on va chercher les fichiers.
            let me = self.clone();
            std::thread::spawn(move || me.pull_all(req, host));
            return Reply { token: refuse.token, ok: true, host: None, lan: lan_ips() };
        }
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
                self.set(Status::Done { ok: false, text: e, folder: None });
                refuse
            }
        }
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
            let r = net::pull(addr, &req.token, i, &dir, |name, got, size| {
                if last.elapsed() > Duration::from_millis(40) || got == size {
                    last = Instant::now();
                    me.set(Status::Receiving { name: name.to_string(), index: i, total, got, size });
                }
            });
            if let Err(e) = r {
                return self.set(Status::Done { ok: false, text: e, folder: None });
            }
        }
        let text = if total > 1 { format!("{total} fichiers reçus de {}", req.name) } else { format!("Reçu de {}", req.name) };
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
        let reply = ble::send_request(target, &req, Duration::from_secs(70))?;
        if !reply.ok {
            self.outgoing.lock().unwrap().remove(&req.token);
            return Err(format!("{} a refusé", target.name));
        }
        if let Some(h) = reply.host {
            // Cas où le destinataire héberge malgré tout : on y dépose les fichiers.
            let addr = same_subnet_reachable(&reply.lan, h.port)
                .or_else(|| format!("{}:{}", h.ip, h.port).parse().ok())
                .ok_or("adresse invalide")?;
            return self.push_all(addr, &req.token, &files, &target.name);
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
            let me = self.clone();
            std::thread::spawn(move || {
                let _ = me.handle_conn(s);
            });
        }
    }

    fn handle_conn(self: &Arc<Self>, mut s: TcpStream) -> std::io::Result<()> {
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
        let mut r = BufReader::with_capacity(256 * 1024, s.try_clone()?);
        let mut line = String::new();
        r.read_line(&mut line)?;
        let mut h: HashMap<String, String> = HashMap::new();
        loop {
            let mut x = String::new();
            if r.read_line(&mut x)? == 0 || x.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = x.split_once(':') {
                h.insert(k.trim().to_lowercase(), v.trim().to_string());
            }
        }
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
                let mut body = vec![0u8; len.min(1 << 20) as usize];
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
                let (index, total, from) = {
                    let inc = self.incoming.lock().unwrap();
                    match inc.get(&token) {
                        Some(i) => (i.count, i.total, i.from.clone()),
                        None => return respond(&mut s, "403 Forbidden", "text/plain", b"non autorise"),
                    }
                };
                let name = safe_name(&net::percent_decode(h.get("x-filename").map(|s| s.as_str()).unwrap_or("fichier")));
                let dir = downloads_dir();
                let path = unique_path(&dir, &name);
                let tmp = path.with_extension("glassdrop-partiel");
                let mut out = std::fs::File::create(&tmp)?;
                let mut buf = vec![0u8; 256 * 1024];
                let mut got = 0u64;
                let mut last = Instant::now() - Duration::from_secs(1);
                while got < len {
                    let n = r.read(&mut buf[..(len - got).min(256 * 1024) as usize])?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n])?;
                    got += n as u64;
                    if last.elapsed() > Duration::from_millis(40) || got == len {
                        last = Instant::now();
                        self.set(Status::Receiving { name: name.clone(), index, total, got, size: len });
                    }
                }
                drop(out);
                if got != len {
                    let _ = std::fs::remove_file(&tmp);
                    self.set(Status::Done { ok: false, text: "transfert interrompu".into(), folder: None });
                    return Ok(());
                }
                std::fs::rename(&tmp, &path)?;
                respond(&mut s, "200 OK", "text/plain", b"OK")?;
                let finished = {
                    let mut inc = self.incoming.lock().unwrap();
                    let e = inc.get_mut(&token).unwrap();
                    e.count += 1;
                    e.count >= e.total
                };
                if finished {
                    self.incoming.lock().unwrap().remove(&token);
                    let text = if total > 1 { format!("{total} fichiers reçus de {from}") } else { format!("Reçu de {from}") };
                    self.set(Status::Done { ok: true, text, folder: Some(dir) });
                    self.hotspot.lock().unwrap().take();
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
