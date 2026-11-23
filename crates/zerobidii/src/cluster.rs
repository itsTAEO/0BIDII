//! Civic-style digital instrument cluster for the terminal.
//!
//! Two dial gauges drawn with braille dots (tach left with the red 6.5-8k band,
//! speedometer right), a big digital mph readout in the middle, info panels in
//! the dials, and a bottom status strip - on a navy background with a purple glow
//! behind each dial, like the 11th-gen Civic's 10.2" display.
//!
//! Everything shown is real data from the car (or the simulator). Nothing is faked:
//! values the car doesn't report show as "--".

use std::f64::consts::PI;
use std::fmt::Write as _;

use chrono::Local;

use crate::pids::{name_of, unit_of};
use crate::session::Values;
use crate::util::thousands_f;

type Rgb = (u8, u8, u8);

const BG_EDGE: Rgb = (6, 8, 26);
const BG_GLOW: Rgb = (58, 44, 122);
const WHITE: Rgb = (238, 240, 255);
const DIM: Rgb = (110, 118, 172);
const FAINT: Rgb = (64, 70, 120);
const RED: Rgb = (235, 52, 52);
const GREEN: Rgb = (90, 220, 140);

pub const GAUGE_W: usize = 32;
pub const CENTER_W: usize = 20;
pub const ROWS: usize = 15;
pub const MIN_WIDTH: usize = GAUGE_W * 2 + CENTER_W + 4;
const WIDTH: usize = GAUGE_W * 2 + CENTER_W + 2;

/// What the cluster shows besides the readings.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub mock: bool,
    /// unix time the dash started
    pub started: f64,
    pub logging: bool,
}

