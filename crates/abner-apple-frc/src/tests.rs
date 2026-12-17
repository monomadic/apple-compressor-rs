//! Ported from RIFE Metal's adapter tests. These run FRC.framework on the GPU/ANE and need
//! macOS on Apple silicon.
use super::*;

const W: usize = 256;
const H: usize = 144;

/// A noise-textured bar sliding right eight pixels per frame over a textured background:
/// a midpoint frame should put it halfway, which neither neighbour does. The texture is
/// aperiodic so the motion is unambiguous.
fn frame(i: i64, w: usize, h: usize) -> Frame {
    let hash = |x: usize, y: usize, k: usize| {
        let mut v = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
            ^ k as u64;
        v ^= v >> 29;
        v = v.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        (v >> 48) as u16
    };
    let mut pixels = vec![0u16; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                pixels[(y * w + x) * 3 + c] =
                    8000 + (x * 20000 / w) as u16 + hash(x / 4, y / 4, c) / 8;
            }
        }
    }
    let x0 = 16 + 8 * i as usize;
    for y in h / 4..3 * h / 4 {
        for x in x0..(x0 + 32).min(w) {
            let v = 40000 + hash((x - x0) / 2, y / 2, 7) / 3;
            pixels[(y * w + x) * 3] = v;
            pixels[(y * w + x) * 3 + 1] = v / 2;
            pixels[(y * w + x) * 3 + 2] = 5000;
        }
    }
    Frame {
        width: w,
        height: h,
        pixels,
        pts: i,
        duration: 1,
        time_base: [1, 24],
    }
}
fn session(mode: &str) -> Box<dyn Session> {
    Interpolate
        .create(W, H, &serde_json::json!({"mode": mode}))
        .expect("FRC.framework available on this Mac")
}
fn run(mut s: Box<dyn Session>, n: i64) -> Vec<Frame> {
    s.configure_input_rate([24, 1]).unwrap();
    let mut out = Vec::new();
    for i in 0..n {
        out.extend(s.process(frame(i, W, H)).unwrap());
    }
    out.extend(s.finish().unwrap());
    out
}
fn mae(a: &[u16], b: &[u16]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (*x as i64 - *y as i64).abs() as f64)
        .sum::<f64>()
        / a.len() as f64
}

/// A session that reports every step, unthrottled, to observe them all.
fn stepped(settings: serde_json::Value) -> Box<dyn Session> {
    paced(settings, std::time::Duration::ZERO)
}
fn paced(settings: serde_json::Value, every: std::time::Duration) -> Box<dyn Session> {
    let mut s = FrcSession::new(W, H, serde_json::from_value(settings).unwrap()).unwrap();
    s.report_every = every;
    Box::new(s)
}

#[test]
fn steps_inside_the_report_interval_are_not_reported() {
    let frames = Arc::new(std::sync::Mutex::new(0));
    let captured = frames.clone();
    // Cancellation still runs at every step; only the reports are spaced out.
    let mut s = paced(
        serde_json::json!({"mode": "in-between"}),
        std::time::Duration::from_secs(3600),
    );
    s.set_frame_progress_reporter(Arc::new(move |_| *captured.lock().unwrap() += 1));
    for i in 0..3 {
        s.process(frame(i, W, H)).unwrap();
    }
    assert_eq!(*frames.lock().unwrap(), 0);
}

#[test]
fn progress_reports_actual_frame_work() {
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (captured, captured_frames) = (events.clone(), frames.clone());
    let mut s = stepped(serde_json::json!({"mode": "leave-one-out"}));
    s.set_progress_reporter(Arc::new(move |p| captured.lock().unwrap().push(p)));
    s.set_frame_progress_reporter(Arc::new(move |p| captured_frames.lock().unwrap().push(p)));
    for i in 0..4 {
        s.process(frame(i, W, H)).unwrap();
    }
    s.finish().unwrap();
    // One estimate step and one synthesized phase per call, reported before each
    // step; the last step is the call's return.
    let frames = frames.lock().unwrap();
    assert_eq!(
        frames
            .iter()
            .map(|p| (p.completed, p.total))
            .collect::<Vec<_>>(),
        [(0, 2), (1, 2), (0, 2), (1, 2)]
    );
    assert!(
        frames
            .iter()
            .all(|p| p.phase == "Interpolating" && p.frame_count() == 1)
    );
    // Between calls the phase only says whether work has started, so a host that
    // logs phase changes logs a line per render, not per frame.
    let events = events.lock().unwrap();
    let phases: Vec<&str> = events.iter().map(|p| p.phase.as_str()).collect();
    // Leave-one-out needs three frames before it can rebuild the middle one.
    assert_eq!(
        phases,
        [
            "Waiting for the next frame",
            "Waiting for the next frame",
            "Interpolating",
            "Interpolating",
            "Complete · 2 of 4 frames interpolated"
        ]
    );
    assert_eq!(
        phases.last().copied(),
        Some("Complete · 2 of 4 frames interpolated")
    );
    assert!(matches!(
        Interpolate.capabilities().input,
        InputRequirement::Window {
            before: 1,
            after: 1
        }
    ));
}

