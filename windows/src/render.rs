//! Rendu "liquid glass" entièrement logiciel.
//!
//! Le fond capturé sous la fenêtre est flouté, saturé et réfracté sur les bords
//! de la pilule (effet de lentille), puis on dessine reflets, ombre, icônes et
//! texte. Le résultat est un Pixmap RGBA prémultiplié prêt pour
//! UpdateLayeredWindow.

use std::cell::Cell;

use fontdue::{Font, FontSettings};
use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, Point,
    SpreadMode, Stroke, Transform,
};

pub const INK: [u8; 3] = [0x14, 0x14, 0x1a];
pub const INK_SOFT: [u8; 3] = [0x3d, 0x3b, 0x4a];
const WHITE: [u8; 3] = [255, 255, 255];

thread_local! {
    /// Fond sombre sous le verre : contenu blanc (comme les maquettes).
    /// Fond clair : encre sombre, sinon le texte disparaîtrait.
    static DARK: Cell<bool> = const { Cell::new(true) };
}
fn dark() -> bool {
    DARK.with(|d| d.get())
}
/// Couleur principale du contenu.
fn fg() -> [u8; 3] {
    if dark() { WHITE } else { INK }
}
/// Couleur secondaire et son opacité.
fn soft() -> ([u8; 3], f32) {
    if dark() { (WHITE, 0.8) } else { (INK_SOFT, 1.0) }
}

pub struct Fonts {
    pub bold: Font,
    pub semi: Font,
}

impl Fonts {
    pub fn load() -> Fonts {
        let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()) + "\\Fonts\\";
        let load = |names: &[&str]| -> Font {
            for n in names {
                if let Ok(b) = std::fs::read(format!("{dir}{n}")) {
                    if let Ok(f) = Font::from_bytes(b, FontSettings::default()) {
                        return f;
                    }
                }
            }
            panic!("aucune police trouvée parmi {names:?}");
        };
        Fonts {
            bold: load(&["segoeuib.ttf", "arialbd.ttf"]),
            semi: load(&["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"]),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    None,
    Peek { label: String },
    /// Zone de dépôt avec les appareils proches ; `hover` = bulle sous le curseur.
    Pick { title: String, chips: Vec<Chip>, hover: Option<usize> },
    /// Quelqu'un veut nous envoyer quelque chose. hover : 0 rien, 1 Refuser, 2 Accepter.
    Ask { from: String, phone: bool, summary: String, hover: u8 },
    Sending { name: String, progress: f32, right: String },
    Done { ok: bool, text: String },
    /// Languette visible en haut de l'écran tant que l'étagère n'est pas vide.
    ShelfTab { count: usize },
    /// Étagère ouverte : fichiers mis de côté et appareils proches.
    Shelf { files: Vec<String>, devices: Vec<Chip>, hover: ShelfHit },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShelfHit {
    None,
    Clear,
    Tile(usize),
    Device(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub name: String,
    pub phone: bool,
    /// Vu sur le même réseau (sinon par Bluetooth).
    pub lan: bool,
    /// Bulle "Étagère" : garder les fichiers pour plus tard.
    pub shelf: bool,
}

// Étagère ouverte : 520 × 200 logiques, centrée en haut.
pub const SHELF_W: f32 = 520.0;
pub const SHELF_H: f32 = 200.0;
pub const SHELF_TILES: usize = 5;
pub const SHELF_DEVICES: usize = 3;
type Rect = (f32, f32, f32, f32);
pub fn shelf_clear_btn(cx: f32, top: f32) -> Rect {
    (cx + SHELF_W / 2.0 - 20.0 - 72.0, top + 14.0, 72.0, 30.0)
}
pub fn shelf_tile(cx: f32, top: f32, i: usize) -> Rect {
    (cx - SHELF_W / 2.0 + 20.0 + i as f32 * 96.0, top + 52.0, 88.0, 84.0)
}
pub fn shelf_device(cx: f32, top: f32, i: usize) -> Rect {
    (cx - SHELF_W / 2.0 + 112.0 + i as f32 * 132.0, top + 148.0, 124.0, 34.0)
}
fn inside(r: Rect, x: f32, y: f32) -> bool {
    x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3
}
pub fn shelf_hit(cx: f32, top: f32, files: usize, devices: usize, x: f32, y: f32) -> ShelfHit {
    if files > 0 && inside(shelf_clear_btn(cx, top), x, y) {
        return ShelfHit::Clear;
    }
    for i in 0..files.min(SHELF_TILES) {
        if inside(shelf_tile(cx, top, i), x, y) {
            return ShelfHit::Tile(i);
        }
    }
    for i in 0..devices.min(SHELF_DEVICES) {
        if inside(shelf_device(cx, top, i), x, y) {
            return ShelfHit::Device(i);
        }
    }
    ShelfHit::None
}

/// Centres des bulles d'appareils, en unités logiques.
pub fn chip_centers(n: usize, cx: f32, top: f32) -> Vec<(f32, f32)> {
    let step = 104.0;
    let x0 = cx - step * (n as f32 - 1.0) / 2.0;
    (0..n).map(|i| (x0 + step * i as f32, top + 84.0)).collect()
}
pub const CHIP_D: f32 = 54.0;

/// Boutons Refuser / Accepter (x, y, w, h) logiques, pour une pilule (cx, top, w, h).
pub fn ask_buttons(cx: f32, top: f32, w: f32, h: f32) -> [(f32, f32, f32, f32); 2] {
    let right = cx + w / 2.0 - 18.0;
    let (bh, y) = (38.0, top + h / 2.0 - 19.0);
    [(right - 104.0 - 10.0 - 96.0, y, 96.0, bh), (right - 104.0, y, 104.0, bh)]
}

/// Une image du fond, en BGRA 8 bits (format natif GDI), ligne par ligne.
pub struct Backdrop<'a> {
    pub w: usize,
    pub h: usize,
    pub bgra: &'a [u8],
}

pub struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    /// Géométrie de la pilule en unités logiques (avant mise à l'échelle DPI).
    pub cx: f32,
    pub top: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    pub content: &'a Content,
    pub content_alpha: f32,
    /// Onde au moment du dépôt : (progression 0..1, x, y, w, h, r) logiques.
    pub ripple: Option<(f32, f32, f32, f32, f32, f32)>,
    /// Rend toute la fenêtre "attrapable" (alpha 1/255) pour recevoir le glisser.
    pub catch_all: bool,
    pub look: Look,
}

/// Réglages de l'effet, choisis dans le menu de la barre des tâches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Verre liquide ; sinon pilule unie et opaque.
    pub glass: bool,
    /// Givre : rayon du flou en unités logiques (0 = verre parfaitement clair).
    pub frost: f32,
    /// Dispersion : écart entre rouge et bleu dans la bande de réfraction (0..1).
    pub dispersion: f32,
}

