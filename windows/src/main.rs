#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! GlassDrop (Windows) : une zone de dépôt en verre, cachée au-dessus du bord
//! supérieur de l'écran, qui sort quand on approche un fichier et l'envoie au
//! téléphone ou au PC le plus proche, par Bluetooth + Wi-Fi Direct ou par le
//! réseau local.
//!
//! Utilisation :
//!   glassdrop.exe                         lance la zone de dépôt (icône dans la barre des tâches)
//!   glassdrop.exe --list                  appareils GlassDrop à proximité
//!   glassdrop.exe --send fichier.pdf --to nom   envoi sans interface
//!   glassdrop.exe --render near sortie.png     capture d'un état sur le fond d'écran


mod ble;
mod engine;
mod net;
mod proto;
mod render;
mod wfd;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use engine::{Engine, Status};
use render::{Backdrop, Chip, Content, Fonts, Frame};
use windows::core::{w, implement, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Taille de la fenêtre en unités logiques (96 dpi). Elle est presque
/// entièrement transparente : seule la pilule est visible.
const LW: f32 = 760.0;
const LH: f32 = 300.0;
const CX: f32 = LW / 2.0;
const TIMER_ID: usize = 1;
const WM_APP_WAKE: u32 = WM_APP + 1;
const WM_APP_TRAY: u32 = WM_APP + 2;
const WM_APP_RESET: u32 = WM_APP + 3;


#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Idle,
    Peek,
    Near,
    Ask,
    Sending,
    Done,
}

/// Géométrie cible (haut, largeur, hauteur, rayon) en unités logiques.
fn geom(s: State) -> [f32; 4] {
    match s {
        State::Idle => [-80.0, 120.0, 44.0, 22.0],
        State::Peek => [10.0, 230.0, 46.0, 23.0],
        State::Near => [12.0, 480.0, 168.0, 40.0],
        State::Ask => [12.0, 600.0, 84.0, 42.0],
        State::Sending => [12.0, 420.0, 74.0, 37.0],
        State::Done => [12.0, 340.0, 54.0, 27.0],
    }
}

/// Ressort légèrement sous-amorti : c'est lui qui donne le rebond "liquide".
#[derive(Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
}
impl Spring {
    fn step(&mut self, target: f32, dt: f32) {
        let (k, c) = (260.0, 21.0);
        let a = k * (target - self.x) - c * self.v;
        self.v += a * dt;
        self.x += self.v * dt;
    }
    fn settled(&self, target: f32) -> bool {
        (self.x - target).abs() < 0.25 && self.v.abs() < 0.6
    }
}

struct Gdi {
    screen: HDC,
    cap_dc: HDC,
    cap_bits: *mut u8,
    out_dc: HDC,
    out_bits: *mut u8,
    w: i32,
    h: i32,
}

unsafe fn dib(screen: HDC, w: i32, h: i32) -> (HDC, *mut u8) {
    let dc = CreateCompatibleDC(screen);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0).expect("CreateDIBSection");
    SelectObject(dc, HGDIOBJ(bmp.0));
    (dc, bits as *mut u8)
}

impl Gdi {
    unsafe fn new(w: i32, h: i32) -> Gdi {
        let screen = GetDC(HWND::default());
        let (cap_dc, cap_bits) = dib(screen, w, h);
        let (out_dc, out_bits) = dib(screen, w, h);
        Gdi { screen, cap_dc, cap_bits, out_dc, out_bits, w, h }
    }
}

struct App {
    hwnd: HWND,
    scale: f32,
    x: i32,
    y: i32,
    gdi: Gdi,
    fonts: Fonts,
    state: State,
    sp: [Spring; 4],
    content: Content,
    content_t: f32,
    ripple: Option<f32>,
    armed: bool,
    last: Instant,
    state_at: Instant,
    engine: Arc<Engine>,
    /// Appareils affichés dans la zone de dépôt (même ordre que les bulles).
    shown: Vec<proto::Device>,
    hover: Option<usize>,
    fast: Option<bool>,
    dirty: bool,
    drawn_empty: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(a) = a.as_mut() {
                f(a);
            }
        }
    });
}