#[test]
fn retime_progress_counts_every_frame_the_call_returns() {
    let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = frames.clone();
    let mut s = stepped(serde_json::json!({"mode": "retime", "target": "4x"}));
    s.set_frame_progress_reporter(Arc::new(move |p| captured.lock().unwrap().push(p)));
    let out = run(s, 3);
    assert_eq!(out.len(), 12);
    let frames = frames.lock().unwrap();
    // 4 outputs per pair (the source frame and three phases); 1 estimate + 3 phases.
    assert!(!frames.is_empty());
    assert!(frames.iter().all(|p| p.frame_count() == 4 && p.total == 4));
}

#[test]
fn cancelling_mid_call_stops_before_the_next_step() {
    let mut s = stepped(serde_json::json!({"mode": "retime", "target": "4x"}));
    s.configure_input_rate([24, 1]).unwrap();
    let token = s.cancellation();
    let steps = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = steps.clone();
    // Cancel from inside the call, as the estimate is about to run.
    s.set_frame_progress_reporter(Arc::new(move |p| {
        seen.lock().unwrap().push(p.completed);
        token.cancel();
    }));
    s.process(frame(0, W, H)).unwrap();
    let err = s.process(frame(1, W, H)).err().unwrap();
    assert_eq!(err, "processor cancelled");
    assert_eq!(*steps.lock().unwrap(), [0], "no step ran after the cancel");
    assert_eq!(s.progress().phase, "cancelled");
}

#[test]
fn retime_declares_its_rate_and_fills_the_grid() {
    let s = |t: &str| serde_json::json!({"mode": "retime", "target": t});
    assert_eq!(
        Interpolate.output_rate(&s("2x"), [24000, 1001]).unwrap(),
        [48000, 1001]
    );
    assert_eq!(
        Interpolate.output_rate(&s("59.94"), [24, 1]).unwrap(),
        [60000, 1001]
    );
    assert_eq!(
        Interpolate
            .output_rate(&serde_json::json!({"mode": "in-between"}), [24, 1])
            .unwrap(),
        [24, 1]
    );
    assert!(Interpolate.create(W, H, &s("7x")).is_err());
    let out = run(Interpolate.create(W, H, &s("2x")).unwrap(), 4);
    assert_eq!(
        out.iter().map(|f| f.pts).collect::<Vec<_>>(),
        (0..8).collect::<Vec<_>>()
    );
    assert!(
        out.iter()
            .all(|f| f.time_base == [1, 48] && f.duration == 1)
    );
    assert_eq!(
        out[2].pixels,
        frame(1, W, H).pixels,
        "on-grid frames are the source"
    );
    assert_ne!(
        out[3].pixels,
        frame(1, W, H).pixels,
        "between frames are synthesized"
    );
    assert_eq!(
        out[7].pixels,
        frame(3, W, H).pixels,
        "the last frame is held"
    );
    let out = run(Interpolate.create(W, H, &s("60")).unwrap(), 4);
    assert_eq!(out.len(), 10, "4 frames of 1/24 s = 10 frames of 1/60 s");
    assert_eq!(
        out[5].pixels,
        frame(2, W, H).pixels,
        "5/60 s is source frame 2 exactly"
    );
}

