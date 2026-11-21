//! Labeled mel spectrogram rendered to an in-memory PNG, plus the
//! raw RGB frame and the axis geometry needed to read it back.

use crate::png;
use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;

/// Ticks per quarter note for [`XAxis::Bars`] `start_tick`: 960, the
/// project timeline resolution (4/4 → one bar = 3840 ticks).
pub const PPQ: u64 = 960;

/// How the spectrogram's bottom axis is labeled.
#[derive(Debug, Clone, Copy)]
pub enum XAxis {
    /// Wall-clock labels — `"0s"`, `"1s"`, … — with the step chosen
    /// so labels don't overlap.
    Seconds,
    /// Musical labels — `"1"`, `"2"`, … one per bar — with smaller
    /// beat tick marks. `bpm` is the clip tempo in beats per minute,
    /// `start_tick` the timeline position of the first sample (PPQ
    /// 960, so 4/4 bar 1 starts at tick 0 and bar 2 at 3840), and
    /// `beats_per_bar` the time-signature numerator (4 for 4/4;
    /// 0 is treated as 4). A non-positive or non-finite `bpm`, or an
    /// empty clip, yields only the start-bar label.
    Bars {
        /// Clip tempo, beats per minute.
        bpm: f64,
        /// Tick of the first sample (PPQ 960).
        start_tick: u64,
        /// Beats per bar, e.g. 4 for 4/4.
        beats_per_bar: u32,
    },
}

/// Image size and axis choice for [`spectrogram_png`].
#[derive(Debug, Clone, Copy)]
pub struct SpectrogramOpts {
    /// Image width in pixels, clamped to 64–1024.
    pub width: u32,
    /// Image height in pixels, clamped to 64–512.
    pub height: u32,
    /// Bottom axis labeling.
    pub x_axis: XAxis,
}

impl Default for SpectrogramOpts {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 512,
            x_axis: XAxis::Seconds,
        }
    }
}

/// Rectangle in pixels (origin top-left): `x`, `y`, `w`, `h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlotRect {
    /// Left edge of the data area.
    pub x: u32,
    /// Top edge of the data area.
    pub y: u32,
    /// Data area width.
    pub w: u32,
    /// Data area height.
    pub h: u32,
}

/// A rendered spectrogram: PNG bytes, the raw RGB frame it decodes
/// to, and where the data area and axis ticks landed.
#[derive(Debug, Clone)]
pub struct Spectrogram {
    /// PNG file bytes (8-bit RGB).
    pub png: Vec<u8>,
    /// Raw frame, `width * height * 3` bytes, row-major top-left.
    pub rgb: Vec<u8>,
    /// Image width (clamped request).
    pub width: u32,
    /// Image height (clamped request).
    pub height: u32,
    /// Data area inside the image; margins hold the axis labels.
    pub plot: PlotRect,
    /// Left axis ticks: `(Hz, image row)`. Rows decrease as Hz rises.
    pub y_ticks: Vec<(f32, u32)>,
    /// Bottom axis ticks: `(label, image column)`, column-ordered.
    pub x_ticks: Vec<(String, u32)>,
}

const MIN_W: u32 = 64;
const MAX_W: u32 = 1024;
const MIN_H: u32 = 64;
const MAX_H: u32 = 512;

/// Margins around the data area: room for "10k" + tick on the left
/// and a 5-px label row under the bottom ticks.
const MARGIN_L: u32 = 28;
const MARGIN_R: u32 = 2;
const MARGIN_T: u32 = 2;
const MARGIN_B: u32 = 14;

/// Flat near-black page background; the plot's own darkest colormap
/// stop is similar, so the panel reads as one dark surface.
const BG: [u8; 3] = [0x11, 0x11, 0x13];
/// Light gray for tick marks and label text.
const FG: [u8; 3] = [0xB0, 0xB0, 0xB0];