impl Default for Look {
    fn default() -> Self {
        Look { glass: true, frost: 3.0, dispersion: 0.0 }
    }
}

pub fn render(f: &Frame, bd: &Backdrop, fonts: &Fonts) -> Pixmap {
    let mut pix = Pixmap::new(f.width, f.height).expect("pixmap");
    if f.catch_all {
        pix.fill(Color::from_rgba8(0, 0, 0, 1));
    }
    let s = f.scale;
    let pw = f.w * s;
    let ph = f.h * s;
    let px0 = f.cx * s - pw / 2.0;
    let py0 = f.top * s;
    let pr = (f.r * s).min(ph / 2.0).min(pw / 2.0);

    if let Some((t, rx, ry, rw, rh, rr)) = f.ripple {
        draw_ripple(&mut pix, s, t, rx, ry, rw, rh, rr);
    }

    if pw > 2.0 && ph > 2.0 && py0 + ph > 0.0 {
        let g = Pill { x: px0, y: py0, w: pw, h: ph, r: pr };
        draw_shadow(&mut pix, &g, s);
        if f.look.glass {
            draw_glass(&mut pix, &g, bd, s, &f.look);
        } else {
            draw_solid(&mut pix, &g);
        }
        draw_rim(&mut pix, &g, s);
        if f.content_alpha > 0.01 {
            if let Some(path) = rrect(g.x, g.y, g.w, g.h, g.r) {
                let mut mask = Mask::new(f.width, f.height).unwrap();
                mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
                draw_content(&mut pix, &g, f, fonts, &mask);
            }
        }
    }
    pix
}

#[derive(Clone, Copy)]
struct Pill {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
}

impl Pill {
    /// Distance signée au bord (négative à l'intérieur) et normale sortante.
    fn sdf(&self, px: f32, py: f32) -> (f32, f32, f32) {
        let cx = self.x + self.w / 2.0;
        let cy = self.y + self.h / 2.0;
        let dx = px - cx;
        let dy = py - cy;
        let qx = dx.abs() - (self.w / 2.0 - self.r);
        let qy = dy.abs() - (self.h / 2.0 - self.r);
        let ox = qx.max(0.0);
        let oy = qy.max(0.0);
        let ol = (ox * ox + oy * oy).sqrt();
        let d = ol + qx.max(qy).min(0.0) - self.r;
        let (nx, ny) = if ol > 0.0 {
            (ox / ol * dx.signum(), oy / ol * dy.signum())
        } else if qx > qy {
            (dx.signum(), 0.0)
        } else {
            (0.0, dy.signum())
        };
        (d, nx, ny)
    }
}

pub fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let k = 0.5523 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Compose une couleur prémultipliée (r,g,b,a en 0..1) sur un pixel.
#[inline]
fn blend(data: &mut [u8], i: usize, r: f32, g: f32, b: f32, a: f32) {
    if a <= 0.0 {
        return;
    }
    let inv = 1.0 - a;
    data[i] = (r * 255.0 + data[i] as f32 * inv).min(255.0) as u8;
    data[i + 1] = (g * 255.0 + data[i + 1] as f32 * inv).min(255.0) as u8;
    data[i + 2] = (b * 255.0 + data[i + 2] as f32 * inv).min(255.0) as u8;
    data[i + 3] = (a * 255.0 + data[i + 3] as f32 * inv).min(255.0) as u8;
}

fn draw_shadow(pix: &mut Pixmap, g: &Pill, s: f32) {
    let (w, h) = (pix.width() as i32, pix.height() as i32);
    let off = Pill { y: g.y + 9.0 * s, ..*g };
    let spread = 26.0 * s;
    let x0 = ((g.x - spread) as i32).max(0);
    let x1 = ((g.x + g.w + spread) as i32).min(w);
    let y0 = (g.y as i32).max(0);
    let y1 = ((g.y + g.h + spread + 9.0 * s) as i32).min(h);
    let data = pix.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let (d, _, _) = off.sdf(x as f32 + 0.5, y as f32 + 0.5);
            let a = 0.16 * (1.0 - smoothstep(-8.0 * s, spread, d));
            if a > 0.002 {
                blend(data, ((y * w + x) * 4) as usize, 0.07 * a, 0.05 * a, 0.16 * a, a);
            }
        }
    }
}

/// Flou par boîte séparable (3 passes ≈ gaussien) sur une image RGB f32.
fn box_blur(img: &mut [[f32; 3]], w: usize, h: usize, r: usize) {
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![[0f32; 3]; w.max(h)];
    for _ in 0..3 {
        for y in 0..h {
            let row = &mut img[y * w..(y + 1) * w];
            blur_line(row, &mut tmp[..w], r);
        }
        let mut col = vec![[0f32; 3]; h];
        for x in 0..w {
            for y in 0..h {
                col[y] = img[y * w + x];
            }
            blur_line(&mut col, &mut tmp[..h], r);
            for y in 0..h {
                img[y * w + x] = col[y];
            }
        }
    }
}