fn human(n: u64) -> String {
    let f = n as f64;
    if f >= 1e9 { format!("{:.1} Go", f / 1e9) } else if f >= 1e6 { format!("{:.1} Mo", f / 1e6) } else { format!("{:.0} Ko", f / 1e3) }
}

impl App {
    fn go(&mut self, s: State, c: Content) {
        if s != self.state {
            self.state = s;
            self.state_at = Instant::now();
            self.content_t = -0.06;
        }
        if c != self.content {
            self.content = c;
            self.dirty = true;
        }
    }

    fn pick_content(&mut self) -> Content {
        self.shown = self.engine.nearby().into_iter().take(4).collect();
        if self.hover.map(|h| h >= self.shown.len()).unwrap_or(false) {
            self.hover = None;
        }
        if self.shown.is_empty() {
            let sub = match self.engine.ble_ok.lock().unwrap().clone() {
                Some(_) => "Allumez le Bluetooth, ou ouvrez GlassDrop sur l'autre appareil".to_string(),
                None => "Ouvrez GlassDrop sur l'autre appareil".to_string(),
            };
            return Content::Near { title: "Aucun appareil à proximité".into(), sub, ok: false };
        }
        let title = match self.hover {
            Some(i) => format!("Lâchez pour envoyer à {}", self.shown[i].name),
            None if self.shown.len() == 1 => format!("Lâchez pour envoyer à {}", self.shown[0].name),
            None => "Glissez sur un appareil".into(),
        };
        let chips = self.shown.iter().map(|d| Chip { name: d.name.clone(), phone: d.kind == proto::KIND_PHONE, lan: d.lan.is_some() }).collect();
        let hover = if self.shown.len() == 1 && self.hover.is_none() { Some(0) } else { self.hover };
        Content::Pick { title, chips, hover }
    }