/// Mel range endpoints: 40 Hz up to the lower of 16 kHz / Nyquist.
const F_LO: f64 = 40.0;
const F_HI_CAP: f64 = 16_000.0;
/// Labeled y ticks, Hz (any ≥ the top frequency are skipped).
const Y_TICK_HZ: [f32; 8] = [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0];
/// Magnitude floor for the dB mapping, relative to the clip's max.
const SPEC_DB_FLOOR: f32 = -100.0;
/// Minimum pixel gap between x labels (and between bar labels).
const X_LABEL_GAP: u32 = 24;

/// 16-stop inferno-like colormap: near-black → purple → red →
/// orange → pale yellow. Linear interpolation between stops.
const LUT: [[u8; 3]; 16] = [
    [0x00, 0x00, 0x04],
    [0x0D, 0x08, 0x27],
    [0x1F, 0x0C, 0x48],
    [0x32, 0x0F, 0x69],
    [0x4E, 0x12, 0x7B],
    [0x68, 0x1C, 0x81],
    [0x83, 0x25, 0x7A],
    [0x9C, 0x2D, 0x6B],
    [0xB6, 0x36, 0x55],
    [0xCE, 0x46, 0x3F],
    [0xE1, 0x5F, 0x2D],
    [0xF0, 0x7D, 0x1D],
    [0xF8, 0x9F, 0x2A],
    [0xFB, 0xC5, 0x5D],
    [0xFD, 0xE7, 0x9B],
    [0xFC, 0xFF, 0xA4],
];

fn lut(v: f32) -> [u8; 3] {
    let p = v.clamp(0.0, 1.0) * 15.0;
    let i = (p as usize).min(14);
    let t = p - i as f32;
    let (a, b) = (LUT[i], LUT[i + 1]);
    [
        (f32::from(a[0]) + (f32::from(b[0]) - f32::from(a[0])) * t) as u8,
        (f32::from(a[1]) + (f32::from(b[1]) - f32::from(a[1])) * t) as u8,
        (f32::from(a[2]) + (f32::from(b[2]) - f32::from(a[2])) * t) as u8,
    ]
}

/// HTK mel scale: `to_mel(f Hz) = 2595·log10(1 + f/700)`.
fn to_mel(f: f64) -> f64 {
    2595.0 * (1.0 + f / 700.0).log10()
}
fn to_hz(m: f64) -> f64 {
    700.0 * (10f64.powf(m / 2595.0) - 1.0)
}

// --- tiny 3×5 bitmap font -----------------------------------------
// Each glyph is 5 rows; the low 3 bits are pixels, bit 2 = leftmost.

fn glyph(c: u8) -> [u8; 5] {
    match c {
        b'0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        b'1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        b'2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        b'3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        b'4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        b'5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        b'6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        b'7' => [0b111, 0b001, 0b001, 0b010, 0b010],
        b'8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        b'9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        b'k' => [0b101, 0b101, 0b110, 0b101, 0b101],
        b'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        b'z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        b's' => [0b011, 0b100, 0b110, 0b001, 0b110],
        b'.' => [0b000, 0b000, 0b000, 0b000, 0b010],
        b':' => [0b000, 0b010, 0b000, 0b010, 0b000],
        b'-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        _ => [0b000; 5],
    }
}

/// Width of `s` drawn with [`draw_text`], in pixels.
fn text_width(s: &str) -> i32 {
    if s.is_empty() {
        0
    } else {
        s.len() as i32 * 4 - 1
    }
}

fn set_px(img: &mut [u8], w: u32, h: u32, x: i32, y: i32, c: [u8; 3]) {
    if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
        let i = ((y as u32 * w + x as u32) * 3) as usize;
        img[i..i + 3].copy_from_slice(&c);
    }
}

/// Draw `s` at (`x`, `y` = top row). Glyphs are 3×5, advance 4 px.
/// Unknown characters render as blanks; clipping is per-pixel.
fn draw_text(img: &mut [u8], w: u32, h: u32, x: i32, y: i32, s: &str, c: [u8; 3]) {
    let mut gx = x;
    for &b in s.as_bytes() {
        for (ry, &bits) in glyph(b).iter().enumerate() {
            for cx in 0..3 {
                if bits >> (2 - cx) & 1 == 1 {
                    set_px(img, w, h, gx + cx, y + ry as i32, c);
                }
            }
        }
        gx += 4;
    }
}