fn blur_line(line: &mut [[f32; 3]], tmp: &mut [[f32; 3]], r: usize) {
    let n = line.len();
    let norm = 1.0 / (2 * r + 1) as f32;
    let at = |i: isize| line[i.clamp(0, n as isize - 1) as usize];
    let mut acc = [0f32; 3];
    for i in -(r as isize)..=(r as isize) {
        let p = at(i);
        for c in 0..3 {
            acc[c] += p[c];
        }
    }
    for i in 0..n {
        for c in 0..3 {
            tmp[i][c] = acc[c] * norm;
        }
        let add = at(i as isize + r as isize + 1);
        let sub = at(i as isize - r as isize);
        for c in 0..3 {
            acc[c] += add[c] - sub[c];
        }
    }
    line.copy_from_slice(tmp);
}

/// Sans verre : pilule sombre et opaque, contenu en blanc.
fn draw_solid(pix: &mut Pixmap, g: &Pill) {
    DARK.with(|d| d.set(true));
    if let Some(p) = rrect(g.x, g.y, g.w, g.h, g.r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba8(24, 22, 32, 248));
        pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_glass(pix: &mut Pixmap, g: &Pill, bd: &Backdrop, s: f32, look: &Look) {
    let (w, h) = (pix.width() as i32, pix.height() as i32);
    let margin = (24.0 * s) as i32;
    // Région de fond à flouter (pilule + marge pour la réfraction).
    let rx0 = ((g.x as i32) - margin).max(0);
    let ry0 = ((g.y as i32) - margin).max(0);
    let rx1 = ((g.x + g.w) as i32 + margin).min(w).min(bd.w as i32);
    let ry1 = ((g.y + g.h) as i32 + margin).min(h).min(bd.h as i32);
    if rx1 <= rx0 || ry1 <= ry0 {
        return;
    }
    let (rw, rh) = ((rx1 - rx0) as usize, (ry1 - ry0) as usize);
    let mut img = vec![[0f32; 3]; rw * rh];
    for y in 0..rh {
        for x in 0..rw {
            let i = ((ry0 as usize + y) * bd.w + rx0 as usize + x) * 4;
            img[y * rw + x] = [
                bd.bgra[i + 2] as f32 / 255.0,
                bd.bgra[i + 1] as f32 / 255.0,
                bd.bgra[i] as f32 / 255.0,
            ];
        }
    }
    // Verre presque clair : à peine flouté, pour que la réfraction se voie.
    box_blur(&mut img, rw, rh, (look.frost * s).round().max(0.0) as usize);

    // Clarté moyenne du fond sous la pilule → couleur du contenu (avec hystérésis).
    let (mut sum, mut n) = (0.0f32, 0u32);
    let step = (4.0 * s).max(2.0) as usize;
    for y in ((g.y.max(0.0) as usize)..((g.y + g.h) as usize).min(ry1 as usize)).step_by(step) {
        for x in ((g.x.max(0.0) as usize)..((g.x + g.w) as usize).min(rx1 as usize)).step_by(step) {
            if g.sdf(x as f32, y as f32).0 < 0.0 && x >= rx0 as usize && y >= ry0 as usize {
                let p = img[(y - ry0 as usize) * rw + x - rx0 as usize];
                sum += 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
                n += 1;
            }
        }
    }
    if n > 0 {
        let lum = sum / n as f32;
        let was = dark();
        DARK.with(|d| d.set(if was { lum < 0.66 } else { lum < 0.56 }));
    }
    let is_dark = dark();

    let sample = |x: f32, y: f32| -> [f32; 3] {
        let fx = (x - rx0 as f32 - 0.5).clamp(0.0, rw as f32 - 1.001);
        let fy = (y - ry0 as f32 - 0.5).clamp(0.0, rh as f32 - 1.001);
        let (ix, iy) = (fx as usize, fy as usize);
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let p = |xx: usize, yy: usize| img[yy.min(rh - 1) * rw + xx.min(rw - 1)];
        let (a, b, c, d) = (p(ix, iy), p(ix + 1, iy), p(ix, iy + 1), p(ix + 1, iy + 1));
        let mut o = [0f32; 3];
        for k in 0..3 {
            o[k] = (a[k] * (1.0 - tx) + b[k] * tx) * (1.0 - ty) + (c[k] * (1.0 - tx) + d[k] * tx) * ty;
        }
        o
    };

    // Bande de réfraction près du bord : le décor y est tiré vers l'intérieur
    // (comme une carte de déplacement feDisplacementMap), puis voile blanc
    // très léger, reflet en haut et halo intérieur.
    let band = (22.0 * s).min(g.h * 0.5).min(g.w * 0.5);
    let glow = 14.0 * s;
    let x0 = (g.x as i32).max(0);
    let x1 = ((g.x + g.w).ceil() as i32).min(w);
    let y0 = (g.y as i32).max(0);
    let y1 = ((g.y + g.h).ceil() as i32).min(h);
    let base = if is_dark { 0.05 } else { 0.14 };
    let dim = if is_dark { 0.9 } else { 1.0 };
    let data = pix.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (d, nx, ny) = g.sdf(px, py);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let depth = -d;
            let (mut sx, mut sy) = (px, py);
            let mut c;
            if depth < band {
                let t = 1.0 - depth.max(0.0) / band;
                let off = t * t * t * band * 0.85;
                sx -= nx * off;
                sy -= ny * off;
                c = sample(sx, sy);
                if look.dispersion > 0.0 {
                    // Le rouge est moins dévié que le bleu : franges colorées sur le bord.
                    let k = look.dispersion * 0.45;
                    c[0] = sample(px - nx * off * (1.0 - k), py - ny * off * (1.0 - k))[0];
                    c[2] = sample(px - nx * off * (1.0 + k), py - ny * off * (1.0 + k))[2];
                }
            } else {
                c = sample(sx, sy);
            }
            let lum = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            let vy = ((py - g.y) / g.h).clamp(0.0, 1.0);
            // Reflet du haut : 22 % → 5 % à 30 % de la hauteur → 0 à 56 %.
            let top = if vy < 0.3 { 0.22 - 0.17 * vy / 0.3 } else { (0.05 * (1.0 - (vy - 0.3) / 0.26)).max(0.0) };
            let inner = 0.16 * (1.0 - smoothstep(0.0, glow, depth));
            let bottom = 0.28 * (1.0 - smoothstep(0.0, 9.0 * s, g.y + g.h - py)) * smoothstep(0.0, glow, depth.max(0.0) + 4.0 * s);
            let tint = (base + top + inner + bottom).min(0.6);
            // Sur fond sombre, les zones très claires sont adoucies pour que le
            // texte blanc reste lisible.
            let calm = if is_dark { 1.0 - 0.38 * smoothstep(0.42, 0.95, lum) } else { 1.0 };
            for k in 0..3 {
                let v = (lum + (c[k] - lum) * 1.7) * dim * calm;
                c[k] = (v * (1.0 - tint) + tint).clamp(0.0, 1.0);
            }
            blend(data, ((y * w + x) * 4) as usize, c[0] * cov, c[1] * cov, c[2] * cov, cov);
        }
    }
}

