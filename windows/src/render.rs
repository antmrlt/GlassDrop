//! Rendu "liquid glass" entièrement logiciel.
//!
//! Le fond capturé sous la fenêtre est flouté, saturé et réfracté sur les bords
//! de la pilule (effet de lentille), puis on dessine reflets, ombre, icônes et
//! texte. Le résultat est un Pixmap RGBA prémultiplié prêt pour
//! UpdateLayeredWindow.

use fontdue::{Font, FontSettings};
use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, Point,
    SpreadMode, Stroke, Transform,
};

pub const INK: [u8; 3] = [0x14, 0x14, 0x1a];
pub const INK_SOFT: [u8; 3] = [0x3d, 0x3b, 0x4a];

pub struct Fonts {
    pub bold: Font,
    pub semi: Font,
    pub regular: Font,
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
            regular: load(&["segoeui.ttf", "arial.ttf"]),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    None,
    Peek { label: String },
    Near { title: String, sub: String, ok: bool },
    /// Zone de dépôt avec les appareils proches ; `hover` = bulle sous le curseur.
    Pick { title: String, chips: Vec<Chip>, hover: Option<usize> },
    /// Quelqu'un veut nous envoyer quelque chose. hover : 0 rien, 1 Refuser, 2 Accepter.
    Ask { from: String, phone: bool, summary: String, hover: u8 },
    Sending { name: String, progress: f32, right: String },
    Done { ok: bool, text: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub name: String,
    pub phone: bool,
    /// Vu sur le même réseau (sinon par Bluetooth).
    pub lan: bool,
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
        draw_glass(&mut pix, &g, bd, s);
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
            let a = 0.22 * (1.0 - smoothstep(-8.0 * s, spread, d));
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

fn draw_glass(pix: &mut Pixmap, g: &Pill, bd: &Backdrop, s: f32) {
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
    box_blur(&mut img, rw, rh, (7.0 * s).round() as usize);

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

    let band = (20.0 * s).min(g.h * 0.5).min(g.w * 0.5);
    let x0 = (g.x as i32).max(0);
    let x1 = ((g.x + g.w).ceil() as i32).min(w);
    let y0 = (g.y as i32).max(0);
    let y1 = ((g.y + g.h).ceil() as i32).min(h);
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
            let mut t = 0.0;
            let (mut sx, mut sy) = (px, py);
            if depth < band {
                t = 1.0 - depth.max(0.0) / band;
                // Lentille : près du bord on va chercher le fond plus à
                // l'intérieur, ce qui "tord" le décor comme du verre épais.
                let off = t * t * band * 0.95;
                sx -= nx * off;
                sy -= ny * off;
            }
            let mut c = sample(sx, sy);
            let lum = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            let vy = ((py - g.y) / g.h).clamp(0.0, 1.0);
            let tint = 0.34 + 0.14 * (1.0 - vy) + 0.28 * t * t * t;
            for k in 0..3 {
                let v = (lum + (c[k] - lum) * 1.55) * 1.05;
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

fn draw_rim(pix: &mut Pixmap, g: &Pill, s: f32) {
    // Liseré sombre très léger pour détacher le verre des fonds clairs.
    if let Some(p) = rrect(g.x - 0.5, g.y - 0.5, g.w + 1.0, g.h + 1.0, g.r + 0.5) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(20, 16, 40, 22));
        paint.anti_alias = true;
        pix.stroke_path(&p, &paint, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
    }
    // Reflet blanc : fort en haut, discret en bas.
    let inset = 0.9 * s;
    if let Some(p) = rrect(g.x + inset, g.y + inset, g.w - 2.0 * inset, g.h - 2.0 * inset, (g.r - inset).max(0.0)) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        if let Some(sh) = white_gradient(g.y, g.y + g.h, 0.98, 0.35) {
            paint.shader = sh;
        }
        pix.stroke_path(&p, &paint, &Stroke { width: 1.6 * s, ..Default::default() }, Transform::identity(), None);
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

fn icon_phone(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, clip: &Mask) {
    let (w, h) = (12.0 * s, 19.0 * s);
    if let Some(p) = rrect(cx - w / 2.0, cy - h / 2.0, w, h, 2.6 * s) {
        pix.stroke_path(&p, &ink(INK, a), &stroke(1.7 * s), Transform::identity(), Some(clip));
    }
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - 4.5 * s);
    pb.line_to(cx, cy + 2.0 * s);
    pb.move_to(cx - 2.8 * s, cy - 0.6 * s);
    pb.line_to(cx, cy + 2.2 * s);
    pb.line_to(cx + 2.8 * s, cy - 0.6 * s);
    if let Some(p) = pb.finish() {
        pix.stroke_path(&p, &ink(INK, a), &stroke(1.7 * s), Transform::identity(), Some(clip));
    }
}

fn icon_laptop(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, clip: &Mask) {
    if let Some(p) = rrect(cx - 9.0 * s, cy - 7.0 * s, 18.0 * s, 12.0 * s, 1.8 * s) {
        pix.stroke_path(&p, &ink(INK, a), &stroke(1.7 * s), Transform::identity(), Some(clip));
    }
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 12.0 * s, cy + 8.0 * s);
    pb.line_to(cx + 12.0 * s, cy + 8.0 * s);
    if let Some(p) = pb.finish() {
        pix.stroke_path(&p, &ink(INK, a), &stroke(1.7 * s), Transform::identity(), Some(clip));
    }
}

fn icon_device(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, phone: bool, clip: &Mask) {
    if phone {
        let (w, h) = (12.0 * s, 19.0 * s);
        if let Some(p) = rrect(cx - w / 2.0, cy - h / 2.0, w, h, 2.6 * s) {
            pix.stroke_path(&p, &ink(INK, a), &stroke(1.7 * s), Transform::identity(), Some(clip));
        }
        if let Some(p) = rrect(cx - 2.0 * s, cy + h / 2.0 - 3.6 * s, 4.0 * s, 1.4 * s, 0.7 * s) {
            pix.fill_path(&p, &ink(INK, a), FillRule::Winding, Transform::identity(), Some(clip));
        }
    } else {
        icon_laptop(pix, cx, cy, s, a, clip);
    }
}

/// Bulle de verre ronde (ou pilule) : remplissage blanc + liseré dégradé.
fn glass_bubble(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, fill: f32, a: f32, clip: &Mask) {
    if let Some(p) = rrect(x, y, w, h, r) {
        pix.fill_path(&p, &ink([255, 255, 255], fill * a), FillRule::Winding, Transform::identity(), Some(clip));
        let mut rim = Paint::default();
        rim.anti_alias = true;
        if let Some(sh) = white_gradient(y, y + h, 1.0 * a, 0.3 * a) {
            rim.shader = sh;
        }
        pix.stroke_path(&p, &rim, &stroke(1.4), Transform::identity(), Some(clip));
    }
}

fn icon_arrow_up(pix: &mut Pixmap, cx: f32, cy: f32, s: f32, a: f32, clip: &Mask) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy + 6.0 * s);
    pb.line_to(cx, cy - 6.0 * s);
    pb.move_to(cx - 5.0 * s, cy - 1.0 * s);
    pb.line_to(cx, cy - 6.0 * s);
    pb.line_to(cx + 5.0 * s, cy - 1.0 * s);
    if let Some(p) = pb.finish() {
        pix.stroke_path(&p, &ink(INK, a), &stroke(2.0 * s), Transform::identity(), Some(clip));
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
        pix.stroke_path(&p, &ink(INK, a), &stroke(2.4 * s), Transform::identity(), Some(clip));
    }
}