fn lerp(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round() as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

// ---------------------------------------------------------------- styled text

#[derive(Clone, Copy, PartialEq)]
struct Style {
    fg: Option<Rgb>,
    bg: Rgb,
    bold: bool,
}

/// One terminal line made of styled characters.
#[derive(Clone, Default)]
pub struct Line(Vec<(char, Style)>);

impl Line {
    fn push_str(&mut self, s: &str, fg: Option<Rgb>, bg: Rgb, bold: bool) {
        for ch in s.chars() {
            self.0.push((ch, Style { fg, bg, bold }));
        }
    }

    fn extend(&mut self, other: &Line) {
        self.0.extend_from_slice(&other.0);
    }

    pub fn plain(&self) -> String {
        self.0.iter().map(|(c, _)| *c).collect()
    }

    pub fn ansi(&self) -> String {
        let mut out = String::new();
        let mut last: Option<Style> = None;
        for (ch, st) in &self.0 {
            if last != Some(*st) {
                out.push_str("\x1b[0m");
                if st.bold {
                    out.push_str("\x1b[1m");
                }
                if let Some((r, g, b)) = st.fg {
                    let _ = write!(out, "\x1b[38;2;{r};{g};{b}m");
                }
                let (r, g, b) = st.bg;
                let _ = write!(out, "\x1b[48;2;{r};{g};{b}m");
                last = Some(*st);
            }
            out.push(*ch);
        }
        out.push_str("\x1b[0m");
        out
    }
}

// ---------------------------------------------------------------- canvas

/// [row][col] braille dot bits
const BRAILLE: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// Character grid with braille sub-pixels, per-cell colors and a glow background.
struct Canvas {
    cols: usize,
    rows: usize,
    bits: Vec<Vec<u32>>,
    color: Vec<Vec<Option<Rgb>>>,
    prio: Vec<Vec<u8>>,
    text: Vec<Vec<Option<(char, Rgb, bool)>>>,
    bg: Vec<Vec<Rgb>>,
}

impl Canvas {
    fn new(cols: usize, rows: usize, glow_at: Option<(f64, f64)>, glow_r: f64) -> Self {
        let mut bg = vec![vec![BG_EDGE; cols]; rows];
        if let Some((gx, gy)) = glow_at {
            for (r, row) in bg.iter_mut().enumerate() {
                for (c, cell) in row.iter_mut().enumerate() {
                    let d = ((c as f64 - gx) / glow_r).hypot((r as f64 - gy) * 2.0 / glow_r);
                    *cell = lerp(BG_GLOW, BG_EDGE, d.powf(1.4));
                }
            }
        }
        Canvas {
            cols,
            rows,
            bits: vec![vec![0; cols]; rows],
            color: vec![vec![None; cols]; rows],
            prio: vec![vec![0; cols]; rows],
            text: vec![vec![None; cols]; rows],
            bg,
        }
    }

    fn dot(&mut self, x: f64, y: f64, color: Rgb, prio: u8) {
        let (xi, yi) = (x.round() as i64, y.round() as i64);
        if xi < 0 || yi < 0 {
            return;
        }
        let (c, r) = ((xi / 2) as usize, (yi / 4) as usize);
        if c >= self.cols || r >= self.rows {
            return;
        }
        self.bits[r][c] |= BRAILLE[(yi % 4) as usize][(xi % 2) as usize];
        if prio >= self.prio[r][c] {
            self.color[r][c] = Some(color);
            self.prio[r][c] = prio;
        }
    }

    fn line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, color: Rgb, prio: u8) {
        let n = (x1 - x0).abs().max((y1 - y0).abs()) as usize + 1;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            self.dot(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, color, prio);
        }
    }

    fn put(&mut self, col: i64, row: usize, s: &str, color: Rgb, bold: bool, center: bool) {
        let len = s.chars().count() as i64;
        let start = if center { col - len / 2 } else { col };
        for (i, ch) in s.chars().enumerate() {
            let c = start + i as i64;
            if c >= 0 && (c as usize) < self.cols && row < self.rows {
                self.text[row][c as usize] = Some((ch, color, bold));
            }
        }
    }

    fn lines(&self) -> Vec<Line> {
        (0..self.rows)
            .map(|r| {
                let mut l = Line::default();
                for c in 0..self.cols {
                    let bg = self.bg[r][c];
                    if let Some((ch, fg, bold)) = self.text[r][c] {
                        l.0.push((ch, Style { fg: Some(fg), bg, bold }));
                    } else if self.bits[r][c] != 0 {
                        let ch = char::from_u32(0x2800 + self.bits[r][c]).unwrap_or(' ');
                        l.0.push((ch, Style { fg: self.color[r][c], bg, bold: false }));
                    } else {
                        l.0.push((' ', Style { fg: None, bg, bold: false }));
                    }
                }
                l
            })
            .collect()
    }
}

// ---------------------------------------------------------------- dials

/// 7:30 clockwise to 4:30
const START: f64 = 225.0 * PI / 180.0;
const SWEEP: f64 = 270.0 * PI / 180.0;

fn angle(frac: f64) -> f64 {
    START - SWEEP * frac.clamp(0.0, 1.0)
}

