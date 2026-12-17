//! Abner processor `apple.frc`: frame interpolation with Apple's FRC, the engine behind
//! Compressor's "Best (Machine Learning)" retiming, through the FRC.framework that ships
//! with macOS (see the `frc` crate). Nothing proprietary is bundled.
//!
//! The scheduling is forked from Abner's RIFE Metal adapter; only the inference differs.
//!
//! - `retime`: a real frame-rate conversion (2x/3x/4x, or a fixed target such as 60 fps).
//!   The rate is declared through `Factory::output_rate` and frames are emitted on that
//!   grid, counted in a 1/rate time base. Output frames that land on a source frame are the
//!   source frame, untouched (bit-exact).
//! - `leave-one-out`: each interior frame is replaced by the frame FRC synthesizes from its
//!   two neighbours, so the difference view shows the interpolation error.
//! - `in-between`: each frame is replaced by the frame `phase` of the way to the next one.
//!
//! Flow is estimated once per source pair and every phase needed between that pair is
//! synthesized from it in one call. FRC's synthesizer keeps temporal state between pairs;
//! `reset` starts a new history.
use abner_processor_api::{
    Cancellation, Capabilities, Category, Descriptor, Factory, FormatPair, Frame, FramePixels,
    FrameProgress, FrameProgressReporter, InputRequirement, PixelFormat, Preset, Progress,
    ProgressReporter, Rate, Result, Role, Session, VideoFrame,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub fn factories() -> Vec<Box<dyn Factory>> {
    vec![Box::new(Interpolate)]
}

/// The one phase name of steady work, in frame reports and between calls alike,
/// so a host that logs phase changes logs one line per render, not per frame.
const WORKING: &str = "Interpolating";
/// Frame progress is reported at most this often. Cancellation is checked at every
/// step regardless; a call shorter than this reports nothing, so a fast clip does not
/// fill a line-per-change log with steps nobody could read.
const REPORT_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

// ---------------------------------------------------------------------------------------
// Frames

/// Packed RGB f32 frame; the legacy RGB16 path converts at the boundary.
#[derive(Clone)]
struct FloatFrame {
    width: usize,
    height: usize,
    pixels: Arc<Vec<f32>>,
    pts: i64,
    duration: i64,
    time_base: [u32; 2],
}
impl FloatFrame {
    fn video(self) -> VideoFrame {
        VideoFrame {
            width: self.width,
            height: self.height,
            pixels: FramePixels::RgbF32(self.pixels),
            format: PixelFormat::RgbF32,
            pts: self.pts,
            duration: self.duration,
            time_base: self.time_base,
        }
    }
    fn from_video(f: VideoFrame) -> Result<Self> {
        f.validate()?;
        let FramePixels::RgbF32(pixels) = f.pixels else {
            return Err("apple.frc negotiated RGB float32; the host sent another layout".into());
        };
        Ok(Self {
            width: f.width,
            height: f.height,
            pixels,
            pts: f.pts,
            duration: f.duration,
            time_base: f.time_base,
        })
    }
    fn from_legacy(f: Frame) -> Result<Self> {
        f.validate()?;
        Ok(Self {
            width: f.width,
            height: f.height,
            pixels: Arc::new(f.pixels.par_iter().map(|&v| v as f32 / 65535.0).collect()),
            pts: f.pts,
            duration: f.duration,
            time_base: f.time_base,
        })
    }
    /// Exact for frames that came in through `from_legacy` (u16 → f32 → u16 round-trips).
    fn legacy(self) -> Frame {
        Frame {
            width: self.width,
            height: self.height,
            pixels: self
                .pixels
                .par_iter()
                .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round_ties_even() as u16)
                .collect(),
            pts: self.pts,
            duration: self.duration,
            time_base: self.time_base,
        }
    }
    fn with_pixels(&self, pixels: Arc<Vec<f32>>) -> Self {
        Self {
            pixels,
            ..self.clone()
        }
    }
}

