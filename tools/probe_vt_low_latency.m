// Synthetic 640x360 NV12 midpoint inference for bounded runtime sampling.
// Build with Foundation, VideoToolbox, CoreVideo and CoreMedia frameworks, ARC.
#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>
#import <VideoToolbox/VTFrameProcessor_LowLatencyFrameInterpolation.h>
#import <CommonCrypto/CommonDigest.h>
#include <unistd.h>

static CVPixelBufferRef makeBuffer(NSDictionary *attributes, int offset) {
    CVPixelBufferRef buffer = NULL;
    CVReturn status = CVPixelBufferCreate(kCFAllocatorDefault, 640, 360,
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
        (__bridge CFDictionaryRef)attributes, &buffer);
    if (status != kCVReturnSuccess) return NULL;
    CVPixelBufferLockBaseAddress(buffer, 0);
    for (size_t plane = 0; plane < 2; plane++) {
        uint8_t *base = CVPixelBufferGetBaseAddressOfPlane(buffer, plane);
        size_t stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane);
        size_t height = CVPixelBufferGetHeightOfPlane(buffer, plane);
        memset(base, plane ? 128 : 32, stride * height);
        if (!plane) {
            for (size_t y = 90; y < 240; y++) {
                for (size_t x = 100 + offset; x < 220 + offset; x++) base[y * stride + x] = 200;
            }
        }
    }
    CVPixelBufferUnlockBaseAddress(buffer, 0);
    CVPixelBufferFillExtendedPixels(buffer);
    CVBufferSetAttachment(buffer, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
    CVBufferSetAttachment(buffer, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
    CVBufferSetAttachment(buffer, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
    return buffer;
}

int main(void) {
    @autoreleasepool {
        VTLowLatencyFrameInterpolationConfiguration *config = [[VTLowLatencyFrameInterpolationConfiguration alloc]
            initWithFrameWidth:640 frameHeight:360 numberOfInterpolatedFrames:1];
        if (!config) { fprintf(stderr,"Configuration rejected\n"); return 1; }
        VTFrameProcessor *processor = [[VTFrameProcessor alloc] init];
        NSError *error = nil;
        if (![processor startSessionWithConfiguration:config error:&error]) {
            fprintf(stderr,"Session failed: %s\n",error.description.UTF8String); return 2;
        }
        CVPixelBufferRef previous = makeBuffer(config.sourcePixelBufferAttributes, 0);
        CVPixelBufferRef current = makeBuffer(config.sourcePixelBufferAttributes, 16);
        CVPixelBufferRef destination = makeBuffer(config.destinationPixelBufferAttributes, 0);
        if (!previous || !current || !destination) { fprintf(stderr,"Buffer allocation failed\n"); return 3; }
        fprintf(stderr,"READY pid=%d\n",getpid()); fflush(stderr);
        sleep(1); // Allows an external sampler to attach before the bounded loop.
        NSInteger count = 0;
        NSTimeInterval start = NSProcessInfo.processInfo.systemUptime;
        do {
            @autoreleasepool {
                VTFrameProcessorFrame *a = [[VTFrameProcessorFrame alloc] initWithBuffer:previous presentationTimeStamp:CMTimeMake(count,24)];
                VTFrameProcessorFrame *b = [[VTFrameProcessorFrame alloc] initWithBuffer:current presentationTimeStamp:CMTimeMake(count+1,24)];
                VTFrameProcessorFrame *o = [[VTFrameProcessorFrame alloc] initWithBuffer:destination presentationTimeStamp:CMTimeMake(count*2+1,48)];
                VTLowLatencyFrameInterpolationParameters *params = [[VTLowLatencyFrameInterpolationParameters alloc]
                    initWithSourceFrame:b previousFrame:a interpolationPhase:@[@0.5] destinationFrames:@[o]];
                if (!params || ![processor processWithParameters:params error:&error]) {
                    fprintf(stderr,"Process failed: %s\n",error.description.UTF8String); return 4;
                }
                count++;
            }
        } while (NSProcessInfo.processInfo.systemUptime-start < 6.0 && count < 2000);
        [processor endSession];
        CVPixelBufferLockBaseAddress(destination,kCVPixelBufferLock_ReadOnly);
        CC_SHA256_CTX ctx; CC_SHA256_Init(&ctx);
        uint8_t *luma = CVPixelBufferGetBaseAddressOfPlane(destination,0);
        size_t stride = CVPixelBufferGetBytesPerRowOfPlane(destination,0);
        uint8_t minimum = 255, maximum = 0;
        for (size_t y=0;y<360;y++) {
            CC_SHA256_Update(&ctx,luma+y*stride,640);
            for (size_t x=0;x<640;x++) { uint8_t v=luma[y*stride+x]; minimum=MIN(minimum,v); maximum=MAX(maximum,v); }
        }
        uint8_t digest[CC_SHA256_DIGEST_LENGTH]; CC_SHA256_Final(digest,&ctx);
        NSMutableString *hex=[NSMutableString string]; for (int i=0;i<CC_SHA256_DIGEST_LENGTH;i++) [hex appendFormat:@"%02x",digest[i]];
        uint8_t midpointPixel = luma[150*stride+108];
        CVPixelBufferUnlockBaseAddress(destination,kCVPixelBufferLock_ReadOnly);
        NSDictionary *result=@{@"scope":@"Repeated synthetic two-frame midpoint requests for sampling; not a latency benchmark or image-quality validation.",
            @"os":NSProcessInfo.processInfo.operatingSystemVersionString,@"successful_requests":@(count),
            @"width":@640,@"height":@360,@"format":@"420v",@"phase":@0.5,
            @"session_started":@YES,@"all_requests_succeeded":@YES,
            @"output_luma_sha256":hex,@"output_luma_min":@(minimum),@"output_luma_max":@(maximum),
            @"output_luma_at_x108_y150":@(midpointPixel)};
        NSData *data=[NSJSONSerialization dataWithJSONObject:result options:NSJSONWritingPrettyPrinted|NSJSONWritingSortedKeys error:&error];
        if (!data) return 5;
        fwrite(data.bytes,1,data.length,stdout); puts("");
        CVPixelBufferRelease(previous); CVPixelBufferRelease(current); CVPixelBufferRelease(destination);
    }
    return 0;
}