fn dial(value: Option<f64>, vmax: f64, major: f64, minor: f64, red_from: Option<f64>) -> Canvas {
    let mut cv = Canvas::new(GAUGE_W, ROWS, Some((GAUGE_W as f64 / 2.0, ROWS as f64 / 2.0 - 0.5)), GAUGE_W as f64 * 0.62);
    let (cx, cy) = (GAUGE_W as f64, (ROWS * 2 - 1) as f64); // center in dots (cols*2 wide, rows*4 tall)
    let r_ = ((GAUGE_W - 3).min(ROWS * 2 - 3)) as f64;
    let in_red = |v: f64| red_from.is_some_and(|r| v >= r);

    // track arc + redline band
    let steps = 360;
    for i in 0..=steps {
        let f = i as f64 / steps as f64;
        let a = angle(f);
        let red = in_red(f * vmax);
        let drs: &[f64] = if red { &[-1.0, 0.0, 1.0] } else { &[0.0] };
        for dr in drs {
            cv.dot(cx + (r_ + dr) * a.cos(), cy - (r_ + dr) * a.sin(), if red { RED } else { FAINT }, if red { 3 } else { 1 });
        }
    }

    // ticks and numbers
    let mut v = 0.0;
    while v <= vmax + 1e-9 {
        let a = angle(v / vmax);
        let is_major = (v / major - (v / major).round()).abs() < 1e-6;
        let inner = r_ - if is_major { 4.0 } else { 2.0 };
        let col = if in_red(v) {
            RED
        } else if is_major {
            WHITE
        } else {
            DIM
        };
        cv.line(cx + inner * a.cos(), cy - inner * a.sin(), cx + r_ * a.cos(), cy - r_ * a.sin(), col, 4);
        if is_major {
            let lr = r_ - 8.0;
            let lc = (cx + lr * a.cos()) / 2.0;
            let lrow = (cy - lr * a.sin()) / 4.0;
            let lab = format!("{}", v as i64);
            cv.put(lc.round() as i64, (lrow - 0.4).round().max(0.0) as usize, &lab, if col == DIM { WHITE } else { col }, true, true);
        }
        v += minor;
    }

    // needle
    if let Some(val) = value {
        let a = angle(val / vmax);
        let ncol = if in_red(val) { RED } else { WHITE };
        let (r0, r1) = (r_ * 0.30, r_ - 2.0);
        cv.line(cx + r0 * a.cos(), cy - r0 * a.sin(), cx + r1 * a.cos(), cy - r1 * a.sin(), ncol, 9);
        // second strand for a thicker needle
        cv.line(cx + r0 * a.cos() + 1.0, cy - r0 * a.sin(), cx + r1 * a.cos() + 1.0, cy - r1 * a.sin(), ncol, 9);
    }
    cv
}

// ---------------------------------------------------------------- big digits

fn glyph(ch: char) -> [&'static str; 5] {
    match ch {
        '0' => ["###", "#.#", "#.#", "#.#", "###"],
        '1' => [".#.", "##.", ".#.", ".#.", "###"],
        '2' => ["###", "..#", "###", "#..", "###"],
        '3' => ["###", "..#", ".##", "..#", "###"],
        '4' => ["#.#", "#.#", "###", "..#", "..#"],
        '5' => ["###", "#..", "###", "..#", "###"],
        '6' => ["###", "#..", "###", "#.#", "###"],
        '7' => ["###", "..#", ".#.", ".#.", ".#."],
        '8' => ["###", "#.#", "###", "#.#", "###"],
        '9' => ["###", "#.#", "###", "..#", "###"],
        _ => ["...", "...", "###", "...", "..."],
    }
}

/// 3 terminal rows of half-block characters.
fn big(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut rows5 = vec![String::new(); 5];
    for (i, ch) in chars.iter().enumerate() {
        let g = glyph(*ch);
        for r in 0..5 {
            rows5[r].push_str(g[r]);
            if i < chars.len() - 1 {
                rows5[r].push('.');
            }
        }
    }
    rows5.push(".".repeat(rows5[0].len()));
    (0..6)
        .step_by(2)
        .map(|r| {
            rows5[r]
                .chars()
                .zip(rows5[r + 1].chars())
                .map(|(a, b)| match (a == '#', b == '#') {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    _ => ' ',
                })
                .collect()
        })
        .collect()
}

// ---------------------------------------------------------------- composition

fn fmt(v: Option<f64>, digits: usize, signed: bool) -> String {
    match v {
        None => "--".into(),
        Some(x) if signed => format!("{x:+.digits$}"),
        Some(x) => format!("{x:.digits$}"),
    }
}

fn get(values: &Values, k: &str) -> Option<f64> {
    values.get(k).copied().flatten()
}