// ---------------------------------------------------------------------------------------
// Settings and rates (as RIFE Metal)

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    LeaveOneOut,
    InBetween,
    Retime,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    mode: Mode,
    phase: f32,
    /// Retime only: `2x`/`3x`/`4x` multiply the source rate, a number is a fixed rate
    /// (`59.94` and `29.97` are the NTSC rationals).
    target: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Retime,
            phase: 0.5,
            target: "2x".into(),
        }
    }
}
/// (value, title, description) for each retime target, in cycling order.
const TARGETS: [(&str, &str, &str); 11] = [
    (
        "2x",
        "2x frame rate",
        "Doubles the source rate: one new frame between each pair.",
    ),
    (
        "3x",
        "3x frame rate",
        "Two new frames between each pair, at thirds.",
    ),
    (
        "4x",
        "4x frame rate",
        "Three new frames between each pair, at quarters.",
    ),
    (
        "24",
        "24 fps",
        "Fixed 24 fps. From 23.976 this is a speed-neutral re-grid, every frame re-synthesized.",
    ),
    ("25", "25 fps", "Fixed 25 fps (PAL)."),
    ("29.97", "29.97 fps", "Fixed 30000/1001 fps (NTSC)."),
    ("30", "30 fps", "Fixed 30 fps."),
    ("50", "50 fps", "Fixed 50 fps."),
    (
        "59.94",
        "59.94 fps",
        "Fixed 60000/1001 fps (NTSC). From 23.976 that is 2.5x: phases cycle 0, .4, .8, .2, .6.",
    ),
    (
        "60",
        "60 fps",
        "Fixed 60 fps. From 24 that is 2.5x: phases cycle 0, .4, .8, .2, .6.",
    ),
    ("120", "120 fps", "Fixed 120 fps."),
];
fn target_rate(target: &str, input: Rate) -> Result<Rate> {
    let input = checked_rate(input)?;
    let times = |k: u32| {
        input[0]
            .checked_mul(k)
            .map(|n| [n, input[1]])
            .ok_or("rate overflow".to_string())
    };
    checked_rate(match target {
        "2x" => times(2),
        "3x" => times(3),
        "4x" => times(4),
        "29.97" => Ok([30000, 1001]),
        "59.94" => Ok([60000, 1001]),
        "24" | "25" | "30" | "50" | "60" | "120" => Ok([target.parse().unwrap(), 1]),
        _ => Err(format!("unknown retime target {target:?}")),
    }?)
}
// Exact integer scheduling; floating point is used only for the model's phase.
fn first_at_or_after(f: &FloatFrame, pts: i64, rate: Rate) -> Result<i64> {
    let n = i128::from(pts) * i128::from(f.time_base[0]) * i128::from(rate[0]);
    let d = i128::from(f.time_base[1]) * i128::from(rate[1]);
    if d == 0 {
        return Err("invalid output rate".into());
    }
    i64::try_from(n.div_euclid(d) + i128::from(n.rem_euclid(d) != 0))
        .map_err(|_| "output timestamp overflow".into())
}
fn checked_rate(rate: Rate) -> Result<Rate> {
    if rate.contains(&0) || u64::from(rate[0]) > 240 * u64::from(rate[1]) {
        return Err("rate must be positive and at most 240 fps".into());
    }
    let g = gcd(rate[0], rate[1]);
    Ok([rate[0] / g, rate[1] / g])
}
fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}
fn batch_limit(w: usize, h: usize, from: i64, to: i64) -> Result<()> {
    let count = to.checked_sub(from).ok_or("output interval overflow")?;
    let bytes = (w as u128) * (h as u128) * 12;
    // Bound both phase count and returned pixel allocations before doing GPU work.
    if !(0..=16).contains(&count) || (count as u128) * bytes > 512 * 1024 * 1024 {
        return Err(
            "timestamp gap exceeds bounded output batch (16 frames / 512 MiB); split the segment"
                .into(),
        );
    }
    Ok(())
}

