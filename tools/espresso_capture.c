// DYLD interposer that records FRC's Espresso calls and the pixel buffers bound to each network.
// Build: clang -dynamiclib -framework CoreVideo -framework CoreFoundation tools/espresso_capture.c -o libespresso_capture.dylib
//        (link against Espresso via -F/System/Library/PrivateFrameworks -framework Espresso)
// Run:   ESPRESSO_CAPTURE_DIR=/path DYLD_INSERT_LIBRARIES=libespresso_capture.dylib ./program
// After every synchronous/async execution completes, each buffer bound to that plan is written as
// <dir>/<seq>_<plan-label>_<blob>.bin (rows packed, no padding) and described in <dir>/log.jsonl.
#include <CoreVideo/CoreVideo.h>
#include <dispatch/dispatch.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <pthread.h>

typedef struct { void *plan; int index; } espresso_network_t;
extern int espresso_plan_add_network(void *plan, const char *path, uint64_t storage, espresso_network_t *net);
extern int espresso_network_select_configuration(espresso_network_t net, const char *cfg);
extern int espresso_network_bind_direct_cvpixelbuffer(espresso_network_t net, const char *blob, CVPixelBufferRef pb);
extern int espresso_network_bind_cvpixelbuffer(espresso_network_t net, const char *blob, int mode, CVPixelBufferRef pb, void *a, void *b, void *c, void *d);
extern int espresso_plan_execute_sync(void *plan);
// Observed on macOS 26.5: espresso_plan_submit(plan, queue, block) tail-calls
// espresso_plan_submit_with_args(plan, queue, 0, 0, block). The completion block's argument
// layout is not recovered; two register-sized arguments are forwarded unchanged.
typedef void (^completion_t)(uint64_t, uint64_t);
extern int espresso_plan_submit(void *plan, dispatch_queue_t q, completion_t done);
extern int espresso_create_context(int engine, int device);

#define MAXB 16
typedef struct { void *plan; char name[96]; char cfg[64]; int nb; char blob[MAXB][32]; CVPixelBufferRef pb[MAXB]; } plan_rec;
static plan_rec plans[64]; static int nplans; static int seq; static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static plan_rec *find(void *p) { for (int i = 0; i < nplans; i++) if (plans[i].plan == p) return &plans[i];
  if (nplans == 64) abort(); plans[nplans].plan = p; return &plans[nplans++]; }
static const char *dir(void) { const char *d = getenv("ESPRESSO_CAPTURE_DIR"); return d ? d : "."; }
static void logline(const char *s) { char p[1024]; snprintf(p, sizeof p, "%s/log.jsonl", dir()); FILE *f = fopen(p, "a"); fputs(s, f); fputc('\n', f); fclose(f); }

static void record_bind(espresso_network_t net, const char *blob, CVPixelBufferRef pb) {
  pthread_mutex_lock(&mu); plan_rec *r = find(net.plan); int i;
  for (i = 0; i < r->nb; i++) if (!strcmp(r->blob[i], blob)) break;
  if (i == r->nb) { if (r->nb == MAXB) abort(); r->nb++; snprintf(r->blob[i], 32, "%s", blob); } else if (r->pb[i]) CVPixelBufferRelease(r->pb[i]);
  r->pb[i] = CVPixelBufferRetain(pb); pthread_mutex_unlock(&mu);
}
// Bindings are snapshotted when a plan is submitted: FRC runs the forward and backward passes of one
// plan concurrently and rebinds it before the first pass completes.
static plan_rec *snapshot(void *plan) {
  pthread_mutex_lock(&mu); plan_rec *r = malloc(sizeof *r); *r = *find(plan);
  for (int i = 0; i < r->nb; i++) CVPixelBufferRetain(r->pb[i]);
  pthread_mutex_unlock(&mu); return r;
}
static void dump_plan(plan_rec *r, const char *how) {
  pthread_mutex_lock(&mu); int s = seq++;
  for (int i = 0; i < r->nb; i++) {
    CVPixelBufferRef pb = r->pb[i]; size_t w = CVPixelBufferGetWidth(pb), h = CVPixelBufferGetHeight(pb); OSType f = CVPixelBufferGetPixelFormatType(pb);
    size_t bpp = f == kCVPixelFormatType_OneComponent16Half ? 2 : f == kCVPixelFormatType_TwoComponent16Half ? 4 : f == kCVPixelFormatType_64RGBAHalf ? 8 : 0;
    char fn[512], line[1024]; snprintf(fn, sizeof fn, "%s/%03d_%s_%s.bin", dir(), s, r->name, r->blob[i]);
    CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly); FILE *o = fopen(fn, "wb");
    uint8_t *base = CVPixelBufferGetBaseAddress(pb); size_t bpr = CVPixelBufferGetBytesPerRow(pb);
    for (size_t y = 0; y < h && bpp; y++) fwrite(base + y * bpr, 1, w * bpp, o);
    fclose(o); CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
    snprintf(line, sizeof line, "{\"seq\":%d,\"via\":\"%s\",\"net\":\"%s\",\"configuration\":\"%s\",\"blob\":\"%s\",\"width\":%zu,\"height\":%zu,\"format\":\"%c%c%c%c\",\"file\":\"%s\"}",
             s, how, r->name, r->cfg, r->blob[i], w, h, f >> 24, (f >> 16) & 255, (f >> 8) & 255, f & 255, strrchr(fn, '/') + 1);
    logline(line); CVPixelBufferRelease(pb);
  }
  pthread_mutex_unlock(&mu); free(r);
}