fn center_panel(values: &Values, meta: &Meta) -> Canvas {
    let mut cv = Canvas::new(CENTER_W, ROWS, None, 1.0);
    let digits = get(values, "speed_mph").map(|m| format!("{}", m.round() as i64)).unwrap_or_else(|| "--".into());
    let b = big(&digits);
    let w = b[0].chars().count();
    let start = (CENTER_W as i64 - w as i64 - 4) / 2;
    for (i, row) in b.iter().enumerate() {
        cv.put(start, 1 + i, row, WHITE, true, false);
    }
    cv.put(start + w as i64 + 1, 3, "mph", WHITE, true, false);

    let mid = (CENTER_W / 2) as i64;
    match get(values, "boost_psi") {
        None => cv.put(mid, 6, "BOOST --", DIM, false, true),
        Some(boost) => {
            let label = if boost > 0.0 { "BOOST" } else { "VAC" };
            cv.put(mid, 6, &format!("{label} {boost:+.1} psi"), if boost > 0.0 { GREEN } else { DIM }, true, true);
            // bar: -14.7 .. +22 psi
            let bar_w = CENTER_W - 4;
            let frac = (boost + 14.7) / (22.0 + 14.7);
            let filled = (bar_w as f64 * frac.clamp(0.0, 1.0)).round() as usize;
            let zero = (bar_w as f64 * 14.7 / 36.7).round() as usize;
            for i in 0..bar_w {
                let (ch, col) = if i == zero {
                    ("┃", WHITE)
                } else if i < filled {
                    ("━", if i >= zero { GREEN } else { DIM })
                } else {
                    ("━", FAINT)
                };
                cv.put(2 + i as i64, 7, ch, col, false, false);
            }
        }
    }

    // little car, like the cluster's center graphic
    let car = (205, 210, 235);
    cv.put(mid, 9, "▗▛▀▀▜▖", car, false, true);
    cv.put(mid, 10, "▐▙▄▄▟▌", car, false, true);
    cv.put(mid, 11, "▝▘  ▝▘", car, false, true);
    cv.put(mid, ROWS - 2, if meta.mock { "DEMO" } else { "LIVE" }, WHITE, true, true);
    cv
}