/// Keep the source end exact when it falls partway through the final output cell.
fn clip_tail(frame: &mut FloatFrame, source: &FloatFrame) -> Result<()> {
    let end = source
        .pts
        .checked_add(source.duration)
        .ok_or("source end overflow")?;
    let end_cross =
        i128::from(end) * i128::from(source.time_base[0]) * i128::from(frame.time_base[1]);
    let frame_end = frame
        .pts
        .checked_add(frame.duration)
        .ok_or("output end overflow")?;
    let frame_cross =
        i128::from(frame_end) * i128::from(frame.time_base[0]) * i128::from(source.time_base[1]);
    if frame_cross <= end_cross {
        return Ok(());
    }
    let g = gcd(source.time_base[1], frame.time_base[1]);
    let scale = u64::from(source.time_base[1] / g) * u64::from(frame.time_base[1]);
    let scale = u32::try_from(scale).map_err(|_| "final frame time base overflow")?;
    let pts = i128::from(frame.pts)
        * i128::from(frame.time_base[0])
        * i128::from(scale / frame.time_base[1]);
    let end =
        i128::from(end) * i128::from(source.time_base[0]) * i128::from(scale / source.time_base[1]);
    frame.pts = i64::try_from(pts).map_err(|_| "final timestamp overflow")?;
    frame.duration = i64::try_from(end - pts).map_err(|_| "final duration overflow")?;
    frame.time_base = [1, scale];
    if frame.duration <= 0 {
        return Err("invalid final frame duration".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Factory

struct Interpolate;
impl Factory for Interpolate {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            role: Role::Processor,
            input: InputRequirement::Window {
                before: 1,
                after: 1,
            },
        }
    }
    fn categories(&self) -> Vec<Category> {
        vec![Category::Interpolation]
    }
    fn description(&self) -> &str {
        "Apple's machine-learning frame interpolation (Compressor's Best (ML) engine), run \
         through the FRC framework built into macOS."
    }
    fn output_rate(&self, settings: &serde_json::Value, input: Rate) -> Result<Rate> {
        let settings: Settings =
            serde_json::from_value(settings.clone()).map_err(|e| e.to_string())?;
        match settings.mode {
            Mode::Retime => target_rate(&settings.target, input),
            _ => Ok(input),
        }
    }
    fn descriptor(&self) -> Descriptor {
        let targets: Vec<_> = TARGETS
            .iter()
            .map(|(v, t, d)| serde_json::json!({"const": v, "title": t, "description": d}))
            .collect();
        Descriptor {
            id: "apple.frc".into(),
            name: "Apple FRC".into(),
            settings_schema: serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "mode": {
                        "type": "string", "title": "Mode", "default": "retime", "propertyOrder": 0,
                        "description": "What the interpolator produces.",
                        "oneOf": [
                            {"const": "retime", "title": "Retime",
                             "description": "Convert to the Target rate. Source frames at matching timestamps pass through untouched."},
                            {"const": "leave-one-out", "title": "Leave-one-out",
                             "description": "Rebuild each interior frame from its neighbours. Use Difference to see the error against the real frame. The first and last frames pass through."},
                            {"const": "in-between", "title": "In-between",
                             "description": "Preview a generated frame between each source pair. Phase sets its position and the frame rate stays the same."}
                        ]
                    },
                    "target": {
                        "type": "string", "title": "Target", "default": "2x", "propertyOrder": 1,
                        "description": "Retime only: the output frame rate, a multiple of the source's or a fixed rate.",
                        "oneOf": targets
                    },
                    "phase": {
                        "type": "number", "title": "Phase", "minimum": 0.05, "maximum": 0.95, "default": 0.5, "propertyOrder": 2,
                        "description": "In-between only: how far towards the next frame the synthesized frame sits (0.5 = midpoint)."
                    }
                }
            }),
            presets: vec![
                Preset {
                    id: "retime-2x".into(),
                    name: "2x frame rate".into(),
                    description: "Retimes to twice the source frame rate: one interpolated frame between every pair of source frames.".into(),
                    settings: serde_json::json!({"mode": "retime", "target": "2x"}),
                },
                Preset {
                    id: "retime-60".into(),
                    name: "60 fps".into(),
                    description: "Retimes to a fixed 60 fps, whatever the source rate; most output frames are interpolated unless the source rate divides 60.".into(),
                    settings: serde_json::json!({"mode": "retime", "target": "60"}),
                },
                Preset {
                    id: "leave-one-out".into(),
                    name: "Leave-one-out error".into(),
                    description: "Rebuilds each frame from its two neighbours and shows it in place of the real one, so the before/after difference is the interpolation error.".into(),
                    settings: serde_json::json!({"mode": "leave-one-out"}),
                },
                Preset {
                    id: "midpoint".into(),
                    name: "Midpoint preview".into(),
                    description: "Shows the frame interpolated halfway between each pair of source frames, at the source frame rate.".into(),
                    settings: serde_json::json!({"mode": "in-between", "phase": 0.5}),
                },
            ],
        }
    }
    fn create(&self, w: usize, h: usize, settings: &serde_json::Value) -> Result<Box<dyn Session>> {
        let settings: Settings =
            serde_json::from_value(settings.clone()).map_err(|e| e.to_string())?;
        if !settings.phase.is_finite() || !(0.05..=0.95).contains(&settings.phase) {
            return Err("phase must be 0.05..0.95".into());
        }
        target_rate(&settings.target, [24, 1])?;
        if !(16..=8192).contains(&w) || !(16..=8192).contains(&h) {
            return Err("Apple FRC needs 16..8192 x 16..8192 frames".into());
        }
        Ok(Box::new(FrcSession::new(w, h, settings)?))
    }
}