fn white_gradient(y0: f32, y1: f32, a0: f32, a1: f32) -> Option<tiny_skia::Shader<'static>> {
    LinearGradient::new(
        Point::from_xy(0.0, y0),
        Point::from_xy(0.0, y1),
        vec![
            GradientStop::new(0.0, Color::from_rgba(1.0, 1.0, 1.0, a0).unwrap()),
            GradientStop::new(1.0, Color::from_rgba(1.0, 1.0, 1.0, a1).unwrap()),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
}

/// Liseré spéculaire en diagonale : vif en haut à gauche et en bas à droite.
fn rim_shader(x: f32, y: f32, w: f32, h: f32, a: f32) -> Option<tiny_skia::Shader<'static>> {
    let st = |o: f32, k: f32| GradientStop::new(o, Color::from_rgba(1.0, 1.0, 1.0, (k * a).clamp(0.0, 1.0)).unwrap());
    LinearGradient::new(
        Point::from_xy(x, y),
        Point::from_xy(x + w.min(h * 3.0), y + h),
        vec![st(0.0, 1.0), st(0.24, 0.55), st(0.5, 0.22), st(0.76, 0.5), st(1.0, 0.95)],
        SpreadMode::Pad,
        Transform::identity(),
    )
}

fn draw_rim(pix: &mut Pixmap, g: &Pill, s: f32) {
    // Liseré sombre très léger pour détacher le verre des fonds clairs.
    if let Some(p) = rrect(g.x - 0.5, g.y - 0.5, g.w + 1.0, g.h + 1.0, g.r + 0.5) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(20, 16, 40, if dark() { 26 } else { 40 }));
        paint.anti_alias = true;
        pix.stroke_path(&p, &paint, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
    }
    let inset = 0.75 * s;
    if let Some(p) = rrect(g.x + inset, g.y + inset, g.w - 2.0 * inset, g.h - 2.0 * inset, (g.r - inset).max(0.0)) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        if let Some(sh) = rim_shader(g.x, g.y, g.w, g.h, 1.0) {
            paint.shader = sh;
        }
        pix.stroke_path(&p, &paint, &Stroke { width: 1.5 * s, ..Default::default() }, Transform::identity(), None);
    }
}

fn draw_ripple(pix: &mut Pixmap, s: f32, t: f32, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let e = 1.0 - (1.0 - t).powi(3);
    let k = 1.0 + 0.55 * e;
    let a = (1.0 - t).clamp(0.0, 1.0) * 0.9;
    let (cx, cy) = ((x + w / 2.0) * s, (y + h / 2.0) * s);
    let (nw, nh) = (w * s * k, h * s * k);
    if let Some(p) = rrect(cx - nw / 2.0, cy - nh / 2.0, nw, nh, r * s * k) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba(1.0, 1.0, 1.0, a).unwrap());
        pix.stroke_path(&p, &paint, &Stroke { width: 2.2 * s, ..Default::default() }, Transform::identity(), None);
        paint.set_color(Color::from_rgba(1.0, 1.0, 1.0, a * 0.25).unwrap());
        pix.stroke_path(&p, &paint, &Stroke { width: 9.0 * s, ..Default::default() }, Transform::identity(), None);
    }
}

// ---------------------------------------------------------------- contenu

fn ink(c: [u8; 3], a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.anti_alias = true;
    p.set_color(Color::from_rgba8(c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0) as u8));
    p
}

fn stroke(w: f32) -> Stroke {
    Stroke { width: w, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() }
}

pub fn text_width(font: &Font, text: &str, size: f32) -> f32 {
    let mut w = 0.0;
    let mut prev: Option<char> = None;
    for ch in text.chars() {
        if let Some(p) = prev {
            w += font.horizontal_kern(p, ch, size).unwrap_or(0.0);
        }
        w += font.metrics(ch, size).advance_width;
        prev = Some(ch);
    }
    w
}

/// Coupe le texte avec "…" s'il dépasse max_w.
pub fn ellipsize(font: &Font, text: &str, size: f32, max_w: f32) -> String {
    if text_width(font, text, size) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 1 {
        n -= 1;
        let t: String = chars[..n].iter().collect::<String>() + "…";
        if text_width(font, &t, size) <= max_w {
            return t;
        }
    }
    "…".into()
}

pub fn draw_text(pix: &mut Pixmap, font: &Font, text: &str, size: f32, x: f32, baseline: f32, color: [u8; 3], alpha: f32, clip: Option<&Mask>) {
    // Texte blanc sur verre clair : petite ombre pour rester lisible.
    if color == WHITE && dark() {
        let o = (size / 14.0).max(1.0);
        draw_text_raw(pix, font, text, size, x, baseline + o, [10, 6, 30], alpha * 0.38, clip);
    }
    draw_text_raw(pix, font, text, size, x, baseline, color, alpha, clip);
}