static int my_create_context(int engine, int device) { char l[128]; snprintf(l, sizeof l, "{\"create_context\":{\"engine\":%d,\"device\":%d}}", engine, device); logline(l); return espresso_create_context(engine, device); }
static int my_add_network(void *plan, const char *path, uint64_t storage, espresso_network_t *net) {
  int rc = espresso_plan_add_network(plan, path, storage, net);
  pthread_mutex_lock(&mu); plan_rec *r = find(plan); const char *b = strrchr(path, '/'); snprintf(r->name, sizeof r->name, "%s", b ? b + 1 : path);
  char *dot = strstr(r->name, ".espresso.net"); if (dot) *dot = 0; pthread_mutex_unlock(&mu);
  char l[1024]; snprintf(l, sizeof l, "{\"add_network\":{\"path\":\"%s\",\"storage\":\"0x%llx\",\"rc\":%d}}", path, (unsigned long long)storage, rc); logline(l); return rc;
}
static int my_select(espresso_network_t net, const char *cfg) { pthread_mutex_lock(&mu); snprintf(find(net.plan)->cfg, 64, "%s", cfg); pthread_mutex_unlock(&mu); return espresso_network_select_configuration(net, cfg); }
static int my_bind_direct(espresso_network_t net, const char *blob, CVPixelBufferRef pb) { record_bind(net, blob, pb); return espresso_network_bind_direct_cvpixelbuffer(net, blob, pb); }
static int my_bind(espresso_network_t net, const char *blob, int mode, CVPixelBufferRef pb, void *a, void *b, void *c, void *d) { record_bind(net, blob, pb); return espresso_network_bind_cvpixelbuffer(net, blob, mode, pb, a, b, c, d); }
static int my_exec(void *plan) { plan_rec *r = snapshot(plan); int rc = espresso_plan_execute_sync(plan); dump_plan(r, "execute_sync"); return rc; }
static int my_submit(void *plan, dispatch_queue_t q, completion_t done) {
  plan_rec *r = snapshot(plan);
  return espresso_plan_submit(plan, q, ^(uint64_t a, uint64_t b) { dump_plan(r, "submit"); if (done) done(a, b); });
}

__attribute__((used)) static struct { const void *rep, *orig; } interposers[] __attribute__((section("__DATA,__interpose"))) = {
  {(void *)my_create_context, (void *)espresso_create_context},
  {(void *)my_add_network, (void *)espresso_plan_add_network},
  {(void *)my_select, (void *)espresso_network_select_configuration},
  {(void *)my_bind_direct, (void *)espresso_network_bind_direct_cvpixelbuffer},
  {(void *)my_bind, (void *)espresso_network_bind_cvpixelbuffer},
  {(void *)my_exec, (void *)espresso_plan_execute_sync},
  {(void *)my_submit, (void *)espresso_plan_submit},
};
