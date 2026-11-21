//! Spectrogram truth tests: the PNG is well-formed, the axes land
//! where the metadata says, and a known sine lights up the row its
//! frequency maps to.

use rdaw_analysis::{spectrogram_png, Spectrogram, SpectrogramOpts, XAxis, PPQ};

const RATE: u32 = 48_000;

/// `secs` of a `freq` Hz sine at `amp` (linear, 1.0 = 0 dBFS).
fn sine(freq: f64, amp: f64, secs: f64, rate: u32) -> Vec<f32> {
    (0..(secs * f64::from(rate)) as usize)
        .map(|i| {
            (amp * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin()) as f32
        })
        .collect()
}

/// PNG signature + IHDR width/height read back from the bytes.
fn ihdr_size(png: &[u8]) -> (u32, u32) {
    assert!(png.len() >= 33, "PNG too short to contain signature + IHDR");
    assert_eq!(
        &png[..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "bad PNG signature"
    );
    assert_eq!(&png[12..16], b"IHDR", "first chunk is not IHDR");
    let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert_eq!(&png[24..29], &[8, 2, 0, 0, 0], "not 8-bit RGB");
    (w, h)
}

fn opts_800x400() -> SpectrogramOpts {
    SpectrogramOpts {
        width: 800,
        height: 400,
        x_axis: XAxis::Seconds,
    }
}

/// Mean luminance of image `row` over the plot's columns.
fn row_luminance(s: &Spectrogram, row: u32) -> f64 {
    let mut sum = 0f64;
    for x in s.plot.x..s.plot.x + s.plot.w {
        let i = ((row * s.width + x) * 3) as usize;
        sum += f64::from(s.rgb[i]) + f64::from(s.rgb[i + 1]) + f64::from(s.rgb[i + 2]);
    }
    sum / f64::from(s.plot.w)
}

#[test]
fn spectrogram_png_has_requested_size() {
    let x = sine(1000.0, 0.5, 2.0, RATE);
    let s = spectrogram_png(&x, RATE, &opts_800x400());
    assert_eq!((s.width, s.height), (800, 400));
    assert_eq!(ihdr_size(&s.png), (800, 400));
    assert_eq!(s.rgb.len(), (s.width * s.height * 3) as usize);
    // The plot rect sits inside the image.
    assert!(s.plot.x + s.plot.w <= s.width && s.plot.y + s.plot.h <= s.height);

    let d = spectrogram_png(&x, RATE, &SpectrogramOpts::default());
    assert!(
        d.width <= 1024 && d.height <= 512,
        "{}x{}",
        d.width,
        d.height
    );
    assert_eq!(ihdr_size(&d.png), (d.width, d.height));

    // Out-of-range requests clamp to 64..=1024 / 64..=512.
    let c = spectrogram_png(
        &x,
        RATE,
        &SpectrogramOpts {
            width: 1,
            height: 9999,
            x_axis: XAxis::Seconds,
        },
    );
    assert_eq!((c.width, c.height), (64, 512));
    assert_eq!(ihdr_size(&c.png), (64, 512));
}

#[test]
fn spectrogram_axes_are_drawn() {
    let x = sine(1000.0, 0.5, 2.0, RATE);
    let s = spectrogram_png(&x, RATE, &opts_800x400());

    // 48 kHz → 16 kHz top: all eight labeled ticks present.
    let hz: Vec<f32> = s.y_ticks.iter().map(|t| t.0).collect();
    assert_eq!(
        hz,
        [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0]
    );
    // Higher Hz → smaller row (strictly), matching the mel mapping.
    for w in s.y_ticks.windows(2) {
        assert!(w[0].1 > w[1].1, "tick rows not decreasing: {:?}", s.y_ticks);
    }
    for &(_, row) in &s.y_ticks {
        assert!(row >= s.plot.y && row < s.plot.y + s.plot.h);
    }
    // Each tick row carries light (tick mark / label) pixels in the
    // left margin.
    for &(f, row) in &s.y_ticks {
        let mut light = false;
        for x in 0..s.plot.x {
            let i = ((row * s.width + x) * 3) as usize;
            let lum = u32::from(s.rgb[i]) + u32::from(s.rgb[i + 1]) + u32::from(s.rgb[i + 2]);
            if lum > 3 * 120 {
                light = true;
            }
        }
        assert!(light, "no light pixels at {f} Hz tick row {row}");
    }

    // Seconds axis: non-empty, increasing, starts at "0s" on the
    // plot's left edge.
    assert!(!s.x_ticks.is_empty());
    assert_eq!(s.x_ticks[0], ("0s".to_string(), s.plot.x));
    for w in s.x_ticks.windows(2) {
        assert!(w[1].1 > w[0].1, "x tick cols not increasing");
        assert!(w[0].0.ends_with('s'), "bad seconds label {:?}", w[0].0);
    }

    // Bars axis at 120 BPM, clip starting on bar 3 (tick 2·3840):
    // labels are bar numbers, first = the bar of start_tick.
    let bars = spectrogram_png(
        &x,
        RATE,
        &SpectrogramOpts {
            width: 800,
            height: 400,
            x_axis: XAxis::Bars {
                bpm: 120.0,
                start_tick: 2 * 4 * PPQ,
                beats_per_bar: 4,
            },
        },
    );
    assert!(!bars.x_ticks.is_empty());
    assert_eq!(bars.x_ticks[0].0, "3", "first bar label");
    assert_eq!(bars.x_ticks[0].1, bars.plot.x);
    for w in bars.x_ticks.windows(2) {
        assert!(w[1].1 > w[0].1, "bar cols not increasing");
    }
    // At 120 BPM a 2 s clip spans exactly one bar boundary → "4".
    assert!(
        bars.x_ticks.iter().any(|(l, _)| l == "4"),
        "next bar label missing: {:?}",
        bars.x_ticks
    );
}

#[test]
fn spectrogram_bright_band_at_sine() {
    for &freq in &[1000.0f64, 200.0] {
        let x = sine(freq, 0.5, 2.0, RATE);
        let s = spectrogram_png(&x, RATE, &opts_800x400());
        let tick_row = s
            .y_ticks
            .iter()
            .find(|t| t.0 == freq as f32)
            .unwrap_or_else(|| panic!("no y tick at {freq} Hz"))
            .1;
        let mut best_row = s.plot.y;
        let mut best_lum = 0f64;
        for row in s.plot.y..s.plot.y + s.plot.h {
            let lum = row_luminance(&s, row);
            if lum > best_lum {
                best_lum = lum;
                best_row = row;
            }
        }
        assert!(
            best_row.abs_diff(tick_row) <= 3,
            "{freq} Hz: brightest row {best_row} vs tick row {tick_row}"
        );
    }
}

#[test]
fn spectrogram_silence_and_nan_are_total() {
    let empty: Vec<f32> = Vec::new();
    let tiny = vec![0.0f32; 10];
    let nan = vec![f32::NAN; 1_000];
    let weird = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5, -0.5];
    for x in [
        empty.as_slice(),
        tiny.as_slice(),
        nan.as_slice(),
        weird.as_slice(),
    ] {
        for &rate in &[RATE, 0] {
            let s = spectrogram_png(x, rate, &opts_800x400());
            assert_eq!(ihdr_size(&s.png), (800, 400));
            assert_eq!(s.rgb.len(), 800 * 400 * 3);
            assert!(!s.x_ticks.is_empty());
            let b = spectrogram_png(
                x,
                rate,
                &SpectrogramOpts {
                    width: 800,
                    height: 400,
                    x_axis: XAxis::Bars {
                        bpm: f64::NAN,
                        start_tick: 7 * PPQ,
                        beats_per_bar: 3,
                    },
                },
            );
            assert_eq!(ihdr_size(&b.png), (800, 400));
            // 3/4 → tpb = 2880; tick 7·960 = 6720 → floor(6720/2880)+1 = bar 3.
            assert_eq!(b.x_ticks[0].0, "3");
        }
    }
}
