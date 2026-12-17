//! Safe access to the frame interpolator that ships with macOS:
//! `/System/Library/PrivateFrameworks/FRC.framework`, the engine behind Compressor's
//! "Best (Machine Learning)" retiming.
//!
//! The framework is private and undocumented. It is loaded at run time, and every class
//! and selector this crate uses is checked before first use, so an OS update that
//! changes them fails with an error naming the macOS build instead of crashing.
//! Nothing proprietary is bundled: the framework and its models are part of macOS.
//!
//! Pipeline (as `tools/frc_interpolate.m split-batch` drives it):
//! 1. `FRCOpticalFlowEstimator` (configured to wait for completion) estimates forward and
//!    backward flow between two 64RGBAHalf frames into OneComponent16Half buffers that
//!    stack the x and y planes vertically (height = 2 × flow height).
//! 2. `FRCFrameSynthesizer` warps both frames with the flows and synthesizes the frame at
//!    each requested phase (0 = first frame, 1 = second frame).
//!
//! The synthesizer keeps temporal state between calls (its low-frequency "DC" pass is
//! temporally filtered), so its output for a pair depends on the pairs synthesized before
//! it. [`Frc::reset`] starts a new history. See `evidence/2026-12-16-frc-split-api/`.
#![cfg(target_os = "macos")]

use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{msg_send, sel};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_video::{
    CVAttachmentMode, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool,
    CVPixelBufferUnlockBaseAddress, kCVImageBufferColorPrimaries_ITU_R_709_2,
    kCVImageBufferColorPrimariesKey, kCVImageBufferTransferFunction_ITU_R_709_2,
    kCVImageBufferTransferFunctionKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVImageBufferYCbCrMatrixKey, kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_64RGBAHalf, kCVPixelFormatType_OneComponent16Half, kCVReturnSuccess,
};
use objc2_foundation::{NSArray, NSError, NSNumber};
use rayon::prelude::*;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::ptr::NonNull;
use std::sync::OnceLock;

mod log;
pub use log::quiet_framework_log;

pub const FRAMEWORK: &str = "/System/Library/PrivateFrameworks/FRC.framework/FRC";

#[derive(Debug, Clone, PartialEq)]
pub struct Error(String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
impl From<Error> for String {
    fn from(e: Error) -> Self {
        e.0
    }
}
pub type Result<T> = std::result::Result<T, Error>;
fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error(msg.into()))
}

/// `macOS 26.5 (25F71)`, for error messages.
pub fn macos_build() -> String {
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> c_int;
    }
    let read = |name: &CStr| {
        let mut buf = [0u8; 64];
        let mut len = buf.len();
        let ok = unsafe {
            sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } == 0;
        ok.then(|| {
            String::from_utf8_lossy(&buf[..len])
                .trim_end_matches('\0')
                .to_string()
        })
    };
    format!(
        "macOS {} ({})",
        read(c"kern.osproductversion").unwrap_or_else(|| "?".into()),
        read(c"kern.osversion").unwrap_or_else(|| "?".into())
    )
}

// ---------------------------------------------------------------------------------------
// Loading and checking the private framework

/// The FRC classes, resolved and checked once per process.
struct Classes {
    estimator: &'static AnyClass,
    estimator_config: &'static AnyClass,
    synthesizer: &'static AnyClass,
    interpolator: &'static AnyClass,
}

const INSTANCE_SELECTORS: &[(&str, &[&str])] = &[
    (
        "FRCOpticalFlowEstimatorConfiguration",
        &["init", "setMode:", "setWaitForCompletion:"],
    ),
    (
        "FRCOpticalFlowEstimator",
        &[
            "initWithWidth:height:configuration:",
            "flowWidth",
            "flowHeight",
            "opticalFlowsFrom:to:forwardFlow:backwardFlow:",
        ],
    ),
    (
        "FRCFrameSynthesizer",
        &[
            "initWithUsage:",
            "synthesizeFrameFromFirstFrame:secondFrame:forwardFlow:backwardFlow:timeScale:destination:",
            "synthesizeFramesFromFirstFrame:secondFrame:forwardFlow:backwardFlow:timeScales:withError:",
        ],
    ),
    ("FRCFrame", &["buffer"]),
];