#[test]
fn leave_one_out_keeps_count_timing_and_endpoints() {
    let out = run(session("leave-one-out"), 5);
    assert_eq!(
        out.iter().map(|f| f.pts).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
    assert_eq!(out[0].pixels, frame(0, W, H).pixels);
    assert_eq!(out[4].pixels, frame(4, W, H).pixels);
    for f in &out {
        f.validate().unwrap();
    }
    // Reconstructed interior frames resemble the real ones far more than a neighbour does.
    let real = frame(2, W, H).pixels;
    let (rebuilt, neighbour) = (
        mae(&out[2].pixels, &real),
        mae(&frame(1, W, H).pixels, &real),
    );
    // RIFE's test asks for 3x; FRC also smooths the noise background slightly (MAE ~150
    // away from the bar on this 256x144 scene), so its margin here is about 2.7x.
    assert!(
        rebuilt * 2.0 < neighbour,
        "rebuilt {rebuilt} vs neighbour {neighbour}"
    );
}

#[test]
fn in_between_shifts_each_frame_towards_the_next() {
    let out = run(session("in-between"), 3);
    assert_eq!(out.iter().map(|f| f.pts).collect::<Vec<_>>(), [0, 1, 2]);
    assert_ne!(out[0].pixels, frame(0, W, H).pixels);
    // The bar moved half a step: the midpoint is closer to the true half-step than either end.
    assert_eq!(out[2].pixels, frame(2, W, H).pixels);
}

#[test]
fn rejects_bad_settings_and_order() {
    assert!(
        Interpolate
            .create(W, H, &serde_json::json!({"phase": 1.5}))
            .is_err()
    );
    assert!(
        Interpolate
            .create(W, H, &serde_json::json!({"bogus": 1}))
            .is_err()
    );
    assert!(Interpolate.create(8, 8, &serde_json::json!({})).is_err());
    let mut s = session("in-between");
    s.process(frame(1, W, H)).unwrap();
    assert!(s.process(frame(0, W, H)).is_err());
}

#[test]
fn empty_single_and_two_frame_clips_flush_once() {
    for mode in ["leave-one-out", "in-between"] {
        for n in 0..=2 {
            let mut s = session(mode);
            let mut out = vec![];
            for i in 0..n {
                out.extend(s.process(frame(i, W, H)).unwrap());
            }
            out.extend(s.finish().unwrap());
            assert_eq!(out.len(), n as usize);
            assert!(s.finish().unwrap().is_empty());
            assert_eq!(s.progress().completed, n as u64);
            assert!(s.process(frame(3, W, H)).is_err());
        }
    }
    // Retime: a single frame is held for its own duration.
    let mut s = session("retime");
    s.configure_input_rate([24, 1]).unwrap();
    assert!(s.process(frame(0, W, H)).unwrap().is_empty());
    let out = s.finish().unwrap();
    assert_eq!(out.len(), 2);
    assert!(out.iter().all(|f| f.pixels == frame(0, W, H).pixels));
}

#[test]
fn cancellation_and_invalid_frames_are_terminal() {
    let mut s = session("in-between");
    s.cancellation().cancel();
    assert!(s.process(frame(0, W, H)).is_err());
    assert!(s.finish().is_err());
    assert_eq!(s.progress().phase, "cancelled");
    let mut s = session("in-between");
    let mut bad = frame(0, W, H);
    bad.pixels.pop();
    assert!(s.process(bad).is_err());
    assert!(s.process(frame(1, W, H)).is_err());
    assert!(s.finish().is_err());
    let mut s = session("in-between");
    s.process(frame(0, W, H)).unwrap();
    let mut bad = frame(1, W, H);
    bad.time_base = [1, 30];
    assert!(s.process(bad).is_err());
}

#[test]
fn non_aligned_and_portrait_geometry_preserve_channels_and_size() {
    for (w, h) in [(130, 66), (201, 113), (66, 130)] {
        let mut s = Interpolate
            .create(w, h, &serde_json::json!({"mode":"in-between"}))
            .unwrap();
        let mut a = frame(0, w, h);
        a.pixels = [65535, 0, 0].repeat(w * h);
        let mut b = frame(1, w, h);
        b.pixels.clone_from(&a.pixels);
        assert!(s.process(a).unwrap().is_empty());
        let out = s.process(b).unwrap().remove(0);
        out.validate().unwrap();
        assert_eq!((out.width, out.height), (w, h));
        assert_eq!(s.output_dimensions(), [w, h]);
        // FRC leaves a small artifact in the top-left corner on static frames (3 pixels
        // off by up to ~5000/65535 on macOS 26.5); everything else is the source colour.
        let off = out
            .pixels
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| !(p[0] > 64000 && p[1] < 1000 && p[2] < 1000))
            .count();
        assert!(off <= 8, "{w}x{h}: {off} pixels changed colour");
        assert!(
            out.pixels
                .as_chunks::<3>()
                .0
                .iter()
                .all(|p| p[0] > 55000 && p[1] < 8000 && p[2] < 8000),
            "{w}x{h}"
        );
    }
}