/// Append a labeled bottom-axis tick at `col` (with its 3-px tick
/// mark) unless a tick already sits at that column. Returns true when
/// the tick was added — the caller then draws the label text.
fn push_x_tick(
    img: &mut [u8],
    w: u32,
    h: u32,
    plot: PlotRect,
    ticks: &mut Vec<(String, u32)>,
    label: String,
    col: u32,
) -> bool {
    if ticks.last().is_some_and(|(_, c)| col <= *c) {
        return false;
    }
    for y in plot.y + plot.h..plot.y + plot.h + 3 {
        set_px(img, w, h, col as i32, y as i32, FG);
    }
    ticks.push((label, col));
    true
}

/// Center `label` under bottom-axis column `col`, clamped into the
/// image. 1-2 px minor tick below the plot.
fn draw_x_label(img: &mut [u8], w: u32, h: u32, plot: PlotRect, label: &str, col: u32) {
    let tw = text_width(label);
    let hi = (w as i32 - tw - 1).max(1);
    let tx = (col as i32 - tw / 2).clamp(1, hi);
    draw_text(img, w, h, tx, (plot.y + plot.h + 5) as i32, label, FG);
}

fn minor_tick(img: &mut [u8], w: u32, h: u32, plot: PlotRect, col: u32, len: u32) {
    for y in plot.y + plot.h..plot.y + plot.h + len {
        set_px(img, w, h, col as i32, y as i32, FG);
    }
}