fn draw_text_raw(pix: &mut Pixmap, font: &Font, text: &str, size: f32, x: f32, baseline: f32, color: [u8; 3], alpha: f32, clip: Option<&Mask>) {
    let (w, h) = (pix.width() as i32, pix.height() as i32);
    let mut pen = x;
    let mut prev: Option<char> = None;
    let mask_data = clip.map(|m| m.data().to_vec());
    let data = pix.data_mut();
    let (cr, cg, cb) = (color[0] as f32 / 255.0, color[1] as f32 / 255.0, color[2] as f32 / 255.0);
    for ch in text.chars() {
        if let Some(p) = prev {
            pen += font.horizontal_kern(p, ch, size).unwrap_or(0.0);
        }
        let (m, bmp) = font.rasterize(ch, size);
        let gx = (pen + m.xmin as f32).round() as i32;
        let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
        for yy in 0..m.height as i32 {
            for xx in 0..m.width as i32 {
                let (tx, ty) = (gx + xx, gy + yy);
                if tx < 0 || ty < 0 || tx >= w || ty >= h {
                    continue;
                }
                let mut a = bmp[(yy * m.width as i32 + xx) as usize] as f32 / 255.0 * alpha;
                if let Some(md) = &mask_data {
                    a *= md[(ty * w + tx) as usize] as f32 / 255.0;
                }
                if a > 0.0 {
                    blend(data, ((ty * w + tx) * 4) as usize, cr * a, cg * a, cb * a, a);
                }
            }
        }
        pen += m.advance_width;
        prev = Some(ch);
    }
}

fn icon_laptop(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, clip: &Mask) {
    if let Some(p) = rrect(cx - 9.0 * s, cy - 7.0 * s, 18.0 * s, 12.0 * s, 1.8 * s) {
        pix.stroke_path(&p, &ink(fg(), a), &stroke(1.7 * s), Transform::identity(), Some(clip));
    }
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 12.0 * s, cy + 8.0 * s);
    pb.line_to(cx + 12.0 * s, cy + 8.0 * s);
    if let Some(p) = pb.finish() {
        pix.stroke_path(&p, &ink(fg(), a), &stroke(1.7 * s), Transform::identity(), Some(clip));
    }
}

fn icon_device(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, phone: bool, clip: &Mask) {
    if phone {
        let (w, h) = (12.0 * s, 19.0 * s);
        if let Some(p) = rrect(cx - w / 2.0, cy - h / 2.0, w, h, 2.6 * s) {
            pix.stroke_path(&p, &ink(fg(), a), &stroke(1.7 * s), Transform::identity(), Some(clip));
        }
        if let Some(p) = rrect(cx - 2.0 * s, cy + h / 2.0 - 3.6 * s, 4.0 * s, 1.4 * s, 0.7 * s) {
            pix.fill_path(&p, &ink(fg(), a), FillRule::Winding, Transform::identity(), Some(clip));
        }
    } else {
        icon_laptop(pix, cx, cy, s, a, clip);
    }
}

/// Petite lentille de verre (bulle d'appareil, bouton) : voile léger, reflet
/// en haut et liseré spéculaire. `fill` règle l'opacité du voile.
fn glass_bubble(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, fill: f32, a: f32, clip: &Mask) {
    if let Some(p) = rrect(x, y, w, h, r) {
        let veil = if dark() { fill * 0.25 } else { fill * 0.7 };
        pix.fill_path(&p, &ink(WHITE, veil * a), FillRule::Winding, Transform::identity(), Some(clip));
        let mut hl = Paint::default();
        hl.anti_alias = true;
        if let Some(sh) = white_gradient(y, y + h * 0.56, 0.22 * a, 0.0) {
            hl.shader = sh;
        }
        pix.fill_path(&p, &hl, FillRule::Winding, Transform::identity(), Some(clip));
        let mut rim = Paint::default();
        rim.anti_alias = true;
        if let Some(sh) = rim_shader(x, y, w, h, a) {
            rim.shader = sh;
        }
        pix.stroke_path(&p, &rim, &stroke(1.4), Transform::identity(), Some(clip));
    }
}

fn icon_tray(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, clip: &Mask) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 10.0 * s, cy - 1.0 * s);
    pb.line_to(cx - 10.0 * s, cy + 7.0 * s);
    pb.line_to(cx + 10.0 * s, cy + 7.0 * s);
    pb.line_to(cx + 10.0 * s, cy - 1.0 * s);
    pb.move_to(cx - 10.0 * s, cy - 1.0 * s);
    pb.line_to(cx - 4.0 * s, cy - 1.0 * s);
    pb.line_to(cx - 2.5 * s, cy + 2.0 * s);
    pb.line_to(cx + 2.5 * s, cy + 2.0 * s);
    pb.line_to(cx + 4.0 * s, cy - 1.0 * s);
    pb.line_to(cx + 10.0 * s, cy - 1.0 * s);
    pb.move_to(cx - 10.0 * s, cy - 1.0 * s);
    pb.line_to(cx - 7.0 * s, cy - 7.0 * s);
    pb.line_to(cx + 7.0 * s, cy - 7.0 * s);
    pb.line_to(cx + 10.0 * s, cy - 1.0 * s);
    if let Some(p) = pb.finish() {
        pix.stroke_path(&p, &ink(fg(), a), &stroke(1.7 * s), Transform::identity(), Some(clip));
    }
}

fn ext_color(name: &str) -> [u8; 3] {
    match name.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "pdf" => [0xe5, 0x48, 0x4d],
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" => [0x3e, 0x9b, 0xff],
        "mp4" | "mov" | "mkv" | "avi" => [0x8e, 0x6b, 0xff],
        "zip" | "rar" | "7z" => [0xf5, 0xa5, 0x24],
        "doc" | "docx" | "txt" | "md" => [0x34, 0x78, 0xf6],
        "xls" | "xlsx" | "csv" => [0x1f, 0xa4, 0x63],
        "mp3" | "wav" | "flac" => [0xe5, 0x48, 0x9d],
        "exe" | "msi" | "apk" => [0x22, 0xb5, 0x73],
        _ => [0x8a, 0x87, 0x9a],
    }
}

