//! Repo chores.
//!
//! ```text
//! cargo run -p xtask -- desktop-icon [--font F] [--out packaging/icon/0bidii.svg]
//!     The app icon: the outer frame of an OBD-II plug, flipped upside down (narrow top,
//!     wide bottom), filled with "0BIDII", flat white on transparent. Also writes a tightly
//!     cropped <name>-wordmark.svg for use inside the app.
//!
//! cargo run -p xtask -- zima-icons <dir> [--from-existing] [--font F]
//!     The ZimaOS web app's icons: logo-mark.svg (wordmark), logo-bg.svg / logo-maskable.svg
//!     (square tiles) and icon-180/192/512.png + icon-maskable-512.png. With --from-existing
//!     it keeps your logo-mark.svg and only rebuilds the tiles and PNGs.
//! ```
//!
//! Letters are converted to vector paths (DejaVu Sans Condensed Bold, a free font), so the
//! icons look the same everywhere with no fonts installed.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use ttf_parser::{Face, GlyphId, OutlineBuilder};

const DEFAULT_FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSansCondensed-Bold.ttf";
const TEXT: &str = "0BIDII";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let font_path = flag("--font").or_else(|| std::env::var("LOGO_FONT").ok()).unwrap_or_else(|| DEFAULT_FONT.into());
    let result = match args.first().map(String::as_str) {
        Some("desktop-icon") => {
            let out = PathBuf::from(flag("--out").unwrap_or_else(|| "packaging/icon/0bidii.svg".into()));
            load_font(&font_path).and_then(|data| desktop_icon(&data, &out))
        }
        Some("zima-icons") => match args.get(1).filter(|a| !a.starts_with("--")) {
            Some(dir) => {
                let from_existing = args.iter().any(|a| a == "--from-existing");
                let data = if from_existing { Ok(vec![]) } else { load_font(&font_path) };
                data.and_then(|d| zima_icons(&d, Path::new(dir), from_existing))
            }
            None => Err("usage: cargo run -p xtask -- zima-icons <dir> [--from-existing]".into()),
        },
        _ => Err("usage: cargo run -p xtask -- desktop-icon | zima-icons <dir>".into()),
    };
    if let Err(e) = result {
        eprintln!("xtask: {e}");
        std::process::exit(1);
    }
}

fn load_font(path: &str) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("can't read the font {path}: {e} (pass --font or set LOGO_FONT)"))
}

type Pt = (f64, f64);