/// Render a mel spectrogram of mono `samples` at `sample_rate` Hz.
///
/// Every output column is one Hann-windowed FFT (window ≈ 4096 at
/// 48 kHz, scaled with the rate) centered on that column's time, so
/// frames exactly cover the data area. Rows are mel-spaced from
/// 40 Hz to `min(16 kHz, Nyquist)`, lowest frequency at the bottom.
/// Each cell holds the magnitude interpolated at the row's center
/// frequency, dB-scaled against the clip's loudest cell with a
/// −100 dB floor and mapped through a fixed inferno-like colormap
/// (near-black = quiet, pale yellow = loudest).
///
/// `opts.width`/`opts.height` are clamped to 64–1024 / 64–512.
/// Empty, sub-window, all-non-finite or zero-rate input still
/// returns a valid PNG of the requested size with axes and a dark
/// plot — never a panic. Non-finite samples count as 0.
///
/// The result carries the geometry a caller needs to interpret the
/// image: [`Spectrogram::plot`] (data area) and the tick
/// `(Hz, row)` / `(label, col)` lists actually drawn.
///
/// Example: `spectrogram_png(&x, 48000, &SpectrogramOpts::default())`
/// → 1024×512 PNG, seconds axis, ticks at 50 Hz–10 kHz.
pub fn spectrogram_png(samples: &[f32], sample_rate: u32, opts: &SpectrogramOpts) -> Spectrogram {
    let width = opts.width.clamp(MIN_W, MAX_W);
    let height = opts.height.clamp(MIN_H, MAX_H);
    let plot = PlotRect {
        x: MARGIN_L,
        y: MARGIN_T,
        w: width - MARGIN_L - MARGIN_R,
        h: height - MARGIN_T - MARGIN_B,
    };
    let (w, h) = (width as usize, height as usize);
    let mut img = vec![0u8; w * h * 3];
    for px in img.chunks_exact_mut(3) {
        px.copy_from_slice(&BG);
    }

    // Mel row mapping: plot row r (0 = bottom) ↔ mel [mlo + r·dm, …).
    let nyq = f64::from(sample_rate) / 2.0;
    let f_hi = F_HI_CAP.min(nyq).max(F_LO * 2.0);
    let mlo = to_mel(F_LO);
    let mhi = to_mel(f_hi);
    let rows = plot.h as usize;
    let cols = plot.w as usize;
    let dm = (mhi - mlo).max(1.0) / rows as f64;
    let row_of_hz = |f: f64| -> f64 { (to_mel(f) - mlo) / dm };

    // STFT grid, column-major: grid[c * rows + r].
    let mut grid = vec![0f32; cols * rows];
    let mut max_mag = 0f32;
    let win = (sample_rate as usize * 4096 / 48000)
        .max(512)
        .next_power_of_two()
        .min(8192);
    if sample_rate > 0 && samples.len() >= win {
        let len = samples.len();
        let fft = FftPlanner::new().plan_fft_forward(win);
        let hann: Vec<f32> = (0..win)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (win - 1) as f32).cos())
            .collect();
        let binw = f64::from(sample_rate) / win as f64;
        let nbins = win / 2 + 1;
        // Row center → fractional FFT bin for magnitude interpolation.
        let row_bin: Vec<(usize, f32)> = (0..rows)
            .map(|r| {
                let fc = to_hz(mlo + (r as f64 + 0.5) * dm);
                let jb = (fc / binw).clamp(0.0, (nbins - 1) as f64 - 1e-6);
                (jb.floor() as usize, (jb - jb.floor()) as f32)
            })
            .collect();
        let mut buf = vec![Complex32::ZERO; win];
        let mut mags = vec![0f32; nbins];
        for (c, col) in grid.chunks_exact_mut(rows).enumerate() {
            let center = if len > 1 && cols > 1 {
                c * (len - 1) / (cols - 1)
            } else {
                0
            };
            let start = center as i64 - (win / 2) as i64;
            for (i, b) in buf.iter_mut().enumerate() {
                let idx = start + i as i64;
                let v = if idx >= 0 && (idx as usize) < len {
                    let s = samples[idx as usize];
                    if s.is_finite() {
                        s
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                *b = Complex32::new(v * hann[i], 0.0);
            }
            fft.process(&mut buf);
            for (m, z) in mags.iter_mut().zip(buf.iter().take(nbins)) {
                *m = z.norm();
            }
            for (r, &(j, t)) in row_bin.iter().enumerate() {
                let m = mags[j] + (mags[j + 1] - mags[j]) * t;
                col[r] = m;
                if m > max_mag {
                    max_mag = m;
                }
            }
        }
    }

    // dB-normalize to the clip's loudest cell and colorize.
    let db_max = 20.0 * max_mag.max(1e-20).log10();
    let span = (db_max - SPEC_DB_FLOOR).max(0.0);
    if span > 0.0 {
        for (c, col) in grid.chunks_exact_mut(rows).enumerate() {
            for (r, &m) in col.iter().enumerate() {
                let db = (20.0 * m.max(1e-20).log10()).max(SPEC_DB_FLOOR);
                let v = ((db - SPEC_DB_FLOOR) / span).clamp(0.0, 1.0);
                let x = plot.x as usize + c;
                let y = plot.y as usize + rows - 1 - r;
                let i = (y * w + x) * 3;
                img[i..i + 3].copy_from_slice(&lut(v));
            }
        }
    }

    // --- axes -------------------------------------------------------
    // Left: tick mark + right-aligned label at each Hz in Y_TICK_HZ
    // below the top frequency, rows strictly decreasing with pitch.
    let mut y_ticks: Vec<(f32, u32)> = Vec::new();
    let mut last_label_row = i64::MAX;
    for &f in &Y_TICK_HZ {
        if f64::from(f) >= f_hi {
            continue;
        }
        let rr = (f64::from(plot.y) + (rows - 1) as f64 - row_of_hz(f64::from(f))).round() as i64;
        let rr = rr.clamp(i64::from(plot.y), i64::from(plot.y + plot.h - 1)) as u32;
        // At minimum height two labels can collide on one row; keep
        // the lower one so rows stay strictly decreasing.
        if y_ticks.last().is_some_and(|(_, pr)| rr >= *pr) {
            continue;
        }
        y_ticks.push((f, rr));
        for x in plot.x - 4..plot.x {
            set_px(&mut img, width, height, x as i32, rr as i32, FG);
        }
        // Skip the text when it would collide with the label below.
        if last_label_row - i64::from(rr) >= 7 {
            let label = if f >= 1000.0 {
                format!("{}k", f as u32 / 1000)
            } else {
                format!("{}", f as u32)
            };
            let tx = plot.x as i32 - 6 - text_width(&label);
            draw_text(&mut img, width, height, tx, rr as i32 - 2, &label, FG);
            last_label_row = i64::from(rr);
        }
    }

    // Bottom axis.
    let duration = if sample_rate > 0 {
        samples.len() as f64 / f64::from(sample_rate)
    } else {
        0.0
    };
    let col_of_t = |t: f64| -> u32 {
        if duration > 0.0 && plot.w > 1 {
            (f64::from(plot.x) + t / duration * f64::from(plot.w - 1))
                .round()
                .clamp(f64::from(plot.x), f64::from(plot.x + plot.w - 1)) as u32
        } else {
            plot.x
        }
    };
    let mut x_ticks: Vec<(String, u32)> = Vec::new();
    match opts.x_axis {
        XAxis::Bars {
            bpm,
            start_tick,
            beats_per_bar,
        } => {
            let tpb = PPQ * u64::from(beats_per_bar.max(1));
            let bar0 = start_tick / tpb + 1;
            let label = bar0.to_string();
            if push_x_tick(
                &mut img,
                width,
                height,
                plot,
                &mut x_ticks,
                label.clone(),
                plot.x,
            ) {
                draw_x_label(&mut img, width, height, plot, &label, plot.x);
            }
            if bpm.is_finite() && bpm > 0.0 && duration > 0.0 {
                let tps = bpm / 60.0 * PPQ as f64;
                // Labels ≥ ~24 px apart; bars in between get a minor
                // tick, and beat boundaries a 1-px tick when they're
                // far enough apart to see.
                let bar_px = tpb as f64 / tps / duration * f64::from(plot.w - 1);
                let stride = (f64::from(X_LABEL_GAP) / bar_px).ceil().max(1.0) as u64;
                let beat_px = PPQ as f64 / tps / duration * f64::from(plot.w - 1);
                let mut i = 0u64;
                let mut k = start_tick / tpb + 1; // first bar boundary > start_tick
                loop {
                    let t = (k * tpb - start_tick) as f64 / tps;
                    if t > duration + 1e-9 {
                        break;
                    }
                    let col = col_of_t(t);
                    if i.is_multiple_of(stride) {
                        let n = (k + 1).to_string();
                        if push_x_tick(&mut img, width, height, plot, &mut x_ticks, n.clone(), col)
                        {
                            draw_x_label(&mut img, width, height, plot, &n, col);
                        }
                    } else {
                        minor_tick(&mut img, width, height, plot, col, 2);
                    }
                    if beat_px >= 6.0 {
                        let mut j = 1u64;
                        while j * PPQ < tpb {
                            let tb = (k * tpb + j * PPQ - start_tick) as f64 / tps;
                            if tb > duration + 1e-9 {
                                break;
                            }
                            minor_tick(&mut img, width, height, plot, col_of_t(tb), 1);
                            j += 1;
                        }
                    }
                    k += 1;
                    i += 1;
                }
            }
        }
        XAxis::Seconds => {
            // "0s" then the coarsest nice step that keeps ≥ ~24 px
            // between labels.
            let steps = [
                0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0,
                3600.0,
            ];
            let max_labels = f64::from(plot.w / X_LABEL_GAP).max(1.0);
            let step = steps
                .iter()
                .copied()
                .find(|&s| duration / s <= max_labels)
                .unwrap_or_else(|| (duration / max_labels).ceil().max(1.0));
            let mut t = 0.0;
            while t <= duration + 1e-9 {
                let label = if (t - t.round()).abs() < 1e-6 {
                    format!("{}s", t.round() as u64)
                } else {
                    format!("{t:.1}s")
                };
                let col = col_of_t(t);
                if push_x_tick(
                    &mut img,
                    width,
                    height,
                    plot,
                    &mut x_ticks,
                    label.clone(),
                    col,
                ) {
                    draw_x_label(&mut img, width, height, plot, &label, col);
                }
                t += step;
            }
        }
    }

    let png = png::encode_rgb(width, height, &img);
    Spectrogram {
        png,
        rgb: img,
        width,
        height,
        plot,
        y_ticks,
        x_ticks,
    }
}