impl FrcSession {
    fn new(w: usize, h: usize, settings: Settings) -> Result<Self> {
        Ok(FrcSession {
            engine: Engine::open(w, h)?,
            settings,
            w,
            h,
            held: Vec::new(),
            next: None,
            input_rate: None,
            float_mode: false,
            started: false,
            finished: false,
            failed: false,
            completed: 0,
            generated: 0,
            repaired: 0,
            reporter: None,
            frame_reporter: None,
            report_every: REPORT_EVERY,
            cancel: Cancellation::default(),
        })
    }
}

// ---------------------------------------------------------------------------------------
// Inference

/// An output is suspect when, at low frequency, it is further from the 50/50
/// blend of its sources than the sources are from each other, by more than this
/// (0..1 units, ~1300/65535). Comparing 16×16 block means ignores fine texture and noise,
/// which FRC legitimately smooths (a per-pixel test rejected noise frames), and still
/// catches what the December 16 report recorded: colours broken across the frame.
const GROSS_MARGIN: f32 = 0.02;
const GROSS_BLOCK: usize = 16;
/// Two FRC runs of one pair agree within this mean absolute difference (0..1 units,
/// ~130/65535): run-to-run spread is ≤ 0.42/65535 and the synthesizer's temporal state
/// moves a frame by ~12/65535 (evidence/2026-12-16-frc-split-api).
const REPEAT_TOLERANCE: f32 = 0.002;

fn mean_abs(a: &[f32], b: &[f32]) -> f32 {
    let sum: f64 = a
        .par_iter()
        .zip(b)
        .map(|(x, y)| f64::from((x - y).abs()))
        .sum();
    (sum / a.len().max(1) as f64) as f32
}