fn classes() -> Result<&'static Classes> {
    static CLASSES: OnceLock<std::result::Result<Classes, String>> = OnceLock::new();
    CLASSES
        .get_or_init(|| load().map_err(|e| e.0))
        .as_ref()
        .map_err(|e| Error(e.clone()))
}

fn load() -> Result<Classes> {
    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }
    const RTLD_NOW: c_int = 2;
    let path = std::ffi::CString::new(FRAMEWORK).unwrap();
    if unsafe { dlopen(path.as_ptr(), RTLD_NOW) }.is_null() {
        let why = unsafe { dlerror() };
        let why = if why.is_null() {
            "unknown error".into()
        } else {
            unsafe { CStr::from_ptr(why) }
                .to_string_lossy()
                .into_owned()
        };
        return err(format!(
            "Apple's frame interpolator could not be loaded on {}: {why}. \
             FRC.framework ships with macOS on Apple silicon (verified on macOS 26.5).",
            macos_build()
        ));
    }
    let class = |name: &str| -> Result<&'static AnyClass> {
        let c = std::ffi::CString::new(name).unwrap();
        AnyClass::get(&c).ok_or_else(|| {
            Error(format!(
                "{} has no {name} class in FRC.framework; this macOS version is not supported \
                 (the integration was verified on macOS 26.5 (25F71))",
                macos_build()
            ))
        })
    };
    for (name, selectors) in INSTANCE_SELECTORS {
        let cls = class(name)?;
        for s in *selectors {
            let c = std::ffi::CString::new(*s).unwrap();
            if cls.instance_method(Sel::register(&c)).is_none() {
                return err(format!(
                    "{}: FRC.framework's {name} no longer responds to -{s}; this macOS version \
                     is not supported (verified on macOS 26.5 (25F71))",
                    macos_build()
                ));
            }
        }
    }
    let interpolator = class("FRCFrameInterpolator")?;
    if interpolator
        .class_method(sel!(getUsageFromSizeWidth:height:))
        .is_none()
    {
        return err(format!(
            "{}: FRCFrameInterpolator no longer has +getUsageFromSizeWidth:height:; this macOS \
             version is not supported (verified on macOS 26.5 (25F71))",
            macos_build()
        ));
    }
    Ok(Classes {
        estimator: class("FRCOpticalFlowEstimator")?,
        estimator_config: class("FRCOpticalFlowEstimatorConfiguration")?,
        synthesizer: class("FRCFrameSynthesizer")?,
        interpolator,
    })
}

/// Run an Objective-C call, turning an Objective-C exception into an error.
fn objc<R>(what: &str, f: impl FnOnce() -> R) -> Result<R> {
    objc2::exception::catch(AssertUnwindSafe(f)).map_err(|e| {
        let reason = e.map(|e| format!("{e:?}")).unwrap_or_else(|| "nil".into());
        Error(format!(
            "FRC {what} raised an Objective-C exception: {reason}"
        ))
    })
}

/// FRC's processing profile ("usage") for a frame size, from
/// `+[FRCFrameInterpolator getUsageFromSizeWidth:height:]`.
pub fn usage_for_size(width: usize, height: usize) -> Result<i64> {
    let c = classes()?;
    let (w, h) = (width as i64, height as i64);
    objc("getUsageFromSizeWidth:height:", || unsafe {
        msg_send![c.interpolator, getUsageFromSizeWidth: w, height: h]
    })
}

// ---------------------------------------------------------------------------------------
// Pixel buffers

/// The NSError** out-parameter type, with the encoding the runtime reports (`^@`).
#[repr(transparent)]
struct ErrorOut(*mut *mut NSError);
unsafe impl Encode for ErrorOut {
    const ENCODING: Encoding = Encoding::Pointer(&Encoding::Object);
}
unsafe impl RefEncode for ErrorOut {
    const ENCODING_REF: Encoding = Encoding::Pointer(&<Self as Encode>::ENCODING);
}