fn render_cluster(values: &Values, meta: &Meta) -> Vec<Line> {
    let rpm = get(values, "rpm");
    let mut tach = dial(rpm.map(|r| r / 1000.0), 8.0, 1.0, 0.5, Some(6.5));
    let mut speedo = dial(get(values, "speed_mph"), 160.0, 20.0, 10.0, None);

    // tach info panel (where the cluster shows media/clock)
    let mid = (GAUGE_W / 2) as i64;
    tach.put(mid, 6, &format!("STFT {}%", fmt(get(values, "stft_pct"), 1, true)), WHITE, false, true);
    tach.put(mid, 7, &format!("LTFT {}%", fmt(get(values, "ltft_pct"), 1, true)), WHITE, false, true);
    tach.put(mid, 9, &format!("Timing {}°", fmt(get(values, "timing_deg"), 0, false)), DIM, false, true);
    tach.put(mid, 11, &Local::now().format("%-I:%M").to_string(), WHITE, true, true);
    tach.put(2, ROWS - 2, "x1000", DIM, false, false);
    tach.put(2, ROWS - 1, "r/min", DIM, false, false);

    // speedo info panel (where the cluster shows trip info)
    let ect = get(values, "ect_f").or_else(|| get(values, "coolant_f"));
    let ect_col = if ect.is_some_and(|e| e > 225.0) { RED } else { WHITE };
    speedo.put(mid, 6, &format!("Coolant {}°F", fmt(ect, 0, false)), ect_col, false, true);
    speedo.put(mid, 7, &format!("Intake {}°F", fmt(get(values, "iat1_f"), 0, false)), WHITE, false, true);
    speedo.put(mid, 9, &format!("Battery {}V", fmt(get(values, "module_v"), 1, false)), WHITE, false, true);
    let elapsed = (crate::util::unix_now() - meta.started).max(0.0) as i64;
    speedo.put(mid, 11, &format!("{}h{:02}m", elapsed / 3600, elapsed % 3600 / 60), DIM, false, true);
    speedo.put(GAUGE_W as i64 - 5, ROWS - 1, "mph", DIM, false, false);

    let (left, center, right) = (tach.lines(), center_panel(values, meta).lines(), speedo.lines());
    let mut rows = Vec::new();
    for i in 0..ROWS {
        let mut l = Line::default();
        l.push_str(" ", None, BG_EDGE, false);
        l.extend(&left[i]);
        l.extend(&center[i]);
        l.extend(&right[i]);
        l.push_str(" ", None, BG_EDGE, false);
        rows.push(l);
    }

    // bottom strip: intake temp | rec | engine runtime (odometer spot)
    let iat = get(values, "iat1_f").or_else(|| get(values, "iat_std_f"));
    let left_s = format!("  {}°F", fmt(iat, 0, false));
    let rec = if meta.logging { "● REC" } else { "" };
    let rt = match get(values, "runtime_s") {
        None => "--:--:--".to_string(),
        Some(r) => {
            let r = r as i64;
            format!("{:02}:{:02}:{:02}", r / 3600, r % 3600 / 60, r % 60)
        }
    };
    let right_s = format!("RUN {rt}  ");
    let gap = WIDTH.saturating_sub(left_s.chars().count() + right_s.chars().count());
    let mut strip = Line::default();
    strip.push_str(&left_s, Some(WHITE), BG_EDGE, true);
    strip.push_str(&center_str(rec, gap), Some(RED), BG_EDGE, true);
    strip.push_str(&right_s, Some(WHITE), BG_EDGE, false);
    rows.push(strip);
    let mut blank = Line::default();
    blank.push_str(&" ".repeat(WIDTH), None, BG_EDGE, false);
    rows.push(blank);
    rows
}

fn center_str(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n >= width {
        return s.to_string();
    }
    let left = (width - n) / 2;
    format!("{}{}{}", " ".repeat(left), s, " ".repeat(width - n - left))
}

fn short_name(k: &str) -> String {
    match k {
        "load_pct" => "Engine load",
        "abs_load_pct" => "Absolute load",
        "throttle_pct" => "Throttle",
        "pedal_pct" => "Pedal",
        "map_kpa" => "Manifold pressure",
        "baro_kpa" => "Barometric",
        "maf_gs" => "Mass air flow",
        "rail_psi" => "Fuel rail (DI)",
        "lambda_cmd" => "Lambda commanded",
        "o2_lambda" => "Lambda actual (O2)",
        "fuel_level_pct" => "Fuel level",
        "cat_temp_f" => "Catalyst temp",
        "iat_std_f" => "Intake air (std)",
        "iat2_f" => "Intake air #2 ?",
        "iat3_f" => "Intake air #3 ?",
        "knock_control" => "Knock control ?",
        other => return name_of(other),
    }
    .to_string()
}

/// A reading as the dashboards print it: `2,500`, `14.2`, `0.5`, `--`.
pub fn shown(v: Option<f64>) -> String {
    match v {
        None => "--".into(),
        Some(x) if x.abs() >= 100.0 => thousands_f(x, 0),
        Some(x) => {
            let s = format!("{x:.2}");
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        }
    }
}

