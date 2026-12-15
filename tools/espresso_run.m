// Load one Espresso graph (.espresso.net) with the private Espresso C API and execute it once.
// Usage:
//   espresso_run [--engine N] [--repeat N] NET.espresso.net CONFIGURATION BINDING...
//   BINDING = in:BLOB=FILE:WIDTHxHEIGHT:FORMAT  or  out:BLOB=FILE:WIDTHxHEIGHT:FORMAT
//   FORMAT  = L00h (OneComponent16Half, channels stacked vertically) or 2C0h (TwoComponent16Half)
// Files are packed rows without padding, matching tools/espresso_capture.c dumps.
// The call sequence mirrors what FRC.framework was observed to do on macOS 26.5 (25F71):
//   espresso_create_context(10007, -1) -> espresso_create_plan(ctx, 0) ->
//   espresso_plan_add_network(plan, path, 0x10010, &net) -> espresso_network_select_configuration ->
//   espresso_plan_build -> espresso_network_bind_direct_cvpixelbuffer (each blob) -> execute.
// These signatures are inferred from register traces, not from a published header.
#import <Foundation/Foundation.h>
#import <CoreVideo/CoreVideo.h>
#include <mach/mach_time.h>

typedef struct { void *plan; int index; } espresso_network_t;
extern void *espresso_create_context(int engine, int device);
extern void *espresso_create_plan(void *ctx, int flags);
extern int espresso_plan_add_network(void *plan, const char *path, uint64_t storage, espresso_network_t *net);
extern int espresso_network_select_configuration(espresso_network_t net, const char *cfg);
extern int espresso_plan_build(void *plan);
extern int espresso_network_bind_direct_cvpixelbuffer(espresso_network_t net, const char *blob, CVPixelBufferRef pb);
extern int espresso_plan_execute_sync(void *plan);
extern int espresso_plan_destroy(void *plan);
extern int espresso_context_destroy(void *ctx);

static OSType fourcc(const char *s) { return ((OSType)s[0] << 24) | ((OSType)s[1] << 16) | ((OSType)s[2] << 8) | (OSType)s[3]; }
static size_t bpp(OSType f) { return f == kCVPixelFormatType_OneComponent16Half ? 2 : f == kCVPixelFormatType_TwoComponent16Half ? 4 : 0; }

int main(int argc, char **argv) {
  @autoreleasepool {
    int engine = 10007, repeat = 1, a = 1;
    while (a < argc && !strncmp(argv[a], "--", 2)) {
      if (!strcmp(argv[a], "--engine")) engine = atoi(argv[++a]);
      else if (!strcmp(argv[a], "--repeat")) repeat = atoi(argv[++a]);
      a++;
    }
    if (argc - a < 3) { fprintf(stderr, "usage: %s [--engine N] [--repeat N] NET CONFIG in|out:BLOB=FILE:WxH:FMT...\n", argv[0]); return 1; }
    const char *path = argv[a++], *cfg = argv[a++];
    void *ctx = espresso_create_context(engine, -1);
    if (!ctx) { fprintf(stderr, "espresso_create_context(%d) failed\n", engine); return 2; }
    void *plan = espresso_create_plan(ctx, 0);
    espresso_network_t net = {0};
    uint64_t t0 = mach_absolute_time();
    int rc = espresso_plan_add_network(plan, path, 0x10010, &net);
    fprintf(stderr, "add_network rc=%d\n", rc); if (rc) return 3;
    rc = espresso_network_select_configuration(net, cfg); fprintf(stderr, "select_configuration(%s) rc=%d\n", cfg, rc); if (rc) return 3;
    rc = espresso_plan_build(plan); fprintf(stderr, "plan_build rc=%d\n", rc); if (rc) return 3;
    mach_timebase_info_data_t tb; mach_timebase_info(&tb);
    fprintf(stderr, "load+build %.1f ms\n", (mach_absolute_time() - t0) * tb.numer / tb.denom / 1e6);
    int n = argc - a; CVPixelBufferRef pbs[32]; const char *files[32]; int outs[32];
    for (int i = 0; i < n; i++) {
      char spec[1024]; snprintf(spec, sizeof spec, "%s", argv[a + i]);
      char *colon = strchr(spec, ':'), *eq = strchr(spec, '='); *colon = 0; *eq = 0;
      outs[i] = !strcmp(spec, "out");
      char *blob = colon + 1, *file = eq + 1, *dims = strchr(file, ':'); *dims++ = 0; char *fmt = strchr(dims, ':'); *fmt++ = 0;
      size_t w = strtoul(dims, NULL, 10), h = strtoul(strchr(dims, 'x') + 1, NULL, 10); OSType f = fourcc(fmt);
      NSDictionary *attrs = @{(id)kCVPixelBufferIOSurfacePropertiesKey: @{}};
      if (CVPixelBufferCreate(NULL, w, h, f, (__bridge CFDictionaryRef)attrs, &pbs[i])) { fprintf(stderr, "CVPixelBufferCreate %s\n", argv[a + i]); return 4; }
      files[i] = strdup(file);
      if (!outs[i]) {
        NSData *d = [NSData dataWithContentsOfFile:@(file)];
        if (d.length != w * h * bpp(f)) { fprintf(stderr, "%s: size %lu != %zu\n", file, (unsigned long)d.length, w * h * bpp(f)); return 4; }
        CVPixelBufferLockBaseAddress(pbs[i], 0);
        for (size_t y = 0; y < h; y++) memcpy((uint8_t *)CVPixelBufferGetBaseAddress(pbs[i]) + y * CVPixelBufferGetBytesPerRow(pbs[i]), (const uint8_t *)d.bytes + y * w * bpp(f), w * bpp(f));
        CVPixelBufferUnlockBaseAddress(pbs[i], 0);
      }
      rc = espresso_network_bind_direct_cvpixelbuffer(net, blob, pbs[i]);
      fprintf(stderr, "bind %s %s %zux%zu %s rc=%d\n", outs[i] ? "out" : "in", blob, w, h, fmt, rc); if (rc) return 5;
    }
    for (int r = 0; r < repeat; r++) {
      uint64_t s = mach_absolute_time(); rc = espresso_plan_execute_sync(plan);
      fprintf(stderr, "execute_sync rc=%d %.2f ms\n", rc, (mach_absolute_time() - s) * tb.numer / tb.denom / 1e6); if (rc) return 6;
    }
    for (int i = 0; i < n; i++) if (outs[i]) {
      size_t w = CVPixelBufferGetWidth(pbs[i]), h = CVPixelBufferGetHeight(pbs[i]), b = bpp(CVPixelBufferGetPixelFormatType(pbs[i]));
      NSMutableData *d = [NSMutableData dataWithLength:w * h * b];
      CVPixelBufferLockBaseAddress(pbs[i], kCVPixelBufferLock_ReadOnly);
      for (size_t y = 0; y < h; y++) memcpy((uint8_t *)d.mutableBytes + y * w * b, (uint8_t *)CVPixelBufferGetBaseAddress(pbs[i]) + y * CVPixelBufferGetBytesPerRow(pbs[i]), w * b);
      CVPixelBufferUnlockBaseAddress(pbs[i], kCVPixelBufferLock_ReadOnly);
      [d writeToFile:@(files[i]) atomically:NO];
    }
    espresso_plan_destroy(plan); espresso_context_destroy(ctx);
  }
  return 0;
}