struct Engine {
    frc: frc::Frc,
    /// The previous pair's second frame, already in FRC's format: the next pair's first.
    cached: Option<(i64, [u32; 2], frc::Image)>,
}
impl Engine {
    fn open(w: usize, h: usize) -> Result<Self> {
        // FRC.framework's own per-call statistics lines would bury the host's output.
        frc::quiet_framework_log();
        Ok(Self {
            frc: frc::Frc::new(w, h)?,
            cached: None,
        })
    }
    /// `step(done)` runs before the motion estimate (0), before synthesis (1) and
    /// before reading the frames back (1 + phases); an error from it stops there.
    fn estimate_and_synthesize(
        &mut self,
        a: &frc::Image,
        b: &frc::Image,
        phases: &[f32],
        step: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<Vec<Arc<Vec<f32>>>> {
        step(0)?;
        let flows = self.frc.estimate(a, b)?;
        step(1)?;
        let frames = self.frc.synthesize_many(&flows, a, b, phases)?;
        step(1 + phases.len() as u64)?;
        Ok(frames
            .iter()
            .map(|f| f.read_rgb_f32().map(Arc::new))
            .collect::<frc::Result<Vec<_>>>()?)
    }
    fn reset(&mut self) -> Result<()> {
        self.cached = None;
        Ok(self.frc.reset()?)
    }
    fn image(&mut self, f: &FloatFrame) -> Result<frc::Image> {
        Ok(self.frc.image_from_rgb_f32(&f.pixels)?)
    }
    /// One flow estimate for the pair, then every phase in one synthesis call.
    /// Returns the frames and how many of them were re-synthesized after a broken
    /// first attempt. `step` as for [`Engine::estimate_and_synthesize`]; it is not
    /// called past the first attempt, so its counts never go back.
    fn run_many(
        &mut self,
        a: &FloatFrame,
        b: &FloatFrame,
        phases: &[f32],
        step: &mut dyn FnMut(u64) -> Result<()>,
    ) -> Result<(Vec<Arc<Vec<f32>>>, u64)> {
        if phases.is_empty() {
            self.cached = None;
            return Ok((vec![], 0));
        }
        let ia = match self.cached.take() {
            Some((pts, tb, img)) if pts == a.pts && tb == a.time_base => img,
            _ => self.image(a)?,
        };
        let ib = self.image(b)?;
        let suspect = |p: &[f32]| gross(p, &a.pixels, &b.pixels, a.width, a.height);
        let mut out = self.estimate_and_synthesize(&ia, &ib, phases, step)?;
        let mut repaired = 0;
        if out.iter().any(|p| suspect(p)) {
            // A suspicious frame is either a transient FRC failure (the December 16
            // report's broken frame did not recur) or FRC's real answer for content it
            // handles badly (pure noise, for example). Run the pair again on a fresh
            // synthesizer: a transient failure does not reproduce, a real answer does.
            self.frc.reset()?;
            // The first attempt already reached the last step; repeating it keeps the
            // count where it is and still stops the second attempt between its steps.
            let last = 1 + phases.len() as u64;
            let again = self.estimate_and_synthesize(&ia, &ib, phases, &mut |_| step(last))?;
            for (k, (first, second)) in out.iter_mut().zip(again).enumerate() {
                if !suspect(first) {
                    continue;
                }
                let stable = mean_abs(first, &second) <= REPEAT_TOLERANCE;
                if !stable && suspect(&second) {
                    return Err(format!(
                        "Apple FRC produced an unstable, broken-looking frame twice (phase {} \
                         between pts {} and {}); stopping rather than emitting it",
                        phases[k], a.pts, b.pts
                    ));
                }
                if !stable {
                    repaired += 1;
                    eprintln!(
                        "apple.frc: discarded a broken frame (phase {} between pts {} and {}); \
                         re-synthesized it",
                        phases[k], a.pts, b.pts
                    );
                }
                *first = second;
            }
        }
        self.cached = Some((b.pts, b.time_base, ib));
        Ok((out, repaired))
    }
}

/// Per-channel means of `GROSS_BLOCK`-square blocks of a packed RGB frame.
fn block_means(p: &[f32], w: usize, h: usize) -> Vec<f32> {
    let (bw, bh) = (w.div_ceil(GROSS_BLOCK), h.div_ceil(GROSS_BLOCK));
    (0..bh)
        .into_par_iter()
        .flat_map_iter(|by| {
            let mut sums = vec![0f64; bw * 3];
            let mut counts = vec![0usize; bw];
            for y in by * GROSS_BLOCK..((by + 1) * GROSS_BLOCK).min(h) {
                for x in 0..w {
                    let (bx, i) = (x / GROSS_BLOCK, (y * w + x) * 3);
                    counts[bx] += 1;
                    for c in 0..3 {
                        sums[bx * 3 + c] += f64::from(p[i + c]);
                    }
                }
            }
            (0..bw * 3).map(move |k| (sums[k] / counts[k / 3] as f64) as f32)
        })
        .collect()
}

/// Whether `out` is a broken in-between of `a` and `b` (see [`GROSS_MARGIN`]).
fn gross(out: &[f32], a: &[f32], b: &[f32], w: usize, h: usize) -> bool {
    if out.len() != w * h * 3 || out.iter().any(|v| !v.is_finite()) {
        return true;
    }
    let (o, a, b) = (
        block_means(out, w, h),
        block_means(a, w, h),
        block_means(b, w, h),
    );
    let (mut to_blend, mut between) = (0f64, 0f64);
    for i in 0..o.len() {
        to_blend += f64::from((o[i] - 0.5 * (a[i] + b[i])).abs());
        between += f64::from((a[i] - b[i]).abs());
    }
    let n = o.len().max(1) as f64;
    to_blend / n > between / n + f64::from(GROSS_MARGIN)
}

// ---------------------------------------------------------------------------------------
// Session (scheduling forked from RIFE Metal)

struct FrcSession {
    engine: Engine,
    settings: Settings,
    w: usize,
    h: usize,
    /// Leave-one-out keeps the last two frames, in-between and retime the last one.
    held: Vec<FloatFrame>,
    /// Retime: the output rate and the next output index on its grid.
    next: Option<(Rate, i64)>,
    input_rate: Option<Rate>,
    float_mode: bool,
    started: bool,
    finished: bool,
    failed: bool,
    completed: u64,
    /// Output frames FRC synthesized (the rest are source frames).
    generated: u64,
    /// Synthesized frames discarded as broken and made again.
    repaired: u64,
    cancel: Cancellation,
    reporter: Option<ProgressReporter>,
    frame_reporter: Option<FrameProgressReporter>,
    report_every: std::time::Duration,
}

impl FrcSession {
    /// Interpolate `phases` between `a` and `b` for a call that returns `frames`
    /// outputs. The call's frame progress counts the motion estimate as one step and
    /// each synthesized phase as one; cancellation stops it between those steps.
    fn interpolate(
        &mut self,
        a: &FloatFrame,
        b: &FloatFrame,
        phases: &[f32],
        frames: u64,
    ) -> Result<Vec<Arc<Vec<f32>>>> {
        let total = 1 + phases.len() as u64;
        let cancel = self.cancel.clone();
        let reporter = self.frame_reporter.clone();
        let every = self.report_every;
        let mut last = std::time::Instant::now();
        let (out, repaired) = self.engine.run_many(a, b, phases, &mut |done| {
            cancel.check()?;
            // The last step needs no report: the host finishes the frame on return.
            if let Some(r) = reporter
                .as_ref()
                .filter(|_| done < total && last.elapsed() >= every)
            {
                last = std::time::Instant::now();
                r(FrameProgress {
                    phase: WORKING.into(),
                    completed: done,
                    total,
                    frames,
                });
            }
            Ok(())
        })?;
        self.generated += out.len() as u64;
        self.repaired += repaired;
        Ok(out)
    }

