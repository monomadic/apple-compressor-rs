//! Parity CLI: `frc-interp WIDTH HEIGHT a.rgb48 b.rgb48 out.rgb48 [phase] [batch|single]`
//! Same inputs and outputs as `tools/frc_interpolate.m` (packed RGB48LE), through the
//! `frc` crate. `batch` (default) uses the timeScales call that `split-batch` uses.
//! `FRC_REPEAT=n` synthesizes the pair n times in-process and writes the last result.
use std::process::ExitCode;

fn read_rgb48(path: &str, w: usize, h: usize) -> Result<Vec<u16>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if bytes.len() != w * h * 6 {
        return Err(format!(
            "{path}: expected {} bytes, got {}",
            w * h * 6,
            bytes.len()
        ));
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 6 {
        return Err(format!(
            "usage: {} WIDTH HEIGHT a.rgb48 b.rgb48 out.rgb48 [phase] [batch|single]",
            args[0]
        ));
    }
    let w: usize = args[1].parse().map_err(|_| "bad width")?;
    let h: usize = args[2].parse().map_err(|_| "bad height")?;
    let phase: f32 = args
        .get(6)
        .map_or(Ok(0.5), |p| p.parse())
        .map_err(|_| "bad phase")?;
    let api = args.get(7).map_or("batch", String::as_str);
    let repeat: usize = std::env::var("FRC_REPEAT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let t0 = std::time::Instant::now();
    let mut frc = frc::Frc::new(w, h)?;
    eprintln!(
        "usage {} flow {:?} init {:.3} s",
        frc.usage(),
        frc.flow_size(),
        t0.elapsed().as_secs_f64()
    );
    let a = frc.image_from_rgb48(&read_rgb48(&args[3], w, h)?)?;
    let b = frc.image_from_rgb48(&read_rgb48(&args[4], w, h)?)?;
    let mut out = None;
    for _ in 0..repeat.max(1) {
        let t = std::time::Instant::now();
        let flows = frc.estimate(&a, &b)?;
        let te = t.elapsed();
        let frame = match api {
            "single" => frc.synthesize(&flows, &a, &b, phase)?,
            "batch" => frc.synthesize_many(&flows, &a, &b, &[phase])?.remove(0),
            other => return Err(format!("unknown api {other:?}")),
        };
        eprintln!(
            "estimate {:.1} ms, total {:.1} ms",
            te.as_secs_f64() * 1e3,
            t.elapsed().as_secs_f64() * 1e3
        );
        out = Some(frame);
    }
    let pixels = out.unwrap().read_rgb48()?;
    let bytes: Vec<u8> = pixels.iter().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(&args[5], bytes).map_err(|e| format!("{}: {e}", args[5]))?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("frc-interp: {e}");
            ExitCode::FAILURE
        }
    }
}