/// Vignette de fichier : carré blanc arrondi et pastille de l'extension.
fn file_badge(pix: &mut Pixmap, fonts: &Fonts, cx: f32, cy: f32, d: f32, s: f32, name: &str, a: f32, clip: &Mask) {
    if let Some(p) = rrect(cx - d / 2.0, cy - d / 2.0, d, d, d * 0.25) {
        pix.fill_path(&p, &ink(WHITE, 0.96 * a), FillRule::Winding, Transform::identity(), Some(clip));
    }
    let ext: String = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("").chars().take(4).collect::<String>().to_uppercase();
    let ext = if ext.is_empty() { "?".to_string() } else { ext };
    let size = 10.0 * s * d / (36.0 * s);
    let tw = text_width(&fonts.bold, &ext, size);
    let (pw, ph) = (tw + 10.0 * s * d / (36.0 * s), size + 5.0 * s);
    if let Some(p) = rrect(cx - pw / 2.0, cy - ph / 2.0, pw, ph, 4.0 * s) {
        pix.fill_path(&p, &ink(ext_color(name), a), FillRule::Winding, Transform::identity(), Some(clip));
    }
    draw_text_raw(pix, &fonts.bold, &ext, size, cx - tw / 2.0, cy + size * 0.36, WHITE, a, Some(clip));
}

fn icon_arrow_up(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, clip: &Mask) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy + 6.0 * s);
    pb.line_to(cx, cy - 6.0 * s);
    pb.move_to(cx - 5.0 * s, cy - 1.0 * s);
    pb.line_to(cx, cy - 6.0 * s);
    pb.line_to(cx + 5.0 * s, cy - 1.0 * s);
    if let Some(p) = pb.finish() {
        pix.stroke_path(&p, &ink(fg(), a), &stroke(2.0 * s), Transform::identity(), Some(clip));
    }
}

fn icon_check(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, ok: bool, clip: &Mask) {
    let mut pb = PathBuilder::new();
    if ok {
        pb.move_to(cx - 6.5 * s, cy + 0.5 * s);
        pb.line_to(cx - 2.0 * s, cy + 5.0 * s);
        pb.line_to(cx + 7.0 * s, cy - 4.5 * s);
    } else {
        pb.move_to(cx - 5.0 * s, cy - 5.0 * s);
        pb.line_to(cx + 5.0 * s, cy + 5.0 * s);
        pb.move_to(cx + 5.0 * s, cy - 5.0 * s);
        pb.line_to(cx - 5.0 * s, cy + 5.0 * s);
    }
    if let Some(p) = pb.finish() {
        pix.stroke_path(&p, &ink(fg(), a), &stroke(2.4 * s), Transform::identity(), Some(clip));
    }
}

fn text_soft(pix: &mut Pixmap, font: &Font, text: &str, size: f32, x: f32, baseline: f32, a: f32, clip: &Mask) {
    let (c, k) = soft();
    draw_text(pix, font, text, size, x, baseline, c, a * k, Some(clip));
}

/// Bouton plein (Accepter) : blanc sur fond sombre, encre sur fond clair.
fn solid_button(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, hot: bool, a: f32, clip: &Mask) -> [u8; 3] {
    if let Some(p) = rrect(x, y, w, h, h / 2.0) {
        let (c, t) = if dark() { (WHITE, INK) } else { (INK, WHITE) };
        pix.fill_path(&p, &ink(c, a * if hot { 1.0 } else { 0.92 }), FillRule::Winding, Transform::identity(), Some(clip));
        return t;
    }
    fg()
}