    fn push(&mut self, input: FloatFrame) -> Result<Vec<FloatFrame>> {
        self.cancel.check()?;
        if self.failed {
            return Err("processor session failed; create a new session".into());
        }
        if self.finished {
            return Err("processor stream already finished".into());
        }
        if (input.width, input.height) != (self.w, self.h) {
            return Err("session frame dimensions changed".into());
        }
        if self
            .held
            .last()
            .is_some_and(|l| l.time_base != input.time_base || input.pts <= l.pts)
        {
            return Err(
                "frames must arrive in order with one time base; recreate the session at cuts"
                    .into(),
            );
        }
        let mut out = Vec::new();
        match self.settings.mode {
            Mode::LeaveOneOut => {
                if !self.started {
                    // The first frame has no left neighbour: it passes through.
                    self.started = true;
                    out.push(input.clone());
                } else if self.held.len() == 2 {
                    let (a, mid) = (self.held[0].clone(), self.held[1].clone());
                    let span = (i128::from(input.pts) - i128::from(a.pts)) as f64;
                    let phase = ((i128::from(mid.pts) - i128::from(a.pts)) as f64 / span) as f32;
                    if !(0.0 < phase && phase < 1.0) {
                        return Err(
                            "timestamp spacing cannot be represented as an FRC phase".into()
                        );
                    }
                    let pixels = self.interpolate(&a, &input, &[phase], 1)?.remove(0);
                    out.push(mid.with_pixels(pixels));
                    self.held.remove(0);
                }
                self.held.push(input);
            }
            Mode::InBetween => {
                self.started = true;
                if let Some(prev) = self.held.pop() {
                    let pixels = self
                        .interpolate(&prev, &input, &[self.settings.phase], 1)?
                        .remove(0);
                    out.push(prev.with_pixels(pixels));
                }
                self.held.push(input);
            }
            Mode::Retime => {
                self.started = true;
                let (rate, next) = match self.next {
                    Some(n) => n,
                    None => {
                        let rate = target_rate(
                            &self.settings.target,
                            self.input_rate.ok_or(
                                "host must configure the nominal input rate before retiming",
                            )?,
                        )?;
                        (rate, first_at_or_after(&input, input.pts, rate)?)
                    }
                };
                let end = first_at_or_after(&input, input.pts, rate)?;
                if let Some(prev) = self.held.pop() {
                    out = self.retime_span(&prev, Some(&input), rate, next, end)?;
                }
                self.next = Some((rate, end));
                self.held.push(input);
            }
        }
        self.cancel.check()?;
        self.completed += out.len() as u64;
        Ok(out)
    }