fn pool(
    width: usize,
    height: usize,
    format: u32,
    min: i32,
) -> Result<CFRetained<CVPixelBufferPool>> {
    let num = |v: i64| CFNumber::new_i64(v);
    let iosurface = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
    let (w, h, f) = (num(width as i64), num(height as i64), num(format as i64));
    let keys: [&CFString; 5] = unsafe {
        [
            kCVPixelBufferWidthKey,
            kCVPixelBufferHeightKey,
            kCVPixelBufferPixelFormatTypeKey,
            kCVPixelBufferIOSurfacePropertiesKey,
            kCVPixelBufferMetalCompatibilityKey,
        ]
    };
    let values: [&CFType; 5] = [&w, &h, &f, &iosurface, CFBoolean::new(true)];
    let attrs = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
    let min_count = num(min as i64);
    let pool_attrs = CFDictionary::<CFString, CFType>::from_slices(
        &[unsafe { objc2_core_video::kCVPixelBufferPoolMinimumBufferCountKey }],
        &[&*min_count],
    );
    let mut out: *mut CVPixelBufferPool = std::ptr::null_mut();
    let status = unsafe {
        CVPixelBufferPool::create(
            None,
            Some(pool_attrs.as_opaque()),
            Some(attrs.as_opaque()),
            NonNull::from(&mut out),
        )
    };
    match NonNull::new(out) {
        Some(p) if status == kCVReturnSuccess => Ok(unsafe { CFRetained::from_raw(p) }),
        _ => err(format!(
            "CVPixelBufferPoolCreate {width}x{height} failed ({status})"
        )),
    }
}

fn buffer_from(pool: &CVPixelBufferPool) -> Result<CFRetained<CVPixelBuffer>> {
    let mut out: *mut CVPixelBuffer = std::ptr::null_mut();
    let status =
        unsafe { CVPixelBufferPool::create_pixel_buffer(None, pool, NonNull::from(&mut out)) };
    match NonNull::new(out) {
        Some(p) if status == kCVReturnSuccess => Ok(unsafe { CFRetained::from_raw(p) }),
        _ => err(format!(
            "CVPixelBufferPoolCreatePixelBuffer failed ({status})"
        )),
    }
}

fn tag_rec709(pb: &CVPixelBuffer) {
    unsafe {
        for (k, v) in [
            (
                kCVImageBufferColorPrimariesKey,
                kCVImageBufferColorPrimaries_ITU_R_709_2,
            ),
            (
                kCVImageBufferTransferFunctionKey,
                kCVImageBufferTransferFunction_ITU_R_709_2,
            ),
            (
                kCVImageBufferYCbCrMatrixKey,
                kCVImageBufferYCbCrMatrix_ITU_R_709_2,
            ),
        ] {
            pb.set_attachment(k, v, CVAttachmentMode::ShouldPropagate);
        }
    }
}

/// Locked base address of a pixel buffer for the duration of `f`.
fn with_rows<R>(
    pb: &CVPixelBuffer,
    read_only: bool,
    f: impl FnOnce(*mut u8, usize) -> R,
) -> Result<R> {
    let flags = if read_only {
        CVPixelBufferLockFlags::ReadOnly
    } else {
        CVPixelBufferLockFlags::empty()
    };
    if unsafe { CVPixelBufferLockBaseAddress(pb, flags) } != kCVReturnSuccess {
        return err("CVPixelBufferLockBaseAddress failed");
    }
    let base = CVPixelBufferGetBaseAddress(pb).cast::<u8>();
    let stride = CVPixelBufferGetBytesPerRow(pb);
    let result = if base.is_null() {
        err("pixel buffer has no base address")
    } else {
        Ok(f(base, stride))
    };
    unsafe { CVPixelBufferUnlockBaseAddress(pb, flags) };
    result
}

#[derive(Clone, Copy)]
struct SendPtr(*mut u8);
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