fn lerp(a: Pt, b: Pt, t: f64) -> Pt {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn n(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

/// Rounded trapezoid through four corners (tl, tr, br, bl).
fn frame_path(pts: [Pt; 4], r: f64) -> String {
    let mut d = Vec::new();
    for i in 0..4 {
        let p = pts[i];
        let (prev, next) = (pts[(i + 3) % 4], pts[(i + 1) % 4]);
        // pull back from the corner along both edges, then curve through it
        let back = |a: Pt, b: Pt| lerp(a, b, (r / ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()).min(0.45));
        let (a, b) = (back(p, prev), back(p, next));
        d.push(format!("{} {:.1} {:.1} Q {} {} {:.1} {:.1}", if i == 0 { "M" } else { "L" }, a.0, a.1, n(p.0), n(p.1), b.0, b.1));
    }
    d.join(" ") + " Z"
}

/// SVG path data for glyph outlines, transformed by (scale, -scale) and an offset.
struct PathPen {
    d: String,
    k: f64,
    ox: f64,
    oy: f64,
}

impl PathPen {
    fn p(&self, x: f32, y: f32) -> String {
        format!("{} {}", n(self.ox + x as f64 * self.k), n(self.oy - y as f64 * self.k))
    }
}

impl OutlineBuilder for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        let s = format!("M{}", self.p(x, y));
        self.d.push_str(&s);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let s = format!("L{}", self.p(x, y));
        self.d.push_str(&s);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let s = format!("Q{} {}", self.p(x1, y1), self.p(x, y));
        self.d.push_str(&s);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let s = format!("C{} {} {}", self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        self.d.push_str(&s);
    }
    fn close(&mut self) {
        self.d.push('Z');
    }
}

/// (glyph x offset, ink box (x0, y0, x1, y1)) in px
type Placed = (f64, (f64, f64, f64, f64));

struct Glyph {
    id: GlyphId,
    advance: f64,
    /// ink box in font units: (xmin, ymin, xmax, ymax)
    bbox: (f64, f64, f64, f64),
}

fn glyphs(face: &Face) -> Result<Vec<Glyph>, String> {
    TEXT.chars()
        .map(|ch| {
            let id = face.glyph_index(ch).ok_or_else(|| format!("the font has no glyph for {ch:?}"))?;
            let b = face.glyph_bounding_box(id).ok_or_else(|| format!("no outline for {ch:?}"))?;
            Ok(Glyph {
                id,
                advance: face.glyph_hor_advance(id).unwrap_or(0) as f64,
                bbox: (b.x_min as f64, b.y_min as f64, b.x_max as f64, b.y_max as f64),
            })
        })
        .collect()
}

fn word_path(face: &Face, gs: &[Glyph], placed: &[(f64, f64)], k: f64) -> String {
    let mut d = String::new();
    for (g, (ox, oy)) in gs.iter().zip(placed) {
        let mut pen = PathPen { d: String::new(), k, ox: *ox, oy: *oy };
        face.outline_glyph(g.id, &mut pen);
        if !d.is_empty() {
            d.push(' ');
        }
        d.push_str(&pen.d);
    }
    d
}

// ---------------------------------------------------------------- desktop icon

struct Frame {
    top_y: f64,
    bot_y: f64,
    top_l: f64,
    top_r: f64,
    bot_l: f64,
    bot_r: f64,
}

const STROKE: f64 = 13.0;
const R: f64 = 22.0;
const GAP: f64 = 9.0;

impl Frame {
    /// Usable x range inside the frame at height y (accounts for stroke + gap).
    fn inner_x(&self, y: f64) -> (f64, f64) {
        let t = (y - self.top_y) / (self.bot_y - self.top_y);
        let left = self.top_l + (self.bot_l - self.top_l) * t;
        let right = self.top_r + (self.bot_r - self.top_r) * t;
        let pad = STROKE / 2.0 + GAP;
        (left + pad * 1.08, right - pad * 1.08) // slanted walls need a touch more
    }
}

/// Per-glyph (x offset, ink box in px) for the word at this scale, centred on x=128.
fn layout(gs: &[Glyph], scale: f64, baseline: f64, tracking: f64) -> Vec<Placed> {
    let mut out = Vec::new();
    let mut x = 0.0;
    for g in gs {
        let (xmin, ymin, xmax, ymax) = g.bbox;
        out.push((x, (x + xmin * scale, baseline - ymax * scale, x + xmax * scale, baseline - ymin * scale)));
        x += g.advance * scale + tracking;
    }
    let shift = 128.0 - (out[0].1 .0 + out[out.len() - 1].1 .2) / 2.0;
    out.into_iter().map(|(ox, b)| (ox + shift, (b.0 + shift, b.1, b.2 + shift, b.3))).collect()
}

fn fits(f: &Frame, lay: &[Placed]) -> bool {
    for (_, (x0, y0, x1, y1)) in lay {
        if *y0 < f.top_y + STROKE / 2.0 + GAP || *y1 > f.bot_y - STROKE / 2.0 - GAP {
            return false;
        }
        for y in [*y0, (y0 + y1) / 2.0, *y1] {
            let (lo, hi) = f.inner_x(y);
            if *x0 < lo || *x1 > hi {
                return false;
            }
        }
    }
    true
}

/// Largest letters that fit the frame: (scale, baseline).
fn solve(f: &Frame, gs: &[Glyph]) -> (f64, f64) {
    let mut best: Option<(f64, f64)> = None;
    let mut baseline = (f.top_y + 20.0).floor();
    while baseline < f.bot_y.floor() {
        let (mut lo, mut hi) = (0.005, 0.2);
        for _ in 0..36 {
            let mid = (lo + hi) / 2.0;
            if fits(f, &layout(gs, mid, baseline, mid * 40.0)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        if best.is_none_or(|b| lo > b.0 + 1e-6) {
            best = Some((lo, baseline));
        }
        baseline += 1.0;
    }
    best.unwrap()
}

fn desktop_frame(h: f64) -> Frame {
    const SLANT: f64 = 0.30; // horizontal inset of each wall per unit of height
    Frame { top_y: 128.0 - h / 2.0, bot_y: 128.0 + h / 2.0, bot_l: 8.0, bot_r: 248.0, top_l: 8.0 + SLANT * h, top_r: 248.0 - SLANT * h }
}

fn desktop_icon(font: &[u8], out: &Path) -> Result<(), String> {
    let face = Face::parse(font, 0).map_err(|e| format!("bad font: {e}"))?;
    let gs = glyphs(&face)?;
    // Pick the frame height where the letters fill it top to bottom (same wall slant,
    // frame centred in the icon), then lay the word out.
    let mut choice: Option<(f64, f64, f64, f64)> = None;
    for h in (70..150).step_by(2) {
        let f = desktop_frame(h as f64);
        let (sc, bl) = solve(&f, &gs);
        let lay = layout(&gs, sc, bl, sc * 40.0);
        let top_ink = lay.iter().map(|(_, b)| b.1).fold(f64::INFINITY, f64::min);
        let slack = top_ink - (f.top_y + STROKE / 2.0 + GAP);
        let score = sc - 0.0004 * slack.max(0.0); // big letters, little empty space above them
        if choice.is_none_or(|c| score > c.0) {
            choice = Some((score, h as f64, sc, bl));
        }
    }
    let (_, h, scale, baseline) = choice.unwrap();
    let f = desktop_frame(h);
    let lay = layout(&gs, scale, baseline, scale * 40.0);
    let placed: Vec<(f64, f64)> = lay.iter().map(|(ox, _)| (*ox, baseline)).collect();
    let frame = frame_path([(f.top_l, f.top_y), (f.top_r, f.top_y), (f.bot_r, f.bot_y), (f.bot_l, f.bot_y)], R);
    let body = format!(
        "  <title>0BIDII</title>\n  <path d=\"{frame}\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"{}\" stroke-linejoin=\"round\"/>\n  <path d=\"{}\" fill=\"#ffffff\"/>\n</svg>\n",
        n(STROKE),
        word_path(&face, &gs, &placed, scale)
    );
    let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 256 256\" width=\"256\" height=\"256\">\n{body}");
    fs::write(out, &svg).map_err(|e| e.to_string())?;
    // Tightly cropped copy for use inside the app (same drawing, no empty margins)
    let pad = STROKE / 2.0 + 2.0;
    let wide = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 {:.1} 256 {:.1}\" width=\"256\" height=\"{:.0}\">\n{body}",
        f.top_y - pad,
        f.bot_y - f.top_y + 2.0 * pad,
        f.bot_y - f.top_y + 2.0 * pad
    );
    let stem = out.file_stem().unwrap_or_default().to_string_lossy();
    fs::write(out.with_file_name(format!("{stem}-wordmark.svg")), wide).map_err(|e| e.to_string())?;
    println!("wrote {} (frame height {h}, scale {scale:.4}, baseline {baseline})", out.display());
    Ok(())
}

// ---------------------------------------------------------------- ZimaOS icons

fn zima_mark(font: &[u8]) -> Result<String, String> {
    // Shell ~2:1 like a real J1962, flipped
    let (top_y, bot_y, top_l, top_r, bot_l, bot_r) = (20.0, 196.0, 70.0, 362.0, 20.0, 412.0);
    let (stroke, r, gap) = (16.0, 28.0, 12.0);
    let (w, h) = (bot_r + bot_l, bot_y + top_y);
    let inner = |y: f64| {
        let t = (y - top_y) / (bot_y - top_y);
        let pad = (stroke / 2.0 + gap) * 1.1;
        (top_l + (bot_l - top_l) * t + pad, top_r + (bot_r - top_r) * t - pad)
    };
    let face = Face::parse(font, 0).map_err(|e| format!("bad font: {e}"))?;
    let gs = glyphs(&face)?;
    let upem = face.units_per_em() as f64;
    // glyph origins and the word's ink box at a size, with x0 = baseline = 0
    let measure = |size: f64| {
        let k = size / upem;
        let mut x = 0.0;
        let (mut x1, mut y1, mut x2, mut y2) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        let mut origins = Vec::new();
        for g in &gs {
            origins.push(x);
            let (a, b, c, d) = g.bbox;
            x1 = x1.min(x + a * k);
            x2 = x2.max(x + c * k);
            y1 = y1.min(-d * k);
            y2 = y2.max(-b * k);
            x += g.advance * k + 0.01 * size;
        }
        (origins, (x1, y1, x2, y2))
    };
    // largest size whose ink box fits inside the frame, centred
    let cy = (top_y + bot_y) / 2.0 + 4.0;
    let (mut lo, mut hi) = (20.0, 200.0);
    for _ in 0..40 {
        let size = (lo + hi) / 2.0;
        let (_, (x1, y1, x2, y2)) = measure(size);
        let (top, bot) = (cy - (y2 - y1) / 2.0, cy + (y2 - y1) / 2.0);
        let (l, rr) = inner(top); // narrowest point of the text block is its top edge
        let ok = (x2 - x1) <= (rr - l) && top >= top_y + stroke / 2.0 + gap && bot <= bot_y - stroke / 2.0 - gap;
        if ok {
            lo = size;
        } else {
            hi = size;
        }
    }
    let (origins, (x1, y1, x2, y2)) = measure(lo);
    let (dx, dy) = (w / 2.0 - (x1 + x2) / 2.0, cy - (y1 + y2) / 2.0);
    let placed: Vec<(f64, f64)> = origins.iter().map(|x| (x + dx, dy)).collect();
    let frame = frame_path([(top_l, top_y), (top_r, top_y), (bot_r, bot_y), (bot_l, bot_y)], r);
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\"><path d=\"{frame}\" fill=\"none\" stroke=\"#fff\" stroke-width=\"{}\" stroke-linejoin=\"round\"/><path d=\"{}\" fill=\"#fff\"/></svg>",
        n(w),
        n(h),
        n(stroke),
        word_path(&face, &gs, &placed, lo / upem)
    ))
}