fn fit(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        format!("{s}{}", " ".repeat(w - n))
    } else {
        let mut t: String = s.chars().take(w.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

/// readings already shown in the cluster itself
const IN_CLUSTER: &[&str] =
    &["rpm", "speed_mph", "boost_psi", "stft_pct", "ltft_pct", "timing_deg", "ect_f", "coolant_f", "iat1_f", "module_v", "runtime_s"];

/// The remaining readings, styled to match the cluster. '?' = unconfirmed on 11th gen.
fn render_readings(values: &Values) -> Vec<Line> {
    let items: Vec<(&String, Option<f64>)> =
        values.iter().filter(|(k, _)| !IN_CLUSTER.contains(&k.as_str())).map(|(k, v)| (k, *v)).collect();
    let half = items.len().div_ceil(2);
    let cell = |k: &str, v: Option<f64>| -> Line {
        let mut l = Line::default();
        l.push_str(&fit(&format!("  {}", short_name(k)), 24), Some(DIM), BG_EDGE, false);
        l.push_str(&format!("{:>8}", shown(v)), Some(WHITE), BG_EDGE, true);
        l.push_str(&fit(&format!(" {}", unit_of(k)), 11), Some(DIM), BG_EDGE, false);
        l
    };
    let empty = || {
        let mut l = Line::default();
        l.push_str(&" ".repeat(43), None, BG_EDGE, false);
        l
    };
    (0..half)
        .map(|i| {
            let mut l = cell(items[i].0, items[i].1);
            match items.get(i + half) {
                Some((k, v)) => l.extend(&cell(k, *v)),
                None => l.extend(&empty()),
            }
            l
        })
        .collect()
}

/// The whole terminal dash, one string per line.
pub fn render_dashboard(values: &Values, meta: &Meta, rate: f64, color: bool) -> Vec<String> {
    let mut lines = render_cluster(values, meta);
    lines.extend(render_readings(values));
    let mut spacer = Line::default();
    spacer.push_str(&" ".repeat(WIDTH), None, BG_EDGE, false);
    lines.push(spacer);
    let info = format!("  {rate:.1} updates/s  ·  ? = unconfirmed on 11th gen  ·  Ctrl+C to quit");
    let mut footer = Line::default();
    footer.push_str(&fit(&info, WIDTH), Some(DIM), BG_EDGE, false);
    lines.push(footer);
    lines.iter().map(|l| if color { l.ansi() } else { l.plain() }).collect()
}

/// The plain table (`0bidii dash --classic`, or a narrow terminal).
pub fn gauge_table(values: &Values, rate: f64, color: bool) -> Vec<String> {
    let mut out = vec![format!("Civic Si live  ·  {rate:.1} updates/s  ·  Ctrl+C to quit"), String::new()];
    out.push(format!("{:<44} {:>10}  {}", "Reading", "Value", "Unit"));
    for (k, v) in values {
        let s = shown(*v);
        let style = match (k.as_str(), v) {
            ("boost_psi", Some(x)) if *x > 0.0 => "\x1b[1;32m",
            ("ect_f" | "coolant_f", Some(x)) if *x > 225.0 => "\x1b[1;31m",
            _ => "",
        };
        let val = if color && !style.is_empty() { format!("{style}{s:>10}\x1b[0m") } else { format!("{s:>10}") };
        out.push(format!("{:<44} {val}  {}", name_of(k), unit_of(k)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_with_live_and_missing_data() {
        let meta = Meta { mock: true, started: crate::util::unix_now(), logging: true };
        let mut full = Values::new();
        for (k, v) in [("rpm", 9000.0), ("speed_mph", 200.0), ("boost_psi", 40.0), ("map_kpa", 190.0)] {
            full.insert(k.into(), Some(v));
        }
        for values in [Values::new(), full] {
            let lines = render_dashboard(&values, &meta, 5.0, false);
            let text = lines.join("\n");
            assert!(text.contains("mph") && text.contains("DEMO") && text.contains("REC"));
            assert!(lines.iter().all(|l| l.chars().count() == lines[0].chars().count()), "ragged lines");
            assert!(render_dashboard(&values, &meta, 5.0, true)[0].contains("\x1b[48;2;"));
        }
        assert_eq!(big("45").len(), 3);
        assert_eq!(shown(Some(2500.0)), "2,500");
        assert_eq!(shown(Some(14.20)), "14.2");
    }
}