    /// Recopie l'état du moteur (transferts, demandes) dans la pilule.
    fn sync_engine(&mut self) {
        if matches!(self.state, State::Peek | State::Near) {
            if self.state == State::Near {
                let c = self.pick_content();
                self.go(State::Near, c);
            }
            return;
        }
        match self.engine.status() {
            Status::Idle => {
                if self.state != State::Idle {
                    self.go(State::Idle, Content::None);
                }
            }
            Status::Asking { from, kind, summary } => {
                let hover = match &self.content {
                    Content::Ask { hover, .. } => *hover,
                    _ => 0,
                };
                self.go(State::Ask, Content::Ask { from, phone: kind == proto::KIND_PHONE, summary, hover });
            }
            Status::Waiting { to } => self.go(State::Sending, Content::Sending { name: format!("En attente de {to}…"), progress: 0.0, right: String::new() }),
            Status::Sending { name, index, total, sent, size } | Status::Receiving { name, index, total, got: sent, size } => {
                let p = if size > 0 { sent as f32 / size as f32 } else { 0.0 };
                let pct = if size > 0 { format!("{} %", (p * 100.0).round() as i32) } else { "…".into() };
                let right = if total > 1 { format!("{}/{} · {pct}", index + 1, total) } else { pct };
                self.go(State::Sending, Content::Sending { name, progress: p, right });
            }
            Status::Done { ok, text, folder } => {
                let text = if ok { text } else { format!("Échec : {text}") };
                self.go(State::Done, Content::Done { ok, text });
                let keep = if folder.is_some() { 5000 } else { 2600 };
                if self.engine.status_age() > Duration::from_millis(keep) {
                    self.engine.clear_done();
                }
            }
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;

        // Armement : bouton gauche enfoncé près du haut de l'écran. La fenêtre
        // devient alors "attrapable" pour que Windows lui propose le glisser.
        let lbtn = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let in_zone = pt.x >= self.x && pt.x < self.x + self.gdi.w && pt.y >= self.y - 2 && pt.y < self.y + self.gdi.h + (140.0 * self.scale) as i32;
        let dragging = matches!(self.state, State::Peek | State::Near);
        let busy = matches!(self.state, State::Ask | State::Sending);
        let armed = (lbtn && in_zone && !busy) || dragging;
        if armed != self.armed {
            self.armed = armed;
            self.dirty = true;
        }
        if !lbtn && dragging && self.state_at.elapsed() > Duration::from_millis(300) {
            self.go(State::Idle, Content::None);
        }
        // Survol des boutons Accepter / Refuser.
        if self.state == State::Ask {
            let (lx, ly) = self.logical(pt.x, pt.y);
            let h = self.ask_hit(lx, ly);
            if let Content::Ask { hover, .. } = &mut self.content {
                if *hover != h {
                    *hover = h;
                    self.dirty = true;
                }
            }
        }
        self.sync_engine();

        let g = geom(self.state);
        for _ in 0..2 {
            for i in 0..4 {
                self.sp[i].step(g[i], dt / 2.0);
            }
        }
        let settled = (0..4).all(|i| self.sp[i].settled(g[i]));
        if settled {
            for i in 0..4 {
                self.sp[i] = Spring { x: g[i], v: 0.0 };
            }
        }
        self.content_t += dt;
        if let Some(r) = self.ripple.as_mut() {
            *r += dt / 0.9;
            if *r >= 1.0 {
                self.ripple = None;
            }
        }
        let animating = !settled || self.content_t < 0.4 || self.ripple.is_some();
        if animating || self.dirty {
            self.draw();
            self.dirty = false;
        }
        let want_fast = animating || self.armed || self.state == State::Ask || self.state == State::Near;
        if self.fast != Some(want_fast) {
            self.fast = Some(want_fast);
            unsafe {
                SetTimer(self.hwnd, TIMER_ID, if want_fast { 15 } else { 60 }, None);
            }
        }
    }

    fn logical(&self, x: i32, y: i32) -> (f32, f32) {
        ((x - self.x) as f32 / self.scale, (y - self.y) as f32 / self.scale)
    }

    fn ask_hit(&self, lx: f32, ly: f32) -> u8 {
        let g = geom(State::Ask);
        let b = render::ask_buttons(CX, g[0], g[1], g[2]);
        for (k, (x, y, w, h)) in b.iter().enumerate() {
            if lx >= *x && lx <= x + w && ly >= *y && ly <= y + h {
                return k as u8 + 1;
            }
        }
        0
    }

    fn click(&mut self, sx: i32, sy: i32) {
        let (lx, ly) = self.logical(sx, sy);
        match self.state {
            State::Ask => match self.ask_hit(lx, ly) {
                1 => self.engine.decide(false),
                2 => self.engine.decide(true),
                _ => {}
            },
            State::Done => {
                if let Status::Done { folder: Some(f), .. } = self.engine.status() {
                    let _ = std::process::Command::new("explorer").arg(f).spawn();
                }
                self.engine.clear_done();
            }
            _ => {}
        }
        self.tick();
    }

    fn draw(&mut self) {
        let hidden = self.state == State::Idle && self.sp[0].x <= -60.0 && self.ripple.is_none();
        if hidden && !self.armed {
            if self.drawn_empty {
                return;
            }
            self.drawn_empty = true;
        } else {
            self.drawn_empty = false;
        }
        let (w, h) = (self.gdi.w, self.gdi.h);
        unsafe {
            if !hidden {
                let _ = BitBlt(self.gdi.cap_dc, 0, 0, w, h, self.gdi.screen, self.x, self.y, ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0));
                let _ = GdiFlush();
            }
        }
        let cap = unsafe { std::slice::from_raw_parts(self.gdi.cap_bits, (w * h * 4) as usize) };
        let ca = ((self.content_t) / 0.22).clamp(0.0, 1.0);
        let frame = Frame {
            width: w as u32,
            height: h as u32,
            scale: self.scale,
            cx: CX,
            top: self.sp[0].x,
            w: self.sp[1].x,
            h: self.sp[2].x,
            r: self.sp[3].x,
            content: &self.content,
            content_alpha: ca,
            ripple: self.ripple.map(|t| (t, CX - 230.0, 12.0, 460.0, 156.0, 40.0)),
            catch_all: self.armed,
        };
        let pix = if hidden && !self.armed {
            tiny_skia::Pixmap::new(w as u32, h as u32).unwrap()
        } else {
            render::render(&frame, &Backdrop { w: w as usize, h: h as usize, bgra: cap }, &self.fonts)
        };
        unsafe {
            let out = std::slice::from_raw_parts_mut(self.gdi.out_bits, (w * h * 4) as usize);
            for (o, p) in out.chunks_exact_mut(4).zip(pix.data().chunks_exact(4)) {
                o[0] = p[2];
                o[1] = p[1];
                o[2] = p[0];
                o[3] = p[3];
            }
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let dst = POINT { x: self.x, y: self.y };
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let _ = UpdateLayeredWindow(self.hwnd, self.gdi.screen, Some(&dst), Some(&size), self.gdi.out_dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }

    fn drag_enter(&mut self, has_files: bool, x: i32, y: i32) {
        if !has_files || matches!(self.state, State::Sending | State::Ask) {
            return;
        }
        self.go(State::Peek, Content::Peek { label: "Envoyer à proximité".into() });
        self.drag_over(x, y);
    }

    fn drag_over(&mut self, x: i32, y: i32) {
        if !matches!(self.state, State::Peek | State::Near) {
            return;
        }
        let (lx, ly) = self.logical(x, y);
        let near = (lx - CX).abs() < 280.0 && ly < 12.0 + 168.0 + 30.0;
        if near {
            let n = self.shown.len().max(self.engine.nearby().len().min(4));
            let centers = render::chip_centers(n, CX, geom(State::Near)[0]);
            self.hover = centers.iter().position(|(cx, cy)| (lx - cx).abs() < 52.0 && (ly - cy).abs() < 60.0);
            if self.state != State::Near {
                self.state = State::Near;
                self.state_at = Instant::now();
                self.content_t = -0.06;
            }
            let c = self.pick_content();
            self.go(State::Near, c);
        } else {
            self.hover = None;
            self.go(State::Peek, Content::Peek { label: "Envoyer à proximité".into() });
        }
        self.tick();
    }

    fn drag_leave(&mut self) {
        if matches!(self.state, State::Peek | State::Near) {
            self.go(State::Idle, Content::None);
            self.tick();
        }
    }

    fn drop_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            self.go(State::Idle, Content::None);
            return;
        }
        let target = match self.hover {
            Some(i) => self.shown.get(i).cloned(),
            None if self.shown.len() == 1 => self.shown.first().cloned(),
            None => None,
        };
        self.hover = None;
        let Some(dev) = target else {
            let msg = if self.shown.is_empty() { "Aucun appareil à proximité" } else { "Lâchez le fichier sur un appareil" };
            self.go(State::Done, Content::Done { ok: false, text: msg.into() });
            self.state_at = Instant::now();
            // Le moteur est inactif : on revient seul au repos.
            let hwnd = self.hwnd.0 as isize;
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(2200));
                unsafe {
                    let _ = PostMessageW(HWND(hwnd as *mut _), WM_APP_RESET, WPARAM(0), LPARAM(0));
                }
            });
            self.tick();
            return;
        };
        self.engine.send(dev, files);
        self.go(State::Sending, Content::Sending { name: "Préparation…".into(), progress: 0.0, right: String::new() });
        self.ripple = Some(0.0);
        self.tick();
    }
}