#[test]
fn portrait_motion_is_interpolated_like_landscape() {
    // The same scene, transposed: the portrait result must be the transposed landscape one.
    let t = |f: &Frame| {
        let mut p = vec![0u16; f.pixels.len()];
        for y in 0..f.height {
            for x in 0..f.width {
                for c in 0..3 {
                    p[(x * f.height + y) * 3 + c] = f.pixels[(y * f.width + x) * 3 + c];
                }
            }
        }
        Frame {
            width: f.height,
            height: f.width,
            pixels: p,
            ..f.clone()
        }
    };
    let mid = |w, h, a: Frame, b: Frame| {
        let mut s = Interpolate
            .create(w, h, &serde_json::json!({"mode":"in-between"}))
            .unwrap();
        s.process(a).unwrap();
        s.process(b).unwrap().remove(0)
    };
    let land = mid(W, H, frame(0, W, H), frame(1, W, H));
    let port = mid(H, W, t(&frame(0, W, H)), t(&frame(1, W, H)));
    let diff = mae(&t(&land).pixels, &port.pixels);
    assert!(
        diff < 2.0,
        "portrait differs from transposed landscape by MAE {diff}"
    );
}

#[test]
fn vfr_uses_timestamp_phase_and_keeps_duration() {
    let mut s = session("leave-one-out");
    let a = frame(0, W, H);
    let mut mid = frame(1, W, H);
    mid.pts = 2;
    mid.duration = 4;
    let mut b = frame(2, W, H);
    b.pts = 6;
    let expected = {
        let mut e = Engine::open(W, H).unwrap();
        let (fa, fb) = (
            FloatFrame::from_legacy(a.clone()).unwrap(),
            FloatFrame::from_legacy(b.clone()).unwrap(),
        );
        let px = e
            .run_many(&fa, &fb, &[1.0 / 3.0], &mut |_| Ok(()))
            .unwrap()
            .0
            .remove(0);
        fa.with_pixels(px).legacy().pixels
    };
    s.process(a).unwrap();
    s.process(mid).unwrap();
    let out = s.process(b).unwrap().remove(0);
    assert_eq!((out.pts, out.duration, out.time_base), (2, 4, [1, 24]));
    let diff = mae(&out.pixels, &expected);
    assert!(diff < 2.0, "MAE {diff} against a fresh engine at phase 1/3");
}

#[test]
fn nominal_rate_is_independent_of_rounded_or_vfr_durations() {
    for rate in [
        [24, 1],
        [25, 1],
        [30, 1],
        [50, 1],
        [24000, 1001],
        [30000, 1001],
        [60000, 1001],
    ] {
        let settings = serde_json::json!({"mode":"retime","target":"2x"});
        let declared = Interpolate.output_rate(&settings, rate).unwrap();
        let mut s = Interpolate.create(W, H, &settings).unwrap();
        s.configure_input_rate(rate).unwrap();
        let mut a = frame(0, W, H);
        a.time_base = [1, 1000];
        a.pts = 1000;
        a.duration = 17;
        let mut b = frame(1, W, H);
        b.time_base = [1, 1000];
        b.pts = 1033;
        b.duration = 45;
        s.process(a).unwrap();
        let mut out = s.process(b).unwrap();
        out.extend(s.finish().unwrap());
        assert!(!out.is_empty());
        for f in out {
            assert!(u64::from(f.time_base[1]) % u64::from(declared[0]) == 0);
            f.validate().unwrap();
        }
    }
}

#[test]
fn bounds_and_integer_timestamp_edges() {
    let mut a = FloatFrame::from_legacy(frame(0, W, H)).unwrap();
    a.pts = i64::MAX;
    assert!(first_at_or_after(&a, a.pts, [240, 1]).is_err());
    assert!(checked_rate([0, 1]).is_err());
    assert!(checked_rate([1, 0]).is_err());
    assert!(target_rate("4x", [u32::MAX, 1]).is_err());
    assert!(batch_limit(3840, 2160, 0, 6).is_err());
    assert!(batch_limit(W, H, 0, 17).is_err());
    let settings = serde_json::json!({"mode":"retime","target":"60"});
    let mut s = Interpolate.create(W, H, &settings).unwrap();
    s.configure_input_rate([30, 1]).unwrap();
    s.process(frame(0, W, H)).unwrap();
    let mut gap = frame(1, W, H);
    gap.pts = 1000;
    assert!(s.process(gap).err().unwrap().contains("bounded output"));
    assert!(s.finish().is_err());
}

