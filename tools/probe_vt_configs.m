// Public API inventory; configuration acceptance does not prove inference support.
// Build: clang -fobjc-arc -framework Foundation -framework VideoToolbox
//        -framework CoreVideo -framework CoreMedia tools/probe_vt_configs.m -o probe
#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>
#import <VideoToolbox/VTFrameProcessor_LowLatencyFrameInterpolation.h>

static NSArray *formats(NSArray<NSNumber *> *values) {
    NSMutableArray *result = [NSMutableArray array];
    for (NSNumber *value in values) {
        uint32_t n = value.unsignedIntValue;
        char chars[] = {(char)(n >> 24), (char)(n >> 16), (char)(n >> 8), (char)n, 0};
        NSString *fourcc = [[NSString alloc] initWithBytes:chars length:4 encoding:NSASCIIStringEncoding];
        [result addObject:@{@"value":value, @"fourcc":fourcc ?: @"non-ASCII"}];
    }
    return result;
}

static NSDictionary *describe(id cfg) {
    if (!cfg) return @{@"configuration_accepted":@NO};
    return @{@"configuration_accepted":@YES,
             @"source_attributes":[cfg sourcePixelBufferAttributes],
             @"destination_attributes":[cfg destinationPixelBufferAttributes],
             @"formats":formats([cfg frameSupportedPixelFormats])};
}

int main(void) {
    @autoreleasepool {
        NSMutableDictionary *result = [NSMutableDictionary dictionary];
        result[@"scope"] = @"Public configuration queries only; no processing sessions or inference requests.";
        result[@"os"] = NSProcessInfo.processInfo.operatingSystemVersionString;
        result[@"dimensions"] = @[@640, @360];
        NSMutableArray *revisions = [NSMutableArray array];
        [VTFrameRateConversionConfiguration.supportedRevisions enumerateIndexesUsingBlock:^(NSUInteger index, BOOL *stop) {
            [revisions addObject:@(index)];
        }];
        NSMutableArray *configs = [NSMutableArray array];
        for (NSNumber *revision in revisions) {
            for (NSInteger quality = 1; quality <= 2; quality++) {
                VTFrameRateConversionConfiguration *cfg = [[VTFrameRateConversionConfiguration alloc]
                    initWithFrameWidth:640 frameHeight:360 usePrecomputedFlow:NO
                    qualityPrioritization:quality revision:revision.integerValue];
                NSMutableDictionary *row = [describe(cfg) mutableCopy];
                row[@"quality"] = @(quality); row[@"revision"] = revision;
                [configs addObject:row];
            }
        }
        result[@"frame_rate_conversion"] = @{@"supported":@(VTFrameRateConversionConfiguration.isSupported),
            @"default_revision":@(VTFrameRateConversionConfiguration.defaultRevision),
            @"supported_revisions":revisions, @"configurations":configs};
        NSMutableArray *low = [NSMutableArray array];
        for (NSInteger level = 1; level <= 2; level++) {
            VTLowLatencyFrameInterpolationConfiguration *cfg = [[VTLowLatencyFrameInterpolationConfiguration alloc]
                initWithFrameWidth:640 frameHeight:360 numberOfInterpolatedFrames:level];
            NSMutableDictionary *row = [describe(cfg) mutableCopy];
            row[@"requested_temporal_level"] = @(level);
            if (cfg) { row[@"reported_number_of_interpolated_frames"] = @(cfg.numberOfInterpolatedFrames);
                row[@"spatial_scale_factor"] = @(cfg.spatialScaleFactor); }
            [low addObject:row];
        }
        VTLowLatencyFrameInterpolationConfiguration *spatial = [[VTLowLatencyFrameInterpolationConfiguration alloc]
            initWithFrameWidth:640 frameHeight:360 spatialScaleFactor:2];
        result[@"low_latency"] = @{@"supported":@(VTLowLatencyFrameInterpolationConfiguration.isSupported),
            @"temporal_configurations":low, @"spatial_2x_configuration":describe(spatial)};
        NSError *error = nil;
        NSData *data = [NSJSONSerialization dataWithJSONObject:result options:NSJSONWritingPrettyPrinted|NSJSONWritingSortedKeys error:&error];
        if (!data) { fprintf(stderr, "%s\n", error.description.UTF8String); return 1; }
        fwrite(data.bytes, 1, data.length, stdout); puts("");
    }
    return 0;
}