    /// Output frames n in [from, to) on the 1/rate grid, between `a` and `b`
    /// (`None` = after the last frame: hold it). A frame on `a`'s time is `a`.
    fn retime_span(
        &mut self,
        a: &FloatFrame,
        b: Option<&FloatFrame>,
        rate: Rate,
        from: i64,
        to: i64,
    ) -> Result<Vec<FloatFrame>> {
        batch_limit(a.width, a.height, from, to)?;
        let mut phases = Vec::new();
        let mut generated = Vec::new();
        for n in from..to {
            let numerator = (i128::from(n) * i128::from(rate[1]) * i128::from(a.time_base[1]))
                .checked_sub(i128::from(a.pts) * i128::from(a.time_base[0]) * i128::from(rate[0]))
                .ok_or("phase timestamp overflow")?;
            let phase = if let Some(b) = b {
                let denominator = (i128::from(b.pts) - i128::from(a.pts))
                    .checked_mul(i128::from(a.time_base[0]))
                    .and_then(|v| v.checked_mul(i128::from(rate[0])))
                    .ok_or("phase span overflow")?;
                if numerator == 0 {
                    None
                } else {
                    if numerator < 0 || numerator >= denominator {
                        return Err("output outside source interval".into());
                    }
                    Some(
                        ((numerator as f64 / denominator as f64) as f32)
                            .clamp(f32::from_bits(1), f32::from_bits(1.0f32.to_bits() - 1)),
                    )
                }
            } else {
                None
            };
            generated.push(phase.is_some());
            if let Some(p) = phase {
                phases.push(p);
            }
        }
        self.cancel.check()?;
        let frames = (to - from) as u64;
        let mut pixels = match b {
            Some(b) if !phases.is_empty() => self.interpolate(a, b, &phases, frames)?,
            _ => vec![],
        }
        .into_iter();
        self.cancel.check()?;
        let mut out = Vec::new();
        for (n, generated) in (from..to).zip(generated) {
            out.push(FloatFrame {
                width: a.width,
                height: a.height,
                pixels: if generated {
                    pixels.next().ok_or("missing generated frame")?
                } else {
                    a.pixels.clone()
                },
                pts: n,
                duration: 1,
                time_base: [rate[1], rate[0]],
            });
        }
        Ok(out)
    }

    fn finish_frames(&mut self) -> Result<Vec<FloatFrame>> {
        let result = self.finish_inner();
        if result.is_err() {
            self.failed = true;
            self.held.clear();
        }
        // The closing summary (or why it stopped), whichever mode ran.
        if let Some(report) = &self.reporter {
            report(self.progress());
        }
        result
    }
    fn finish_inner(&mut self) -> Result<Vec<FloatFrame>> {
        self.cancel.check()?;
        if self.failed {
            return Err("processor session failed; create a new session".into());
        }
        if self.finished {
            return Ok(vec![]);
        }
        self.finished = true;
        if self.settings.mode == Mode::Retime {
            // The last frame has no right neighbour: it is held for the rest of its duration.
            let out = match (self.held.pop(), self.next) {
                (Some(last), Some((rate, next))) => {
                    let end = first_at_or_after(
                        &last,
                        last.pts
                            .checked_add(last.duration)
                            .ok_or("source end overflow")?,
                        rate,
                    )?;
                    let mut out = self.retime_span(&last, None, rate, next, end)?;
                    if let Some(frame) = out.last_mut() {
                        clip_tail(frame, &last)?;
                    }
                    out
                }
                _ => vec![],
            };
            self.completed += out.len() as u64;
            return Ok(out);
        }
        // The last frame has no right neighbour: it passes through.
        let single_passthrough = self.settings.mode == Mode::LeaveOneOut && self.held.len() == 1;
        let last = self
            .held
            .drain(..)
            .next_back()
            .filter(|_| !single_passthrough);
        let out: Vec<FloatFrame> = last.into_iter().collect();
        self.completed += out.len() as u64;
        Ok(out)
    }

