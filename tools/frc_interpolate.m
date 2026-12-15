// Run FRC.framework's own interpolator on two raw RGB48LE frames, outside Compressor.
// Usage: frc_interpolate WIDTH HEIGHT first.rgb48 second.rgb48 out.rgb48 [timeScale] [api]
//   api: "interpolator" (FRCFrameInterpolator, default), "split" (FRCOpticalFlowEstimator +
//   FRCFrameSynthesizer single-destination call) or "split-batch" (same, timeScales: array call)
// Inputs are packed RGB48LE (as produced by ffmpeg -pix_fmt rgb48le); converted to 64RGBAHalf.
// Private, undocumented API: selectors were recovered from the Objective-C runtime on macOS 26.5.
#import <Foundation/Foundation.h>
#import <CoreVideo/CoreVideo.h>
#import <CoreMedia/CoreMedia.h>
#import <objc/message.h>
#include <dlfcn.h>
#include <arm_neon.h>

static CVPixelBufferRef make_buffer(size_t w, size_t h, OSType fmt) {
  NSDictionary *attrs = @{(id)kCVPixelBufferIOSurfacePropertiesKey: @{}, (id)kCVPixelBufferMetalCompatibilityKey: @YES};
  CVPixelBufferRef pb = NULL;
  if (CVPixelBufferCreate(NULL, w, h, fmt, (__bridge CFDictionaryRef)attrs, &pb) != kCVReturnSuccess) { fprintf(stderr, "CVPixelBufferCreate failed\n"); exit(2); }
  return pb;
}