/// An IOSurface-backed 64RGBAHalf frame, the format FRC reads and writes.
///
/// `width`/`height` are the caller's (logical) size. FRC works on landscape frames only,
/// so a portrait frame is stored transposed (see [`Frc::new`]); and FRC's batch call
/// returns frames padded to its processing size, so the buffer may be larger than the
/// logical frame, which then sits in its top-left corner.
pub struct Image {
    buffer: CFRetained<CVPixelBuffer>,
    width: usize,
    height: usize,
    transposed: bool,
}
impl Image {
    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }
    /// Size of the region FRC sees: the logical size, transposed for portrait frames.
    fn stored(&self) -> (usize, usize) {
        if self.transposed {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
    fn wrap(
        buffer: CFRetained<CVPixelBuffer>,
        width: usize,
        height: usize,
        transposed: bool,
    ) -> Result<Self> {
        let format = CVPixelBufferGetPixelFormatType(&buffer);
        if format != kCVPixelFormatType_64RGBAHalf {
            return err(format!(
                "FRC returned pixel format {:?}, expected 64RGBAHalf",
                fourcc(format)
            ));
        }
        let image = Self {
            buffer,
            width,
            height,
            transposed,
        };
        let (sw, sh) = image.stored();
        let (bw, bh) = (
            CVPixelBufferGetWidth(&image.buffer),
            CVPixelBufferGetHeight(&image.buffer),
        );
        if bw < sw || bh < sh {
            return err(format!(
                "FRC returned a {bw}x{bh} frame, smaller than {sw}x{sh}"
            ));
        }
        Ok(image)
    }
    fn map(&self) -> Map {
        Map {
            width: self.width,
            transposed: self.transposed,
        }
    }
    /// Write every stored pixel: `f(logical_index) -> [r, g, b]`.
    fn fill(&self, f: impl Fn(usize) -> [f32; 3] + Sync) -> Result<()> {
        let (sw, sh) = self.stored();
        let map = self.map();
        with_rows(&self.buffer, false, |base, stride| {
            let base = SendPtr(base);
            let f = &f;
            (0..sh).into_par_iter().for_each(move |y| {
                let base = base;
                // SAFETY: rows are disjoint and lie inside the locked buffer.
                let row = unsafe {
                    std::slice::from_raw_parts_mut(
                        base.0.add(y * stride).cast::<half::f16>(),
                        sw * 4,
                    )
                };
                for (x, d) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let [r, g, b] = f(map.logical(x, y));
                    d[0] = half::f16::from_f32(r);
                    d[1] = half::f16::from_f32(g);
                    d[2] = half::f16::from_f32(b);
                    d[3] = half::f16::ONE;
                }
            });
        })
    }
    /// Packed RGB f32 (encoded SDR, nominally 0..1), alpha 1.
    pub fn write_rgb_f32(&self, rgb: &[f32]) -> Result<()> {
        if rgb.len() != self.width * self.height * 3 {
            return err("RGB f32 length does not match the frame size");
        }
        self.fill(|i| [rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]])
    }
    /// Packed RGB48 (full-range 16-bit), alpha 1. Same conversion as `frc_interpolate.m`.
    pub fn write_rgb48(&self, rgb: &[u16]) -> Result<()> {
        if rgb.len() != self.width * self.height * 3 {
            return err("RGB48 length does not match the frame size");
        }
        let n = |v: u16| v as f32 / 65535.0;
        self.fill(|i| [n(rgb[i * 3]), n(rgb[i * 3 + 1]), n(rgb[i * 3 + 2])])
    }
    /// Packed RGB f32, unclipped.
    pub fn read_rgb_f32(&self) -> Result<Vec<f32>> {
        let (sw, sh) = self.stored();
        let mut out = vec![0f32; self.width * self.height * 3];
        let ptr = SendPtr(out.as_mut_ptr().cast());
        let map = self.map();
        with_rows(&self.buffer, true, |base, stride| {
            let base = SendPtr(base);
            (0..sh).into_par_iter().for_each(move |y| {
                let (base, ptr) = (base, ptr);
                let row = unsafe {
                    std::slice::from_raw_parts(base.0.add(y * stride).cast::<half::f16>(), sw * 4)
                };
                let dst = ptr.0.cast::<f32>();
                for (x, s) in row.as_chunks::<4>().0.iter().enumerate() {
                    let i = map.logical(x, y) * 3;
                    // SAFETY: every stored pixel maps to a distinct logical pixel.
                    unsafe {
                        *dst.add(i) = s[0].to_f32();
                        *dst.add(i + 1) = s[1].to_f32();
                        *dst.add(i + 2) = s[2].to_f32();
                    }
                }
            });
        })?;
        Ok(out)
    }
    /// Packed RGB48, clipped to 0..1 and rounded (as `frc_interpolate.m` saves).
    pub fn read_rgb48(&self) -> Result<Vec<u16>> {
        Ok(self
            .read_rgb_f32()?
            .into_par_iter()
            .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round_ties_even() as u16)
            .collect())
    }
}