fn icon_file(pix: &mut Pixmap, x: f32, y: f32, s: f32, a: f32, clip: &Mask) {
    let (w, h, f) = (22.0 * s, 28.0 * s, 7.0 * s);
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + w - f, y);
    pb.line_to(x + w, y + f);
    pb.line_to(x + w, y + h);
    pb.line_to(x, y + h);
    pb.close();
    if let Some(p) = pb.finish() {
        let mut paint = ink([255, 255, 255], a * 0.95);
        pix.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), Some(clip));
        paint = ink(INK, a * 0.18);
        pix.stroke_path(&p, &paint, &stroke(1.0 * s), Transform::identity(), Some(clip));
    }
    if let Some(p) = rrect(x + 4.0 * s, y + 15.0 * s, 14.0 * s, 6.0 * s, 1.5 * s) {
        pix.fill_path(&p, &ink([0xe5, 0x48, 0x4d], a), FillRule::Winding, Transform::identity(), Some(clip));
    }
}

fn draw_content(pix: &mut Pixmap, g: &Pill, f: &Frame, fonts: &Fonts, clip: &Mask) {
    let s = f.scale;
    let a = f.content_alpha;
    // Légère montée pendant l'apparition, comme le fondu des maquettes.
    let lift = (1.0 - a) * 4.0 * s;
    let cy = g.y + g.h / 2.0 + lift;
    match f.content {
        Content::None => {}
        Content::Peek { label } => {
            let size = 14.0 * s;
            let tw = text_width(&fonts.semi, label, size);
            let total = 16.0 * s + 8.0 * s + tw;
            let x = g.x + (g.w - total) / 2.0;
            icon_arrow_up(pix, x + 8.0 * s, cy, s, a, clip);
            draw_text(pix, &fonts.semi, label, size, x + 24.0 * s, cy + 5.0 * s, INK, a, Some(clip));
        }
        Content::Near { title, sub, ok } => {
            let pad = 12.0 * s;
            // Creux intérieur (la "zone de dépôt").
            if let Some(p) = rrect(g.x + pad, g.y + pad, g.w - 2.0 * pad, g.h - 2.0 * pad, (g.r - pad).max(6.0 * s)) {
                pix.fill_path(&p, &ink([255, 255, 255], 0.22 * a), FillRule::Winding, Transform::identity(), Some(clip));
                let mut top = Paint::default();
                top.anti_alias = true;
                if let Some(sh) = LinearGradient::new(
                    Point::from_xy(0.0, g.y + pad),
                    Point::from_xy(0.0, g.y + pad + 14.0 * s),
                    vec![
                        GradientStop::new(0.0, Color::from_rgba(0.08, 0.06, 0.2, 0.13 * a).unwrap()),
                        GradientStop::new(1.0, Color::from_rgba(0.08, 0.06, 0.2, 0.0).unwrap()),
                    ],
                    SpreadMode::Pad,
                    Transform::identity(),
                ) {
                    top.shader = sh;
                }
                pix.fill_path(&p, &top, FillRule::Winding, Transform::identity(), Some(clip));
                let mut rim = Paint::default();
                rim.anti_alias = true;
                if let Some(sh) = white_gradient(g.y + pad, g.y + g.h - pad, 0.15 * a, 0.85 * a) {
                    rim.shader = sh;
                }
                pix.stroke_path(&p, &rim, &stroke(1.2 * s), Transform::identity(), Some(clip));
            }
            // Bouton rond en verre avec le téléphone.
            let d = 64.0 * s;
            let bx = g.x + pad + 22.0 * s;
            let by = cy - d / 2.0;
            if let Some(p) = rrect(bx, by, d, d, d / 2.0) {
                pix.fill_path(&p, &ink([255, 255, 255], 0.5 * a), FillRule::Winding, Transform::identity(), Some(clip));
                let mut rim = Paint::default();
                rim.anti_alias = true;
                if let Some(sh) = white_gradient(by, by + d, 1.0 * a, 0.3 * a) {
                    rim.shader = sh;
                }
                pix.stroke_path(&p, &rim, &stroke(1.4 * s), Transform::identity(), Some(clip));
            }
            if *ok {
                icon_phone(pix, bx + d / 2.0, cy, s * 1.2, a, clip);
            } else {
                icon_check(pix, bx + d / 2.0, cy, s, a, false, clip);
            }
            let tx = bx + d + 18.0 * s;
            let max_w = g.x + g.w - pad - 18.0 * s - tx;
            let t = ellipsize(&fonts.bold, title, 20.0 * s, max_w);
            let st = ellipsize(&fonts.regular, sub, 13.0 * s, max_w);
            draw_text(pix, &fonts.bold, &t, 20.0 * s, tx, cy - 2.0 * s, INK, a, Some(clip));
            draw_text(pix, &fonts.regular, &st, 13.0 * s, tx, cy + 18.0 * s, INK_SOFT, a, Some(clip));
        }
        Content::Pick { title, chips, hover } => {
            let ox = g.x + g.w / 2.0 - f.cx * s; // décalage si la pilule n'est pas centrée
            let size = 15.0 * s;
            let t = ellipsize(&fonts.bold, title, size, g.w - 40.0 * s);
            let tw = text_width(&fonts.bold, &t, size);
            draw_text(pix, &fonts.bold, &t, size, g.x + (g.w - tw) / 2.0, g.y + 34.0 * s + lift, INK, a, Some(clip));
            for (i, (c, (lx, ly))) in chips.iter().zip(chip_centers(chips.len(), f.cx, f.top)).enumerate() {
                let hot = *hover == Some(i);
                let d = CHIP_D * s * if hot { 1.14 } else { 1.0 };
                let (bx, by) = (lx * s + ox, ly * s + lift);
                glass_bubble(pix, bx - d / 2.0, by - d / 2.0, d, d, d / 2.0, if hot { 0.92 } else { 0.5 }, a, clip);
                icon_device(pix, bx, by, s * if hot { 1.3 } else { 1.15 }, a, c.phone, clip);
                if !c.lan {
                    // Petit point : joint par Bluetooth.
                    if let Some(p) = rrect(bx + d * 0.30, by - d * 0.42, 9.0 * s, 9.0 * s, 4.5 * s) {
                        pix.fill_path(&p, &ink([0x3b, 0x6c, 0xf6], a), FillRule::Winding, Transform::identity(), Some(clip));
                    }
                }
                let ns = 12.5 * s;
                let n = ellipsize(if hot { &fonts.semi } else { &fonts.regular }, &c.name, ns, 98.0 * s);
                let nw = text_width(&fonts.regular, &n, ns);
                draw_text(pix, if hot { &fonts.semi } else { &fonts.regular }, &n, ns, bx - nw / 2.0, by + CHIP_D * s / 2.0 + 19.0 * s, if hot { INK } else { INK_SOFT }, a, Some(clip));
            }
        }
        Content::Ask { from, phone, summary, hover } => {
            let pad = 16.0 * s;
            let d = 50.0 * s;
            glass_bubble(pix, g.x + pad, cy - d / 2.0, d, d, d / 2.0, 0.55, a, clip);
            icon_device(pix, g.x + pad + d / 2.0, cy, s * 1.15, a, *phone, clip);
            let gx = g.x + g.w / 2.0 - f.cx * s;
            let b = ask_buttons(f.cx, f.top, g.w / s, g.h / s);
            let tx = g.x + pad + d + 14.0 * s;
            let max_w = b[0].0 * s + gx - 12.0 * s - tx;
            let t = ellipsize(&fonts.bold, &format!("{from} veut vous envoyer"), 15.0 * s, max_w);
            let st = ellipsize(&fonts.regular, summary, 13.0 * s, max_w);
            draw_text(pix, &fonts.bold, &t, 15.0 * s, tx, cy - 3.0 * s, INK, a, Some(clip));
            draw_text(pix, &fonts.regular, &st, 13.0 * s, tx, cy + 15.0 * s, INK_SOFT, a, Some(clip));
            for (k, (bx, by, bw, bh)) in b.iter().enumerate() {
                let (x, y, w, h) = (bx * s + gx, by * s + lift, bw * s, bh * s);
                let hot = *hover == k as u8 + 1;
                let label = if k == 0 { "Refuser" } else { "Accepter" };
                if k == 1 {
                    if let Some(p) = rrect(x, y, w, h, h / 2.0) {
                        pix.fill_path(&p, &ink(INK, a * if hot { 1.0 } else { 0.88 }), FillRule::Winding, Transform::identity(), Some(clip));
                    }
                } else {
                    glass_bubble(pix, x, y, w, h, h / 2.0, if hot { 0.85 } else { 0.5 }, a, clip);
                }
                let ls = 14.0 * s;
                let lw = text_width(&fonts.semi, label, ls);
                draw_text(pix, &fonts.semi, label, ls, x + (w - lw) / 2.0, y + h / 2.0 + 5.0 * s, if k == 1 { [255, 255, 255] } else { INK }, a, Some(clip));
            }
        }
        Content::Sending { name, progress, right } => {
            let pad = 24.0 * s;
            icon_file(pix, g.x + pad, cy - 14.0 * s, s, a, clip);
            let tx = g.x + pad + 34.0 * s;
            let rw = text_width(&fonts.regular, right, 13.0 * s);
            let max_w = g.x + g.w - pad - rw - 12.0 * s - tx;
            let n = ellipsize(&fonts.semi, name, 14.0 * s, max_w);
            draw_text(pix, &fonts.semi, &n, 14.0 * s, tx, cy - 4.0 * s, INK, a, Some(clip));
            draw_text(pix, &fonts.regular, right, 13.0 * s, g.x + g.w - pad - rw, cy - 4.0 * s, INK_SOFT, a, Some(clip));
            let bw = g.x + g.w - pad - tx;
            let by = cy + 6.0 * s;
            if let Some(p) = rrect(tx, by, bw, 6.0 * s, 3.0 * s) {
                pix.fill_path(&p, &ink(INK, 0.11 * a), FillRule::Winding, Transform::identity(), Some(clip));
            }
            let fw = (bw * progress.clamp(0.0, 1.0)).max(6.0 * s);
            if let Some(p) = rrect(tx, by, fw, 6.0 * s, 3.0 * s) {
                pix.fill_path(&p, &ink(INK, a), FillRule::Winding, Transform::identity(), Some(clip));
            }
        }
        Content::Done { ok, text } => {
            let size = 14.0 * s;
            let t = ellipsize(&fonts.semi, text, size, g.w - 70.0 * s);
            let tw = text_width(&fonts.semi, &t, size);
            let total = 18.0 * s + 10.0 * s + tw;
            let x = g.x + (g.w - total) / 2.0;
            icon_check(pix, x + 9.0 * s, cy, s, a, *ok, clip);
            draw_text(pix, &fonts.semi, &t, size, x + 28.0 * s, cy + 5.0 * s, INK, a, Some(clip));
        }
    }
}