/// Square icon: the wordmark centred on a dark tile.
fn tile_svg(mark: &str, scale: f64) -> Result<String, String> {
    let vb = mark.split("viewBox=\"").nth(1).and_then(|s| s.split('"').next()).ok_or("logo-mark.svg has no viewBox")?;
    let v: Vec<f64> = vb.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    let [vx, vy, vw, vh] = v[..] else { return Err("logo-mark.svg viewBox needs 4 numbers".into()) };
    let body = mark.split_once('>').map(|(_, b)| b).unwrap_or("");
    let body = body.rsplit_once("</svg>").map(|(b, _)| b).unwrap_or(body);
    let s = 512.0;
    let k = s * scale / vw;
    let (tx, ty) = ((s - vw * k) / 2.0 - vx * k, (s - vh * k) / 2.0 - vy * k);
    let mut out = String::new();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 512 512\"><rect width=\"512\" height=\"512\" fill=\"#0b0b0d\"/><g transform=\"translate({tx:.2} {ty:.2}) scale({k:.4})\">{body}</g></svg>"
    );
    Ok(out)
}

fn png(svg: &str, px: u32, out: &Path) -> Result<(), String> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).map_err(|e| e.to_string())?;
    let mut pixmap = tiny_skia::Pixmap::new(px, px).ok_or("bad size")?;
    let size = tree.size();
    let tf = tiny_skia::Transform::from_scale(px as f32 / size.width(), px as f32 / size.height());
    resvg::render(&tree, tf, &mut pixmap.as_mut());
    pixmap.save_png(out).map_err(|e| e.to_string())
}

fn zima_icons(font: &[u8], dir: &Path, from_existing: bool) -> Result<(), String> {
    let mark_path = dir.join("logo-mark.svg");
    if !from_existing {
        fs::write(&mark_path, zima_mark(font)?).map_err(|e| e.to_string())?;
    }
    let mark = fs::read_to_string(&mark_path).map_err(|e| format!("{}: {e}", mark_path.display()))?;
    let bg = tile_svg(&mark, 0.80)?;
    let maskable = tile_svg(&mark, 0.62)?;
    fs::write(dir.join("logo-bg.svg"), &bg).map_err(|e| e.to_string())?;
    fs::write(dir.join("logo-maskable.svg"), &maskable).map_err(|e| e.to_string())?;
    for px in [180, 192, 512] {
        png(&bg, px, &dir.join(format!("icon-{px}.png")))?;
    }
    png(&maskable, 512, &dir.join("icon-maskable-512.png"))?;
    let _ = fs::remove_file(dir.join("logo.svg"));
    println!("ok");
    Ok(())
}