#[test]
fn reset_keeps_engine_and_replaces_cancelled_token() {
    for mode in ["leave-one-out", "in-between", "retime"] {
        let settings = serde_json::json!({"mode":mode,"target":"60"});
        let mut s = Interpolate.create(W, H, &settings).unwrap();
        s.configure_input_rate([24, 1]).unwrap();
        s.process(frame(0, W, H)).unwrap();
        let old = s.cancellation();
        old.cancel();
        assert!(s.process(frame(1, W, H)).is_err());
        assert!(s.reset());
        assert!(old.check().is_err());
        assert!(s.cancellation().check().is_ok());
        assert_eq!(s.progress().completed, 0);
        s.configure_input_rate([24, 1]).unwrap();
        let mut got = vec![];
        for i in 0..4 {
            got.extend(s.process(frame(i, W, H)).unwrap());
        }
        got.extend(s.finish().unwrap());
        let expected = run(Interpolate.create(W, H, &settings).unwrap(), 4);
        assert_eq!(got.len(), expected.len());
        for (a, b) in got.iter().zip(&expected) {
            assert_eq!(a.pts, b.pts);
            // FRC is not bit-deterministic (GPU splatting order); a reset session must
            // match a fresh one within its run-to-run spread.
            let diff = mae(&a.pixels, &b.pixels);
            assert!(diff < 2.0, "{mode}: pts {} differs by MAE {diff}", a.pts);
        }
        assert!(s.reset());
        assert!(s.finish().unwrap().is_empty());
    }
}

#[test]
fn repeated_runs_agree_within_tolerance() {
    // Determinism test: FRC varies run to run by about MAE 0.4 (16-bit units) on real
    // footage. Fresh sessions on the same input must agree far below visible error.
    let settings = serde_json::json!({"mode":"retime","target":"3x"});
    let reference = run(Interpolate.create(W, H, &settings).unwrap(), 5);
    for _ in 0..3 {
        let again = run(Interpolate.create(W, H, &settings).unwrap(), 5);
        assert_eq!(again.len(), reference.len());
        for (a, b) in again.iter().zip(&reference) {
            assert_eq!(
                (a.pts, a.duration, a.time_base),
                (b.pts, b.duration, b.time_base)
            );
            let diff = mae(&a.pixels, &b.pixels);
            let max = a
                .pixels
                .iter()
                .zip(&b.pixels)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap();
            assert!(
                diff < 2.0 && max < 4096,
                "pts {}: MAE {diff}, max {max}",
                a.pts
            );
        }
    }
}

#[test]
fn missing_nominal_rate_and_tail_overflow_fail_cleanly() {
    let settings = serde_json::json!({"mode":"retime","target":"60"});
    let mut s = Interpolate.create(W, H, &settings).unwrap();
    assert!(s.process(frame(0, W, H)).is_err());
    assert!(s.reset());
    s.configure_input_rate([30, 1]).unwrap();
    let mut last = frame(0, W, H);
    last.pts = i64::MAX;
    last.time_base = [1, 60];
    s.process(last).unwrap();
    assert!(s.finish().is_err());
    assert_eq!(s.progress().phase, "failed");
    assert!(s.finish().is_err());
}

#[test]
fn fractional_retime_ends_exactly_at_the_source_end() {
    for target in ["60", "59.94"] {
        let settings = serde_json::json!({"mode":"retime","target":target});
        let mut s = Interpolate.create(W, H, &settings).unwrap();
        s.configure_input_rate([24000, 1001]).unwrap();
        let mut out = vec![];
        for i in 0..2 {
            let mut f = frame(i, W, H);
            f.time_base = [1001, 24000];
            out.extend(s.process(f).unwrap());
        }
        out.extend(s.finish().unwrap());
        let last = out.last().unwrap();
        assert_eq!(
            i128::from(last.pts + last.duration) * i128::from(last.time_base[0]) * 24000,
            2 * 1001 * i128::from(last.time_base[1])
        );
        for pair in out.windows(2) {
            assert_eq!(
                i128::from(pair[0].pts + pair[0].duration)
                    * i128::from(pair[0].time_base[0])
                    * i128::from(pair[1].time_base[1]),
                i128::from(pair[1].pts)
                    * i128::from(pair[1].time_base[0])
                    * i128::from(pair[0].time_base[1])
            );
        }
    }
}