static CVPixelBufferRef load_rgb48(const char *path, size_t w, size_t h) {
  NSData *d = [NSData dataWithContentsOfFile:@(path)];
  if (d.length != w * h * 6) { fprintf(stderr, "%s: expected %zu bytes, got %lu\n", path, w * h * 6, (unsigned long)d.length); exit(2); }
  CVPixelBufferRef pb = make_buffer(w, h, kCVPixelFormatType_64RGBAHalf);
  CVPixelBufferLockBaseAddress(pb, 0);
  uint8_t *base = CVPixelBufferGetBaseAddress(pb); size_t stride = CVPixelBufferGetBytesPerRow(pb);
  const uint16_t *src = d.bytes;
  for (size_t y = 0; y < h; y++) {
    __fp16 *row = (__fp16 *)(base + y * stride);
    for (size_t x = 0; x < w; x++) {
      for (int c = 0; c < 3; c++) row[x * 4 + c] = (__fp16)(src[(y * w + x) * 3 + c] / 65535.0f);
      row[x * 4 + 3] = (__fp16)1.0f;
    }
  }
  CVPixelBufferUnlockBaseAddress(pb, 0);
  CVBufferSetAttachment(pb, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
  CVBufferSetAttachment(pb, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
  CVBufferSetAttachment(pb, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
  return pb;
}

static void save_rgb48(CVPixelBufferRef pb, const char *path) {
  size_t w = CVPixelBufferGetWidth(pb), h = CVPixelBufferGetHeight(pb);
  OSType f = CVPixelBufferGetPixelFormatType(pb);
  fprintf(stderr, "output %zux%zu format '%c%c%c%c'\n", w, h, f >> 24, (f >> 16) & 255, (f >> 8) & 255, f & 255);
  if (f != kCVPixelFormatType_64RGBAHalf) { fprintf(stderr, "unsupported output format\n"); exit(3); }
  NSMutableData *out = [NSMutableData dataWithLength:w * h * 6]; uint16_t *dst = out.mutableBytes;
  CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
  uint8_t *base = CVPixelBufferGetBaseAddress(pb); size_t stride = CVPixelBufferGetBytesPerRow(pb);
  for (size_t y = 0; y < h; y++) {
    __fp16 *row = (__fp16 *)(base + y * stride);
    for (size_t x = 0; x < w; x++) for (int c = 0; c < 3; c++) {
      float v = row[x * 4 + c]; v = v < 0 ? 0 : v > 1 ? 1 : v;
      dst[(y * w + x) * 3 + c] = (uint16_t)lrintf(v * 65535.0f);
    }
  }
  CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
  [out writeToFile:@(path) atomically:NO];
}

#define MSG(ret, ...) ((ret (*)(__VA_ARGS__))objc_msgSend)

int main(int argc, char **argv) {
  @autoreleasepool {
    if (argc < 6) { fprintf(stderr, "usage: %s W H first.rgb48 second.rgb48 out.rgb48 [timeScale] [interpolator|split|split-batch]\n", argv[0]); return 1; }
    size_t w = atol(argv[1]), h = atol(argv[2]); float t = argc > 6 ? atof(argv[6]) : 0.5f;
    const char *api = argc > 7 ? argv[7] : "interpolator";
    if (!dlopen("/System/Library/PrivateFrameworks/FRC.framework/FRC", RTLD_NOW)) { fprintf(stderr, "dlopen FRC: %s\n", dlerror()); return 2; }
    CVPixelBufferRef a = load_rgb48(argv[3], w, h), b = load_rgb48(argv[4], w, h);
    Class FI = NSClassFromString(@"FRCFrameInterpolator");
    long usage = MSG(long, id, SEL, long, long)(FI, @selector(getUsageFromSizeWidth:height:), (long)w, (long)h);
    fprintf(stderr, "usage %ld\n", usage);
    CVPixelBufferRef result = NULL;
    NSDate *t0 = [NSDate date];
    if (!strcmp(api, "interpolator")) {
      id fi = [[FI alloc] init];
      long r = MSG(long, id, SEL, long)(fi, @selector(startSessionWithUsage:), usage);
      fprintf(stderr, "startSession -> %ld\n", r);
      Class FF = NSClassFromString(@"FRCFrame");
      id f0 = MSG(id, id, SEL, CVPixelBufferRef, CMTime)([FF alloc], @selector(initWithBuffer:presentationTimeStamp:), a, CMTimeMake(5, 24));
      id f1 = MSG(id, id, SEL, CVPixelBufferRef, CMTime)([FF alloc], @selector(initWithBuffer:presentationTimeStamp:), b, CMTimeMake(6, 24));
      NSError *err = nil;
      NSArray *frames = MSG(id, id, SEL, id, id, id, NSError **)(fi, @selector(interpolateBetweenFirstFrame:secondFrame:timeScales:withError:), f0, f1, @[@(t)], &err);
      fprintf(stderr, "interpolate -> %lu frames, error %s\n", (unsigned long)frames.count, err.description.UTF8String ?: "none");
      if (!frames.count) return 4;
      id fr = frames[0];
      result = [fr isKindOfClass:FF] ? MSG(CVPixelBufferRef, id, SEL)(fr, @selector(buffer)) : (__bridge CVPixelBufferRef)fr;
      CVPixelBufferRetain(result);
      MSG(long, id, SEL)(fi, @selector(endSession));
    } else {
      // initWithUsage: alone returned before the flow passes finished (run-to-run output changed), so
      // configure the estimator to wait for completion.
      id cfg = [[NSClassFromString(@"FRCOpticalFlowEstimatorConfiguration") alloc] init];
      MSG(void, id, SEL, long)(cfg, @selector(setMode:), usage);
      MSG(void, id, SEL, BOOL)(cfg, @selector(setWaitForCompletion:), YES);
      id fe = MSG(id, id, SEL, long, long, id)([NSClassFromString(@"FRCOpticalFlowEstimator") alloc], @selector(initWithWidth:height:configuration:), (long)w, (long)h, cfg);
      id sy = MSG(id, id, SEL, long)([NSClassFromString(@"FRCFrameSynthesizer") alloc], @selector(initWithUsage:), usage);
      size_t fw = MSG(size_t, id, SEL)(fe, @selector(flowWidth)), fh = MSG(size_t, id, SEL)(fe, @selector(flowHeight));
      fprintf(stderr, "flow size %zux%zu\n", fw, fh);
      // FRC requires flow as OneComponent16Half with the x and y planes stacked vertically (height = 2 * flowHeight).
      CVPixelBufferRef ff = make_buffer(fw, fh * 2, kCVPixelFormatType_OneComponent16Half), fb = make_buffer(fw, fh * 2, kCVPixelFormatType_OneComponent16Half);
      long r = MSG(long, id, SEL, CVPixelBufferRef, CVPixelBufferRef, CVPixelBufferRef, CVPixelBufferRef)(fe, @selector(opticalFlowsFrom:to:forwardFlow:backwardFlow:), a, b, ff, fb);
      fprintf(stderr, "opticalFlowsFrom -> %ld\n", r);
      if (!strcmp(api, "split-batch")) {
        NSError *err = nil;
        NSArray *outs = MSG(id, id, SEL, CVPixelBufferRef, CVPixelBufferRef, CVPixelBufferRef, CVPixelBufferRef, id, NSError **)(sy, @selector(synthesizeFramesFromFirstFrame:secondFrame:forwardFlow:backwardFlow:timeScales:withError:), a, b, ff, fb, @[@(t)], &err);
        fprintf(stderr, "synthesizeFrames -> %lu, error %s, class %s\n", (unsigned long)outs.count, err.description.UTF8String ?: "none", outs.count ? object_getClassName(outs[0]) : "-");
        if (!outs.count) return 4;
        result = CVPixelBufferRetain(MSG(CVPixelBufferRef, id, SEL)(outs[0], @selector(buffer)));
      } else {
        result = make_buffer(w, h, kCVPixelFormatType_64RGBAHalf);
        MSG(void, id, SEL, CVPixelBufferRef, CVPixelBufferRef, CVPixelBufferRef, CVPixelBufferRef, float, CVPixelBufferRef)(sy, @selector(synthesizeFrameFromFirstFrame:secondFrame:forwardFlow:backwardFlow:timeScale:destination:), a, b, ff, fb, t, result);
      }
      if (getenv("FRC_SYNTH_SLEEP_MS")) usleep(1000 * atoi(getenv("FRC_SYNTH_SLEEP_MS")));
      if (getenv("FRC_FLOW_OUT")) { // dump forward then backward flow: float16 planes [x rows][y rows] each
        NSMutableData *d = [NSMutableData data];
        for (int i = 0; i < 2; i++) { CVPixelBufferRef p = i ? fb : ff; CVPixelBufferLockBaseAddress(p, 1);
          for (size_t y = 0; y < fh * 2; y++) [d appendBytes:(uint8_t *)CVPixelBufferGetBaseAddress(p) + y * CVPixelBufferGetBytesPerRow(p) length:fw * 2];
          CVPixelBufferUnlockBaseAddress(p, 1); }
        [d writeToFile:@(getenv("FRC_FLOW_OUT")) atomically:NO];
      }
    }
    fprintf(stderr, "elapsed %.3f s\n", -[t0 timeIntervalSinceNow]);
    save_rgb48(result, argv[5]);
  }
  return 0;
}