fn draw_content(pix: &mut Pixmap, g: &Pill, f: &Frame, fonts: &Fonts, clip: &Mask) {
    let s = f.scale;
    let a = f.content_alpha;
    // Légère montée pendant l'apparition, comme le fondu des maquettes.
    let lift = (1.0 - a) * 4.0 * s;
    let cy = g.y + g.h / 2.0 + lift;
    // Décalage si la pilule n'est pas centrée sur f.cx.
    let ox = g.x + g.w / 2.0 - f.cx * s;
    match f.content {
        Content::None => {}
        Content::Peek { label } => {
            let size = 14.0 * s;
            let tw = text_width(&fonts.semi, label, size);
            let total = 16.0 * s + 10.0 * s + tw;
            let x = g.x + (g.w - total) / 2.0;
            icon_arrow_up(pix, x + 8.0 * s, cy, s, a, clip);
            draw_text(pix, &fonts.semi, label, size, x + 26.0 * s, cy + 5.0 * s, fg(), a, Some(clip));
        }
        Content::Pick { title, chips, hover } => {
            let size = 15.0 * s;
            let t = ellipsize(&fonts.bold, title, size, g.w - 40.0 * s);
            let tw = text_width(&fonts.bold, &t, size);
            draw_text(pix, &fonts.bold, &t, size, g.x + (g.w - tw) / 2.0, g.y + 34.0 * s + lift, fg(), a, Some(clip));
            for (i, (c, (lx, ly))) in chips.iter().zip(chip_centers(chips.len(), f.cx, f.top)).enumerate() {
                let hot = *hover == Some(i);
                let d = CHIP_D * s * if hot { 1.08 } else { 1.0 };
                let (bx, by) = (lx * s + ox, ly * s + lift);
                glass_bubble(pix, bx - d / 2.0, by - d / 2.0, d, d, d / 2.0, if hot { 0.9 } else { 0.45 }, a, clip);
                if hot {
                    // Anneau de sélection, comme sur la maquette.
                    if let Some(p) = rrect(bx - d / 2.0 - 4.0 * s, by - d / 2.0 - 4.0 * s, d + 8.0 * s, d + 8.0 * s, d / 2.0 + 4.0 * s) {
                        pix.stroke_path(&p, &ink(fg(), a), &stroke(2.6 * s), Transform::identity(), Some(clip));
                    }
                }
                if c.shelf {
                    icon_tray(pix, bx, by, s * 1.1, a, clip);
                } else {
                    icon_device(pix, bx, by, s * 1.15, a, c.phone, clip);
                }
                if !c.lan && !c.shelf {
                    // Petit point bleu : joint par Bluetooth.
                    let r = 5.5 * s;
                    let (dx, dy) = (bx + d * 0.33, by - d * 0.33);
                    if let Some(p) = rrect(dx - r, dy - r, 2.0 * r, 2.0 * r, r) {
                        pix.fill_path(&p, &ink(WHITE, a), FillRule::Winding, Transform::identity(), Some(clip));
                    }
                    let r = 3.8 * s;
                    if let Some(p) = rrect(dx - r, dy - r, 2.0 * r, 2.0 * r, r) {
                        pix.fill_path(&p, &ink([0x3b, 0x6c, 0xf6], a), FillRule::Winding, Transform::identity(), Some(clip));
                    }
                }
                let ns = 12.0 * s;
                let font = if hot { &fonts.bold } else { &fonts.semi };
                let n = ellipsize(font, &c.name, ns, 98.0 * s);
                let nw = text_width(font, &n, ns);
                draw_text(pix, font, &n, ns, bx - nw / 2.0, by + CHIP_D * s / 2.0 + 20.0 * s, fg(), a, Some(clip));
            }
        }
        Content::Ask { from, phone, summary, hover } => {
            let pad = 13.0 * s;
            let d = 58.0 * s;
            glass_bubble(pix, g.x + pad, cy - d / 2.0, d, d, d / 2.0, 0.45, a, clip);
            icon_device(pix, g.x + pad + d / 2.0, cy, s * 1.15, a, *phone, clip);
            let b = ask_buttons(f.cx, f.top, g.w / s, g.h / s);
            let tx = g.x + pad + d + 14.0 * s;
            let max_w = b[0].0 * s + ox - 12.0 * s - tx;
            let t = ellipsize(&fonts.bold, &format!("{from} veut vous envoyer"), 15.0 * s, max_w);
            let st = ellipsize(&fonts.semi, summary, 13.0 * s, max_w);
            draw_text(pix, &fonts.bold, &t, 15.0 * s, tx, cy - 3.0 * s, fg(), a, Some(clip));
            draw_text(pix, &fonts.semi, &st, 13.0 * s, tx, cy + 15.0 * s, fg(), a, Some(clip));
            for (k, (bx, by, bw, bh)) in b.iter().enumerate() {
                let (x, y, w, h) = (bx * s + ox, by * s + lift, bw * s, bh * s);
                let hot = *hover == k as u8 + 1;
                let label = if k == 0 { "Refuser" } else { "Accepter" };
                let tc = if k == 1 {
                    solid_button(pix, x, y, w, h, hot, a, clip)
                } else {
                    if let Some(p) = rrect(x, y, w, h, h / 2.0) {
                        let fill = if dark() { ink([12, 5, 38], (if hot { 0.4 } else { 0.28 }) * a) } else { ink(WHITE, (if hot { 0.85 } else { 0.55 }) * a) };
                        pix.fill_path(&p, &fill, FillRule::Winding, Transform::identity(), Some(clip));
                        let edge = if dark() { ink(WHITE, 0.65 * a) } else { ink(INK, 0.22 * a) };
                        pix.stroke_path(&p, &edge, &stroke(1.0 * s), Transform::identity(), Some(clip));
                    }
                    fg()
                };
                let ls = 14.0 * s;
                let font = if k == 1 { &fonts.bold } else { &fonts.semi };
                let lw = text_width(font, label, ls);
                draw_text(pix, font, label, ls, x + (w - lw) / 2.0, y + h / 2.0 + 5.0 * s, tc, a, Some(clip));
            }
        }
        Content::Sending { name, progress, right } => {
            let pad_l = 22.0 * s;
            let pad_r = 26.0 * s;
            let d = 36.0 * s;
            file_badge(pix, fonts, g.x + pad_l + d / 2.0, cy, d, s, name, a, clip);
            let tx = g.x + pad_l + d + 14.0 * s;
            let rw = text_width(&fonts.semi, right, 13.0 * s);
            let max_w = g.x + g.w - pad_r - rw - 12.0 * s - tx;
            let n = ellipsize(&fonts.bold, name, 14.0 * s, max_w);
            draw_text(pix, &fonts.bold, &n, 14.0 * s, tx, cy - 4.0 * s, fg(), a, Some(clip));
            draw_text(pix, &fonts.semi, right, 13.0 * s, g.x + g.w - pad_r - rw, cy - 4.0 * s, fg(), a, Some(clip));
            let bw = g.x + g.w - pad_r - tx;
            let by = cy + 6.0 * s;
            if let Some(p) = rrect(tx, by, bw, 6.0 * s, 3.0 * s) {
                pix.fill_path(&p, &ink(fg(), 0.3 * a), FillRule::Winding, Transform::identity(), Some(clip));
            }
            let fw = (bw * progress.clamp(0.0, 1.0)).max(6.0 * s);
            if let Some(p) = rrect(tx, by, fw, 6.0 * s, 3.0 * s) {
                pix.fill_path(&p, &ink(fg(), a), FillRule::Winding, Transform::identity(), Some(clip));
            }
        }
        Content::Done { ok, text } => {
            let size = 14.0 * s;
            let t = ellipsize(&fonts.bold, text, size, g.w - 70.0 * s);
            let tw = text_width(&fonts.bold, &t, size);
            let total = 18.0 * s + 10.0 * s + tw;
            let x = g.x + (g.w - total) / 2.0;
            icon_check(pix, x + 9.0 * s, cy, s, a, *ok, clip);
            draw_text(pix, &fonts.bold, &t, size, x + 28.0 * s, cy + 5.0 * s, fg(), a, Some(clip));
        }
        Content::ShelfTab { count } => {
            let size = 12.5 * s;
            let label = if *count == 1 { "1 fichier".to_string() } else { format!("{count} fichiers") };
            let tw = text_width(&fonts.semi, &label, size);
            let total = 20.0 * s + 7.0 * s + tw;
            let x = g.x + (g.w - total) / 2.0;
            icon_tray(pix, x + 10.0 * s, cy, s * 0.8, a, clip);
            draw_text(pix, &fonts.semi, &label, size, x + 27.0 * s, cy + 4.5 * s, fg(), a, Some(clip));
        }
        Content::Shelf { files, devices, hover } => {
            let top = g.y / s; // repère logique de la pilule
            let cxl = f.cx;
            let tr = |r: Rect| (r.0 * s + ox, r.1 * s + lift - top * s + g.y, r.2 * s, r.3 * s);
            // En-tête : icône, titre, nombre, bouton Vider.
            let hx = g.x + 24.0 * s;
            icon_tray(pix, hx + 10.0 * s, g.y + 30.0 * s + lift, s * 0.9, a, clip);
            draw_text(pix, &fonts.bold, "Étagère", 15.0 * s, hx + 28.0 * s, g.y + 35.0 * s + lift, fg(), a, Some(clip));
            let tw = text_width(&fonts.bold, "Étagère", 15.0 * s);
            let n = match files.len() { 0 => "vide".to_string(), 1 => "1 fichier".to_string(), k => format!("{k} fichiers") };
            text_soft(pix, &fonts.semi, &n, 13.0 * s, hx + 36.0 * s + tw, g.y + 35.0 * s + lift, a, clip);
            if !files.is_empty() {
                let (x, y, w, h) = tr(shelf_clear_btn(cxl, top));
                glass_bubble(pix, x, y, w, h, h / 2.0, if *hover == ShelfHit::Clear { 0.9 } else { 0.4 }, a, clip);
                let lw = text_width(&fonts.semi, "Vider", 13.0 * s);
                draw_text(pix, &fonts.semi, "Vider", 13.0 * s, x + (w - lw) / 2.0, y + h / 2.0 + 4.5 * s, fg(), a, Some(clip));
            }
            if files.is_empty() {
                let t = "Glissez un fichier vers le haut de l'écran pour le garder ici";
                let t = ellipsize(&fonts.semi, t, 14.0 * s, g.w - 48.0 * s);
                let lw = text_width(&fonts.semi, &t, 14.0 * s);
                text_soft(pix, &fonts.semi, &t, 14.0 * s, g.x + (g.w - lw) / 2.0, g.y + 100.0 * s + lift, a, clip);
            }
            // Vignettes des fichiers (la dernière résume le reste).
            let shown = files.len().min(SHELF_TILES);
            for (i, name) in files.iter().take(shown).enumerate() {
                let (x, y, w, h) = tr(shelf_tile(cxl, top, i));
                if *hover == ShelfHit::Tile(i) {
                    if let Some(p) = rrect(x, y, w, h, 14.0 * s) {
                        pix.fill_path(&p, &ink(WHITE, if dark() { 0.14 } else { 0.4 } * a), FillRule::Winding, Transform::identity(), Some(clip));
                    }
                }
                let more = files.len() > SHELF_TILES && i == SHELF_TILES - 1;
                if more {
                    let label = format!("+{}", files.len() - (SHELF_TILES - 1));
                    let d = 40.0 * s;
                    glass_bubble(pix, x + (w - d) / 2.0, y + 8.0 * s, d, d, 10.0 * s, 0.5, a, clip);
                    let lw = text_width(&fonts.bold, &label, 14.0 * s);
                    draw_text(pix, &fonts.bold, &label, 14.0 * s, x + (w - lw) / 2.0, y + 33.0 * s, fg(), a, Some(clip));
                    let t = "Tout";
                    let lw = text_width(&fonts.semi, t, 12.0 * s);
                    draw_text(pix, &fonts.semi, t, 12.0 * s, x + (w - lw) / 2.0, y + 68.0 * s, fg(), a, Some(clip));
                } else {
                    file_badge(pix, fonts, x + w / 2.0, y + 28.0 * s, 40.0 * s, s, name, a, clip);
                    let t = ellipsize(&fonts.semi, name, 12.0 * s, w - 6.0 * s);
                    let lw = text_width(&fonts.semi, &t, 12.0 * s);
                    draw_text(pix, &fonts.semi, &t, 12.0 * s, x + (w - lw) / 2.0, y + 68.0 * s, fg(), a, Some(clip));
                }
            }
            // Appareils proches : un clic envoie toute l'étagère.
            let ly = g.y + 170.0 * s + lift;
            if devices.is_empty() {
                let msg = if files.is_empty() { "Aucun appareil à proximité" } else { "Aucun appareil à proximité · faites glisser un fichier pour le reprendre" };
                let t = ellipsize(&fonts.semi, msg, 13.0 * s, g.w - 48.0 * s);
                text_soft(pix, &fonts.semi, &t, 13.0 * s, g.x + 24.0 * s, ly, a, clip);
            } else {
                text_soft(pix, &fonts.semi, "Envoyer à", 13.0 * s, g.x + 24.0 * s, ly, a, clip);
                for (i, c) in devices.iter().take(SHELF_DEVICES).enumerate() {
                    let (x, y, w, h) = tr(shelf_device(cxl, top, i));
                    let hot = *hover == ShelfHit::Device(i);
                    glass_bubble(pix, x, y, w, h, h / 2.0, if hot { 0.9 } else { 0.4 }, a, clip);
                    icon_device(pix, x + 20.0 * s, y + h / 2.0, s * 0.85, a, c.phone, clip);
                    let t = ellipsize(&fonts.semi, &c.name, 13.0 * s, w - 44.0 * s);
                    draw_text(pix, &fonts.semi, &t, 13.0 * s, x + 36.0 * s, y + h / 2.0 + 4.5 * s, fg(), a, Some(clip));
                }
            }
        }
    }
}