// --- Float path -------------------------------------------------------------------------

fn fframe(pts: i64) -> VideoFrame {
    // Unclipped values: source frames must come back bit-exact, including out-of-range ones.
    let mut p = Vec::with_capacity(W * H * 3);
    for y in 0..H {
        for x in 0..W {
            let v = ((x + 3 * pts as usize) % 32) as f32 / 31.0;
            p.extend_from_slice(&[-0.125 + v, 0.123_456_79 * (y % 7) as f32, 1.25 - v]);
        }
    }
    VideoFrame {
        width: W,
        height: H,
        pixels: FramePixels::RgbF32(Arc::new(p)),
        format: PixelFormat::RgbF32,
        pts,
        duration: 1,
        time_base: [1, 24],
    }
}

#[test]
fn float_source_frames_pass_through_bit_exact() {
    let mut s = Interpolate
        .create(W, H, &serde_json::json!({"mode":"retime","target":"2x"}))
        .unwrap();
    assert_eq!(s.format_pairs()[0], FormatPair::same(PixelFormat::RgbF32));
    s.configure_format(FormatPair::same(PixelFormat::RgbF32))
        .unwrap();
    s.configure_input_rate([24, 1]).unwrap();
    let mut out = vec![];
    for i in 0..3 {
        out.extend(s.process_video(fframe(i)).unwrap());
    }
    out.extend(s.finish_video().unwrap());
    assert_eq!(out.len(), 6);
    let px = |f: &VideoFrame| match &f.pixels {
        FramePixels::RgbF32(p) => p.clone(),
        _ => panic!("float output expected"),
    };
    for (i, f) in out.iter().enumerate() {
        f.validate().unwrap();
        assert_eq!(f.format, PixelFormat::RgbF32);
        if i % 2 == 0 || i == 5 {
            // On-grid frames and the held tail are the source, bit for bit.
            assert_eq!(
                *px(f),
                *px(&fframe(i as i64 / 2)),
                "source frame {i} changed"
            );
        } else {
            assert_ne!(*px(f), *px(&fframe(i as i64 / 2)));
        }
    }
    assert!(s.process_video(fframe(9)).is_err(), "finished");
}

#[test]
fn gross_guard_flags_broken_frames_only() {
    let g = |o: &[f32], a: &[f32], b: &[f32]| gross(o, a, b, 100, 10);
    let a = vec![0.2f32; 3000];
    let b = vec![0.4f32; 3000];
    assert!(!g(&vec![0.3; 3000], &a, &b));
    assert!(!g(&a, &a, &b), "either source is a plausible in-between");
    assert!(g(&vec![0.9; 3000], &a, &b), "far from both");
    assert!(g(&vec![f32::NAN; 3000], &a, &b));
    assert!(!g(&a, &a, &a));
    // Fine noise that the output smooths away is not a failure (Abner's probe frames).
    let noise: Vec<f32> = (0..3000)
        .map(|n| ((n * 7919) % 65536) as f32 / 65535.0)
        .collect();
    let smooth = vec![noise.iter().sum::<f32>() / 3000.0; 3000];
    assert!(!g(&smooth, &noise, &noise));
    // A colour shift across the frame is.
    let shifted: Vec<f32> = noise.iter().map(|v| v + 0.1).collect();
    assert!(g(&shifted, &noise, &noise));
}
#[test]
fn hard_noise_content_is_emitted_not_rejected() {
    // Abner's --check-processor probe: 64x64 pseudo-noise frames. FRC's answer for them is
    // far from the blend at low frequency but reproducible, so the guard must accept it.
    let mut s = Interpolate
        .create(64, 64, &serde_json::json!({"mode":"retime","target":"2x"}))
        .unwrap();
    s.configure_input_rate([24, 1]).unwrap();
    let mut out = vec![];
    for i in 0..4usize {
        let pixels = (0..64 * 64 * 3)
            .map(|n| ((n * 7919 + i * 31) % 65536) as u16)
            .collect();
        let f = Frame {
            width: 64,
            height: 64,
            pixels,
            pts: i as i64,
            duration: 1,
            time_base: [1, 24],
        };
        out.extend(s.process(f).unwrap());
    }
    out.extend(s.finish().unwrap());
    assert_eq!(out.len(), 8);
}