// ---------------------------------------------------------------- glisser-déposer OLE

fn hdrop_format() -> FORMATETC {
    FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

fn has_files(obj: Option<&IDataObject>) -> bool {
    obj.map(|o| unsafe { o.QueryGetData(&hdrop_format()).is_ok() }).unwrap_or(false)
}

fn files_of(obj: Option<&IDataObject>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(o) = obj else { return out };
    unsafe {
        if let Ok(mut medium) = o.GetData(&hdrop_format()) {
            let hdrop = HDROP(medium.u.hGlobal.0);
            let n = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..n {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(hdrop, i, Some(&mut buf));
                let p = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
                if p.is_file() {
                    out.push(p);
                }
            }
            ReleaseStgMedium(&mut medium);
        }
    }
    out
}

#[implement(IDropTarget)]
struct DropTarget;

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, obj: Option<&IDataObject>, _k: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) -> windows::core::Result<()> {
        let has = has_files(obj);
        with_app(|a| a.drag_enter(has, pt.x, pt.y));
        unsafe { *eff = if has { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        Ok(())
    }
    fn DragOver(&self, _k: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) -> windows::core::Result<()> {
        let mut ok = false;
        with_app(|a| {
            ok = matches!(a.state, State::Peek | State::Near);
            a.drag_over(pt.x, pt.y);
        });
        unsafe { *eff = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        Ok(())
    }
    fn DragLeave(&self) -> windows::core::Result<()> {
        with_app(|a| a.drag_leave());
        Ok(())
    }
    fn Drop(&self, obj: Option<&IDataObject>, _k: MODIFIERKEYS_FLAGS, _pt: &POINTL, eff: *mut DROPEFFECT) -> windows::core::Result<()> {
        let files = files_of(obj);
        let ok = !files.is_empty();
        with_app(|a| a.drop_files(files));
        unsafe { *eff = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        Ok(())
    }
}

// ---------------------------------------------------------------- fenêtre

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn tray_data(hwnd: HWND, tip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        hIcon: unsafe { LoadIconW(HINSTANCE::default(), IDI_APPLICATION).unwrap_or_default() },
        ..Default::default()
    };
    for (i, c) in tip.encode_utf16().take(127).enumerate() {
        nid.szTip[i] = c;
    }
    nid
}

fn tray_menu(hwnd: HWND) {
    let mut lines: Vec<String> = Vec::new();
    with_app(|a| {
        if let Some(e) = a.engine.ble_ok.lock().unwrap().clone() {
            lines.push(e);
        }
        let near = a.engine.nearby();
        if near.is_empty() {
            lines.push("Aucun appareil à proximité".into());
        }
        for d in near {
            let via = match (d.lan.is_some(), d.ble.is_some()) {
                (true, true) => "Wi-Fi + Bluetooth",
                (true, false) => "même Wi-Fi",
                _ => "Bluetooth",
            };
            lines.push(format!("{} · {via}", d.name));
        }
        lines.push(format!("Ce PC : {}", a.engine.ident.name));
    });
    unsafe {
        let menu = CreatePopupMenu().unwrap();
        for l in &lines {
            let label = wide(l);
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 1, PCWSTR(label.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Ouvrir le dossier des fichiers reçus"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Quitter GlassDrop"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
        let _ = DestroyMenu(menu);
        if cmd.0 == 3 {
            let _ = std::process::Command::new("explorer").arg(proto::downloads_dir()).spawn();
        }
        if cmd.0 == 2 {
            let nid = tray_data(hwnd, "");
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER | WM_APP_WAKE => {
            with_app(|a| a.tick());
            LRESULT(0)
        }
        WM_APP_RESET => {
            with_app(|a| {
                if a.state == State::Done && matches!(a.engine.status(), Status::Idle) {
                    a.go(State::Idle, Content::None);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            with_app(|a| a.click(pt.x, pt.y));
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let ev = (lp.0 & 0xffff) as u32;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                tray_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Démarre le moteur sur un fil à part (appartement COM multithread pour WinRT).
fn start_engine(hwnd: isize) -> Arc<Engine> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let e = Engine::start(move || unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), WM_APP_WAKE, WPARAM(0), LPARAM(0));
        });
        let _ = tx.send(e);
    });
    rx.recv().expect("moteur")
}

fn run_overlay() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None).expect("OleInitialize");
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: w!("GlassDropOverlay"),
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class);
        let scale = GetDpiForSystem() as f32 / 96.0;
        let (w, h) = ((LW * scale) as i32, (LH * scale) as i32);
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let (x, y) = ((sw - w) / 2, 0);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("GlassDropOverlay"),
            w!("GlassDrop"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        )
        .expect("CreateWindowExW");
        // Notre fenêtre n'apparaît pas dans les captures : on peut donc capturer
        // l'écran sous elle à chaque image pour le flou et la réfraction.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;

        let engine = start_engine(hwnd.0 as isize);
        let g = geom(State::Idle);
        let app = App {
            hwnd,
            scale,
            x,
            y,
            gdi: Gdi::new(w, h),
            fonts: Fonts::load(),
            state: State::Idle,
            sp: [0, 1, 2, 3].map(|i| Spring { x: g[i], v: 0.0 }),
            content: Content::None,
            content_t: 1.0,
            ripple: None,
            armed: false,
            last: Instant::now(),
            state_at: Instant::now(),
            engine,
            shown: Vec::new(),
            hover: None,
            fast: None,
            dirty: true,
            drawn_empty: false,
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| a.draw());
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let target: IDropTarget = DropTarget.into();
        RegisterDragDrop(hwnd, &target).expect("RegisterDragDrop");
        let nid = tray_data(hwnd, "GlassDrop · glissez un fichier vers le haut de l'écran");
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        SetTimer(hwnd, TIMER_ID, 60, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = RevokeDragDrop(hwnd);
        OleUninitialize();
    }
}

// ---------------------------------------------------------------- modes en ligne de commande

fn console() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn wallpaper(sw: u32, sh: u32) -> image::RgbImage {
    let mut buf = [0u16; 520];
    let path = unsafe {
        let _ = SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, Some(buf.as_mut_ptr() as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&buf[..n])
    };
    let mut candidates = vec![PathBuf::from(path)];
    if let Ok(ad) = std::env::var("APPDATA") {
        candidates.push(PathBuf::from(ad).join("Microsoft\\Windows\\Themes\\TranscodedWallpaper"));
    }
    for c in candidates {
        if let Ok(r) = image::ImageReader::open(&c).and_then(|r| r.with_guessed_format()) {
            if let Ok(img) = r.decode() {
                let img = img.to_rgb8();
                // Remplissage "cover" comme le bureau Windows.
                let k = (sw as f32 / img.width() as f32).max(sh as f32 / img.height() as f32);
                let (nw, nh) = ((img.width() as f32 * k).ceil() as u32, (img.height() as f32 * k).ceil() as u32);
                let big = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle);
                return image::imageops::crop_imm(&big, (nw - sw) / 2, (nh - sh) / 2, sw, sh).to_image();
            }
        }
    }
    image::RgbImage::from_pixel(sw, sh, image::Rgb([40, 60, 110]))
}

fn render_to_png(state: &str, out: &str) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32) };
    let (w, h) = ((LW * scale) as u32, (LH * scale) as u32);
    let (wx, wy) = ((sw - w) / 2, 0u32);
    let mut screen = wallpaper(sw, sh);
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let p = screen.get_pixel(wx + x, wy + y);
            let i = ((y * w + x) * 4) as usize;
            bgra[i] = p[2];
            bgra[i + 1] = p[1];
            bgra[i + 2] = p[0];
            bgra[i + 3] = 255;
        }
    }
    let (st, content, ripple) = match state {
        "peek" => (State::Peek, Content::Peek { label: "Envoyer à proximité".into() }, None),
        "near" => (
            State::Near,
            Content::Pick {
                title: "Lâchez pour envoyer à Pixel 8".into(),
                chips: vec![
                    Chip { name: "Pixel 8".into(), phone: true, lan: false },
                    Chip { name: "PC du salon".into(), phone: false, lan: true },
                    Chip { name: "Galaxy de Léa".into(), phone: true, lan: false },
                ],
                hover: Some(0),
            },
            None,
        ),
        "ask" => (State::Ask, Content::Ask { from: "Pixel 8".into(), phone: true, summary: "vacances.jpg · 4,2 Mo".into(), hover: 2 }, None),
        "sending" => (
            State::Sending,
            Content::Sending { name: "rapport-final.pdf".into(), progress: 0.62, right: "62 %".into() },
            Some((0.35, CX - 230.0, 12.0, 460.0, 156.0, 40.0)),
        ),
        "done" => (State::Done, Content::Done { ok: true, text: "Envoyé à Pixel 8".into() }, None),
        _ => (State::Idle, Content::None, None),
    };
    let g = geom(st);
    let fonts = Fonts::load();
    let frame = Frame { width: w, height: h, scale, cx: CX, top: g[0], w: g[1], h: g[2], r: g[3], content: &content, content_alpha: 1.0, ripple, catch_all: false };
    let pix = render::render(&frame, &Backdrop { w: w as usize, h: h as usize, bgra: &bgra }, &fonts);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let d = pix.data();
            let a = d[i + 3] as f32 / 255.0;
            let px = screen.get_pixel_mut(wx + x, wy + y);
            for c in 0..3 {
                px[c] = (d[i + c] as f32 + px[c] as f32 * (1.0 - a)).min(255.0) as u8;
            }
        }
    }
    // Recadrage autour de la zone, plus lisible qu'un écran entier.
    let m = (140.0 * scale) as u32;
    let cx0 = wx.saturating_sub(m);
    let cw = (w + 2 * m).min(sw - cx0);
    let ch = (h + (60.0 * scale) as u32).min(sh);
    let crop = image::imageops::crop_imm(&screen, cx0, 0, cw, ch).to_image();
    crop.save(out).expect("écriture PNG");
    println!("{out} ({}x{}, échelle {scale})", cw, ch);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();

    if let Some(state) = arg("--render") {
        console();
        let out = args.iter().position(|a| a == "--render").and_then(|i| args.get(i + 2)).cloned().unwrap_or_else(|| format!("{state}.png"));
        render_to_png(&state, &out);
        return;
    }
    if args.iter().any(|a| a == "--list") {
        console();
        let e = Engine::start(|| {});
        if let Some(err) = e.ble_ok.lock().unwrap().clone() {
            println!("{err}");
        }
        println!("Recherche pendant 8 s… (ce PC : {})", e.ident.name);
        std::thread::sleep(Duration::from_secs(8));
        let near = e.nearby();
        if near.is_empty() {
            println!("Aucun appareil trouvé.");
        }
        for d in near {
            println!("{} [{}] lan={:?} bluetooth={} rssi={}", d.name, d.kind_str(), d.lan, d.ble.is_some(), d.rssi);
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--send") {
        console();
        let files: Vec<PathBuf> = args[i + 1..].iter().take_while(|a| !a.starts_with("--")).map(PathBuf::from).collect();
        let to = arg("--to").unwrap_or_default().to_lowercase();
        let e = Engine::start(|| {});
        println!("Recherche de « {to} »…");
        let t = Instant::now();
        let dev = loop {
            if let Some(d) = e.nearby().into_iter().find(|d| to.is_empty() || d.name.to_lowercase().contains(&to)) {
                break d;
            }
            if t.elapsed() > Duration::from_secs(12) {
                eprintln!("Appareil introuvable.");
                std::process::exit(1);
            }
            std::thread::sleep(Duration::from_millis(300));
        };
        println!("Envoi à {} ({})", dev.name, if dev.lan.is_some() { "même Wi-Fi" } else { "Bluetooth + Wi-Fi Direct" });
        e.send(dev, files);
        let mut last = String::new();
        loop {
            std::thread::sleep(Duration::from_millis(200));
            let s = e.status();
            let line = match &s {
                Status::Waiting { to } => format!("En attente de la réponse de {to}…"),
                Status::Sending { name, sent, size, .. } => format!("{name} : {} %", if *size > 0 { sent * 100 / size } else { 0 } / 10 * 10),
                Status::Done { ok, text, .. } => {
                    println!("{}{text}", if *ok { "" } else { "Échec : " });
                    std::process::exit(if *ok { 0 } else { 1 });
                }
                _ => String::new(),
            };
            if line != last && !line.is_empty() {
                println!("{line}");
                last = line;
            }
        }
    }
    let _ = human(0);
    run_overlay();
}