#[derive(Clone, Copy)]
struct Map {
    width: usize,
    transposed: bool,
}
impl Map {
    /// Index of the logical pixel stored at (x, y).
    fn logical(self, x: usize, y: usize) -> usize {
        if self.transposed {
            x * self.width + y
        } else {
            y * self.width + x
        }
    }
}

fn fourcc(f: u32) -> String {
    f.to_be_bytes().iter().map(|&b| b as char).collect()
}

/// Forward (first → second) and backward flow for one source pair, in FRC's layout.
pub struct Flows {
    forward: CFRetained<CVPixelBuffer>,
    backward: CFRetained<CVPixelBuffer>,
    width: usize,
    height: usize,
}
impl Flows {
    /// Flow field size (FRC estimates at half the frame size on 640x360).
    pub fn size(&self) -> [usize; 2] {
        [self.width, self.height]
    }
    /// Raw float16 planes: forward x rows, forward y rows, backward x rows, backward y rows.
    pub fn to_f16(&self) -> Result<Vec<half::f16>> {
        let mut out = Vec::with_capacity(self.width * self.height * 4);
        for pb in [&self.forward, &self.backward] {
            with_rows(pb, true, |base, stride| {
                for y in 0..self.height * 2 {
                    let row = unsafe {
                        std::slice::from_raw_parts(
                            base.add(y * stride).cast::<half::f16>(),
                            self.width,
                        )
                    };
                    out.extend_from_slice(row);
                }
            })?;
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------------------
// The interpolator

/// One FRC estimator + synthesizer pair for a fixed frame size. Not thread-safe: use it
/// from the thread that created it (Abner's session contract).
pub struct Frc {
    width: usize,
    height: usize,
    /// Portrait frames are processed transposed: on macOS 26.5 FRC's split API returns
    /// garbage for portrait sizes (their usage carries a 0x1000 rotation flag), while the
    /// transposed landscape frame works.
    transposed: bool,
    usage: i64,
    estimator: Retained<AnyObject>,
    synthesizer: Retained<AnyObject>,
    flow_size: [usize; 2],
    frames: CFRetained<CVPixelBufferPool>,
    flows: CFRetained<CVPixelBufferPool>,
}

impl Frc {
    pub fn new(width: usize, height: usize) -> Result<Self> {
        if width < 2 || height < 2 || width > 8192 || height > 8192 {
            return err(format!("FRC frame size {width}x{height} is out of range"));
        }
        let c = classes()?;
        let transposed = height > width;
        let (width_in, height_in) = if transposed {
            (height, width)
        } else {
            (width, height)
        };
        let usage = usage_for_size(width_in, height_in)?;
        if usage < 0 {
            return err(format!(
                "FRC has no processing profile for {width}x{height} on {} (usage {usage})",
                macos_build()
            ));
        }
        let estimator = Self::make_estimator(c, width_in, height_in, usage)?;
        let synthesizer = Self::make_synthesizer(c, usage)?;
        let fw: usize = objc("flowWidth", || unsafe { msg_send![&*estimator, flowWidth] })?;
        let fh: usize = objc("flowHeight", || unsafe {
            msg_send![&*estimator, flowHeight]
        })?;
        if fw == 0 || fh == 0 {
            return err(format!(
                "FRC reported an empty flow size for {width}x{height}"
            ));
        }
        Ok(Self {
            width,
            height,
            transposed,
            usage,
            estimator,
            synthesizer,
            flow_size: [fw, fh],
            frames: pool(width_in, height_in, kCVPixelFormatType_64RGBAHalf, 4)?,
            // x and y planes stacked vertically.
            flows: pool(fw, fh * 2, kCVPixelFormatType_OneComponent16Half, 4)?,
        })
    }

    fn make_estimator(c: &Classes, w: usize, h: usize, usage: i64) -> Result<Retained<AnyObject>> {
        objc("FRCOpticalFlowEstimator init", || unsafe {
            let cfg: Allocated<AnyObject> = msg_send![c.estimator_config, alloc];
            let cfg: Option<Retained<AnyObject>> = msg_send![cfg, init];
            let cfg = cfg?;
            let _: () = msg_send![&*cfg, setMode: usage];
            // Without this, flows returned before the estimation passes finished
            // (run-to-run differences in the flows; December 16 report).
            let _: () = msg_send![&*cfg, setWaitForCompletion: true];
            let est: Allocated<AnyObject> = msg_send![c.estimator, alloc];
            let est: Option<Retained<AnyObject>> = msg_send![
                est,
                initWithWidth: w as i64,
                height: h as i64,
                configuration: &*cfg
            ];
            est
        })?
        .ok_or_else(|| {
            Error(format!(
                "FRCOpticalFlowEstimator refused {w}x{h} (usage {usage})"
            ))
        })
    }

    fn make_synthesizer(c: &Classes, usage: i64) -> Result<Retained<AnyObject>> {
        objc("FRCFrameSynthesizer init", || unsafe {
            let sy: Allocated<AnyObject> = msg_send![c.synthesizer, alloc];
            let sy: Option<Retained<AnyObject>> = msg_send![sy, initWithUsage: usage];
            sy
        })?
        .ok_or_else(|| Error(format!("FRCFrameSynthesizer refused usage {usage}")))
    }

    pub fn size(&self) -> [usize; 2] {
        [self.width, self.height]
    }
    pub fn usage(&self) -> i64 {
        self.usage
    }
    pub fn flow_size(&self) -> [usize; 2] {
        self.flow_size
    }

    /// Forget the synthesizer's temporal history (a new, unrelated sequence). Keeps the
    /// estimator, whose output does not depend on earlier pairs.
    pub fn reset(&mut self) -> Result<()> {
        self.synthesizer = Self::make_synthesizer(classes()?, self.usage)?;
        Ok(())
    }

    /// A blank input frame from this interpolator's pool, tagged Rec.709.
    pub fn image(&self) -> Result<Image> {
        let pb = buffer_from(&self.frames)?;
        tag_rec709(&pb);
        Image::wrap(pb, self.width, self.height, self.transposed)
    }
    pub fn image_from_rgb_f32(&self, rgb: &[f32]) -> Result<Image> {
        let img = self.image()?;
        img.write_rgb_f32(rgb)?;
        Ok(img)
    }
    pub fn image_from_rgb48(&self, rgb: &[u16]) -> Result<Image> {
        let img = self.image()?;
        img.write_rgb48(rgb)?;
        Ok(img)
    }

    fn check(&self, a: &Image, b: &Image) -> Result<()> {
        if [a.width, a.height] != self.size()
            || [b.width, b.height] != self.size()
            || a.transposed != self.transposed
            || b.transposed != self.transposed
        {
            return err("frame size does not match the interpolator");
        }
        Ok(())
    }

    /// Estimate forward and backward flow from `a` to `b`. Blocks until FRC finishes.
    pub fn estimate(&mut self, a: &Image, b: &Image) -> Result<Flows> {
        self.check(a, b)?;
        let forward = buffer_from(&self.flows)?;
        let backward = buffer_from(&self.flows)?;
        // Returns -22000 on every successful call observed on macOS 26.5; the flows are
        // complete (waitForCompletion) and match the standalone rebuild, so the code is
        // not treated as an error.
        let _status: i64 = objc("opticalFlowsFrom:to:forwardFlow:backwardFlow:", || unsafe {
            msg_send![
                &*self.estimator,
                opticalFlowsFrom: &*a.buffer,
                to: &*b.buffer,
                forwardFlow: &*forward,
                backwardFlow: &*backward
            ]
        })?;
        let [width, height] = self.flow_size;
        Ok(Flows {
            forward,
            backward,
            width,
            height,
        })
    }

    /// Synthesize the frame at `phase` (0 < phase < 1) into a new frame from the pool,
    /// with FRC's single-destination call.
    pub fn synthesize(&mut self, flows: &Flows, a: &Image, b: &Image, phase: f32) -> Result<Image> {
        self.check(a, b)?;
        check_phase(phase)?;
        let out = self.image()?;
        objc("synthesizeFrameFromFirstFrame:…destination:", || unsafe {
            let _: () = msg_send![
                &*self.synthesizer,
                synthesizeFrameFromFirstFrame: &*a.buffer,
                secondFrame: &*b.buffer,
                forwardFlow: &*flows.forward,
                backwardFlow: &*flows.backward,
                timeScale: phase,
                destination: &*out.buffer
            ];
        })?;
        self.drain();
        Ok(out)
    }

    /// Synthesize every phase in one call (`synthesizeFrames…timeScales:withError:`, the
    /// call the `split-batch` harness uses). Frames come back in phase order.
    pub fn synthesize_many(
        &mut self,
        flows: &Flows,
        a: &Image,
        b: &Image,
        phases: &[f32],
    ) -> Result<Vec<Image>> {
        self.check(a, b)?;
        if phases.is_empty() {
            return Ok(Vec::new());
        }
        for &p in phases {
            check_phase(p)?;
        }
        let scales = NSArray::from_retained_slice(
            &phases
                .iter()
                .map(|&p| NSNumber::new_f32(p))
                .collect::<Vec<_>>(),
        );
        let mut error: *mut NSError = std::ptr::null_mut();
        let frames: Option<Retained<NSArray<AnyObject>>> = objc(
            "synthesizeFramesFromFirstFrame:…timeScales:withError:",
            || unsafe {
                msg_send![
                    &*self.synthesizer,
                    synthesizeFramesFromFirstFrame: &*a.buffer,
                    secondFrame: &*b.buffer,
                    forwardFlow: &*flows.forward,
                    backwardFlow: &*flows.backward,
                    timeScales: &*scales,
                    withError: ErrorOut(&mut error)
                ]
            },
        )?;
        self.drain();
        let frames = match frames {
            Some(f) if f.len() == phases.len() => f,
            other => {
                let why = if error.is_null() {
                    "no error".to_string()
                } else {
                    unsafe { &*error }.localizedDescription().to_string()
                };
                return err(format!(
                    "FRC synthesized {} of {} frames ({why})",
                    other.map_or(0, |f| f.len()),
                    phases.len()
                ));
            }
        };
        frames
            .iter()
            .map(|frame| {
                let pb: *mut CVPixelBuffer =
                    objc("FRCFrame buffer", || unsafe { msg_send![&*frame, buffer] })?;
                let pb = NonNull::new(pb)
                    .ok_or(Error("FRC returned a frame without a buffer".into()))?;
                // The FRCFrame owns its buffer; retain it so the image outlives the frame.
                Image::wrap(
                    unsafe { CFRetained::retain(pb) },
                    self.width,
                    self.height,
                    self.transposed,
                )
            })
            .collect()
    }

    /// Wait for everything the synthesizer encoded on its Metal queue. Observed calls already
    /// return finished frames (1000+ in-process stress runs, no difference); this is a cheap
    /// guard in case a future OS returns before the GPU is done. Skipped if the private ivar
    /// is absent.
    fn drain(&self) {
        unsafe extern "C" {
            fn class_getInstanceVariable(
                cls: *const AnyClass,
                name: *const c_char,
            ) -> *const c_void;
            fn object_getIvar(obj: *const AnyObject, ivar: *const c_void) -> *mut AnyObject;
        }
        let _ = objc("command queue drain", || unsafe {
            let ivar =
                class_getInstanceVariable(self.synthesizer.class(), c"_commandQueue".as_ptr());
            if ivar.is_null() {
                return;
            }
            let queue = object_getIvar(&*self.synthesizer, ivar);
            if queue.is_null() || !(*queue).class().responds_to(sel!(commandBuffer)) {
                return;
            }
            let cb: Option<Retained<AnyObject>> = msg_send![&*queue, commandBuffer];
            if let Some(cb) = cb {
                let _: () = msg_send![&*cb, commit];
                let _: () = msg_send![&*cb, waitUntilCompleted];
            }
        });
    }
}

fn check_phase(p: f32) -> Result<()> {
    if p.is_finite() && p > 0.0 && p < 1.0 {
        Ok(())
    } else {
        err(format!("phase {p} must lie strictly between 0 and 1"))
    }
}