    fn process_float(&mut self, input: Result<FloatFrame>) -> Result<Vec<FloatFrame>> {
        let result = input.and_then(|f| self.push(f));
        if result.is_err() {
            self.failed = true;
            self.held.clear();
        }
        if let Some(report) = &self.reporter {
            report(self.progress());
        }
        result
    }
}

impl Session for FrcSession {
    fn configure_input_rate(&mut self, rate: Rate) -> Result<()> {
        if self.started || !self.held.is_empty() || self.finished || self.failed {
            return Err("configure rate before input".into());
        }
        self.input_rate = Some(checked_rate(rate)?);
        Ok(())
    }
    fn format_pairs(&self) -> Vec<FormatPair> {
        vec![FormatPair::same(PixelFormat::RgbF32), FormatPair::RGB16]
    }
    fn configure_format(&mut self, pair: FormatPair) -> Result<()> {
        if self.started || !self.held.is_empty() {
            return Err("cannot change format after processing".into());
        }
        if pair == FormatPair::same(PixelFormat::RgbF32) {
            self.float_mode = true;
            Ok(())
        } else if pair == FormatPair::RGB16 {
            self.float_mode = false;
            Ok(())
        } else {
            Err("apple.frc supports RGB float32 or RGB16".into())
        }
    }
    fn process_video(&mut self, input: VideoFrame) -> Result<Vec<VideoFrame>> {
        if input.format == PixelFormat::Rgb16 && !self.float_mode {
            return self
                .process(input.into_rgb16()?)
                .map(|v| v.into_iter().map(Into::into).collect());
        }
        let out = self.process_float(FloatFrame::from_video(input))?;
        Ok(out.into_iter().map(FloatFrame::video).collect())
    }
    fn finish_video(&mut self) -> Result<Vec<VideoFrame>> {
        let float = self.float_mode;
        let out = self.finish_frames()?;
        Ok(out
            .into_iter()
            .map(|f| if float { f.video() } else { f.legacy().into() })
            .collect())
    }
    fn process(&mut self, input: Frame) -> Result<Vec<Frame>> {
        let out = self.process_float(FloatFrame::from_legacy(input))?;
        Ok(out.into_iter().map(FloatFrame::legacy).collect())
    }
    fn finish(&mut self) -> Result<Vec<Frame>> {
        Ok(self
            .finish_frames()?
            .into_iter()
            .map(FloatFrame::legacy)
            .collect())
    }
    fn set_progress_reporter(&mut self, reporter: ProgressReporter) {
        self.reporter = Some(reporter);
    }
    fn set_frame_progress_reporter(&mut self, reporter: FrameProgressReporter) {
        self.frame_reporter = Some(reporter);
    }
    fn reset(&mut self) -> bool {
        if self.engine.reset().is_err() {
            return false;
        }
        self.held.clear();
        self.next = None;
        self.input_rate = None;
        self.float_mode = false;
        self.started = false;
        self.finished = false;
        self.failed = false;
        self.completed = 0;
        self.generated = 0;
        self.repaired = 0;
        self.reporter = None;
        self.frame_reporter = None;
        self.cancel = Cancellation::default();
        true
    }
    fn output_dimensions(&self) -> [usize; 2] {
        [self.w, self.h]
    }
    fn cancellation(&self) -> Cancellation {
        self.cancel.clone()
    }
    fn progress(&self) -> Progress {
        Progress {
            phase: if self.cancel.check().is_err() {
                "cancelled".into()
            } else if self.failed {
                "failed".into()
            } else if self.finished {
                let repaired = match self.repaired {
                    0 => String::new(),
                    1 => " · 1 broken frame re-synthesized".into(),
                    n => format!(" · {n} broken frames re-synthesized"),
                };
                format!(
                    "Complete · {} of {} frames interpolated{repaired}",
                    self.generated, self.completed
                )
            } else if match self.settings.mode {
                // A retime can pass source frames through without synthesizing any.
                Mode::Retime => self.completed == 0,
                _ => self.generated == 0,
            } {
                "Waiting for the next frame".into()
            } else {
                WORKING.into()
            },
            completed: self.completed,
            total: self.finished.then_some(self.completed),
        }
    }
}

#[cfg(test)]
mod tests;
