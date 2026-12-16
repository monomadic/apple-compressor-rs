// In-process stress of FRCOpticalFlowEstimator + FRCFrameSynthesizer (private FRC.framework API, macOS 26.5).
// One estimator/synthesizer, N iterations of the same pair; prints every iteration whose MAE (16-bit units)
// against ref.rgb48 exceeds 2 and counts gross failures (MAE > 100).
// usage: frc_split_stress W H a.rgb48 b.rgb48 ref.rgb48 N batch|single none|queue|nopipe [decoy]
//   queue  : after each synthesis, commit an empty command buffer on the synthesizer's _commandQueue and wait
//   nopipe : -[Synthesis setFramePipeline:NO] before the first call
//   decoy  : on odd iterations estimate the reversed pair first (changes estimator state between calls)
// env: NEW_EST=1 / NEW_SYN=1 recreate the estimator / synthesizer every iteration; NO_TF=1 disables the
//   synthesis temporal filter (breaks output); DIRTY=n fills n 8 MiB Metal buffers + textures with junk first.
// build: clang -O2 -fobjc-arc -framework Foundation -framework CoreVideo -framework Metal frc_split_stress.m -o frc_split_stress
#import <Foundation/Foundation.h>
#import <CoreVideo/CoreVideo.h>
#import <Metal/Metal.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <dlfcn.h>
#define MSG(ret, ...) ((ret (*)(__VA_ARGS__))objc_msgSend)
static id ivar(id o,const char*n){Ivar v=class_getInstanceVariable(object_getClass(o),n);return v?object_getIvar(o,v):nil;}
static CVPixelBufferRef mk(size_t w,size_t h,OSType f){NSDictionary*a=@{(id)kCVPixelBufferIOSurfacePropertiesKey:@{},(id)kCVPixelBufferMetalCompatibilityKey:@YES};CVPixelBufferRef p;CVPixelBufferCreate(NULL,w,h,f,(__bridge CFDictionaryRef)a,&p);return p;}
static NSData *rd(const char*p){return [NSData dataWithContentsOfFile:@(p)];}
static CVPixelBufferRef load(NSData*d,size_t w,size_t h){CVPixelBufferRef pb=mk(w,h,kCVPixelFormatType_64RGBAHalf);CVPixelBufferLockBaseAddress(pb,0);uint8_t*b=CVPixelBufferGetBaseAddress(pb);size_t s=CVPixelBufferGetBytesPerRow(pb);const uint16_t*src=d.bytes;
 for(size_t y=0;y<h;y++){__fp16*r=(__fp16*)(b+y*s);for(size_t x=0;x<w;x++){for(int c=0;c<3;c++)r[x*4+c]=(__fp16)(src[(y*w+x)*3+c]/65535.0f);r[x*4+3]=1;}}CVPixelBufferUnlockBaseAddress(pb,0);
 CVBufferSetAttachment(pb,kCVImageBufferColorPrimariesKey,kCVImageBufferColorPrimaries_ITU_R_709_2,kCVAttachmentMode_ShouldPropagate);CVBufferSetAttachment(pb,kCVImageBufferTransferFunctionKey,kCVImageBufferTransferFunction_ITU_R_709_2,kCVAttachmentMode_ShouldPropagate);CVBufferSetAttachment(pb,kCVImageBufferYCbCrMatrixKey,kCVImageBufferYCbCrMatrix_ITU_R_709_2,kCVAttachmentMode_ShouldPropagate);return pb;}
static double mae(CVPixelBufferRef pb,NSData*ref,size_t w,size_t h){CVPixelBufferLockBaseAddress(pb,1);uint8_t*b=CVPixelBufferGetBaseAddress(pb);size_t s=CVPixelBufferGetBytesPerRow(pb);const uint16_t*r=ref.bytes;double acc=0;
 for(size_t y=0;y<h;y++){__fp16*row=(__fp16*)(b+y*s);for(size_t x=0;x<w;x++)for(int c=0;c<3;c++){float v=row[x*4+c];v=v<0?0:v>1?1:v;acc+=fabs(lrintf(v*65535.f)-(double)r[(y*w+x)*3+c]);}}CVPixelBufferUnlockBaseAddress(pb,1);return acc/(w*h*3);}
int main(int argc,char**argv){@autoreleasepool{
 size_t w=atol(argv[1]),h=atol(argv[2]);int n=atoi(argv[6]);const char*api=argv[7],*fix=argv[8];int decoy=argc>9;
 dlopen("/System/Library/PrivateFrameworks/FRC.framework/FRC",RTLD_NOW);
 CVPixelBufferRef a=load(rd(argv[3]),w,h),b=load(rd(argv[4]),w,h);NSData*ref=rd(argv[5]);
 long usage=MSG(long,id,SEL,long,long)(NSClassFromString(@"FRCFrameInterpolator"),@selector(getUsageFromSizeWidth:height:),w,h);
 id cfg=[[NSClassFromString(@"FRCOpticalFlowEstimatorConfiguration") alloc] init];MSG(void,id,SEL,long)(cfg,@selector(setMode:),usage);MSG(void,id,SEL,BOOL)(cfg,@selector(setWaitForCompletion:),YES);
 id fe=MSG(id,id,SEL,long,long,id)([NSClassFromString(@"FRCOpticalFlowEstimator") alloc],@selector(initWithWidth:height:configuration:),w,h,cfg);
 if(getenv("DIRTY")){id<MTLDevice>dev=MTLCreateSystemDefaultDevice();int cnt=atoi(getenv("DIRTY"));NSMutableArray*keep=[NSMutableArray array];
  for(int k=0;k<cnt;k++){id<MTLBuffer> bb=[dev newBufferWithLength:8<<20 options:MTLResourceStorageModeShared];memset(bb.contents,0x3c+(k&7),8<<20);[keep addObject:bb];
   MTLTextureDescriptor*td=[MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA16Float width:w height:h mipmapped:NO];td.storageMode=MTLStorageModePrivate;td.usage=MTLTextureUsageShaderRead|MTLTextureUsageShaderWrite;
   id<MTLTexture>t=[dev newTextureWithDescriptor:td];id<MTLCommandQueue>q=[dev newCommandQueue];id<MTLCommandBuffer>cb=[q commandBuffer];id<MTLBlitCommandEncoder>bl=[cb blitCommandEncoder];
   [bl copyFromBuffer:bb sourceOffset:0 sourceBytesPerRow:w*8 sourceBytesPerImage:w*8*h sourceSize:MTLSizeMake(w,h,1) toTexture:t destinationSlice:0 destinationLevel:0 destinationOrigin:MTLOriginMake(0,0,0)];[bl endEncoding];[cb commit];[cb waitUntilCompleted];[keep addObject:t];}
  [keep removeAllObjects];fprintf(stderr,"dirtied %d\n",cnt);}
 id sy=MSG(id,id,SEL,long)([NSClassFromString(@"FRCFrameSynthesizer") alloc],@selector(initWithUsage:),usage);
 id syn=ivar(sy,"_synthesis"); if(strstr(fix,"nopipe"))MSG(void,id,SEL,BOOL)(syn,@selector(setFramePipeline:),NO);
 const char*ks[]={"framePipeline","temporalFiltering","frameSyncRequired","linearSplatting","useFusedKernel","twoLayerFlowSplatting","twoLayerQuarterSizeDC","useFlowConsistencyMap"};for(int k=0;k<8;k++)printf("%s=%d ",ks[k],(int)MSG(BOOL,id,SEL)(syn,sel_registerName(ks[k])));printf("\n");
 if(getenv("NO_TF"))MSG(void,id,SEL,BOOL)(syn,@selector(setTemporalFiltering:),NO);
 size_t fw=MSG(size_t,id,SEL)(fe,@selector(flowWidth)),fh=MSG(size_t,id,SEL)(fe,@selector(flowHeight));
 CVPixelBufferRef ff=mk(fw,fh*2,kCVPixelFormatType_OneComponent16Half),fb=mk(fw,fh*2,kCVPixelFormatType_OneComponent16Half);
 CVPixelBufferRef dst=mk(w,h,kCVPixelFormatType_64RGBAHalf);
 int bad=0;double worst=0;NSDate*t0=[NSDate date];
 for(int i=0;i<n;i++){@autoreleasepool{
  if(i&&getenv("NEW_EST"))fe=MSG(id,id,SEL,long,long,id)([NSClassFromString(@"FRCOpticalFlowEstimator") alloc],@selector(initWithWidth:height:configuration:),w,h,cfg);
  if(i&&getenv("NEW_SYN"))sy=MSG(id,id,SEL,long)([NSClassFromString(@"FRCFrameSynthesizer") alloc],@selector(initWithUsage:),usage);
  if(decoy&&(i&1)){MSG(long,id,SEL,CVPixelBufferRef,CVPixelBufferRef,CVPixelBufferRef,CVPixelBufferRef)(fe,@selector(opticalFlowsFrom:to:forwardFlow:backwardFlow:),b,a,ff,fb);}
  MSG(long,id,SEL,CVPixelBufferRef,CVPixelBufferRef,CVPixelBufferRef,CVPixelBufferRef)(fe,@selector(opticalFlowsFrom:to:forwardFlow:backwardFlow:),a,b,ff,fb);
  CVPixelBufferRef out;
  if(!strcmp(api,"batch")){NSError*e=nil;NSArray*o=MSG(id,id,SEL,CVPixelBufferRef,CVPixelBufferRef,CVPixelBufferRef,CVPixelBufferRef,id,NSError**)(sy,@selector(synthesizeFramesFromFirstFrame:secondFrame:forwardFlow:backwardFlow:timeScales:withError:),a,b,ff,fb,@[@0.5f],&e);out=CVPixelBufferRetain(MSG(CVPixelBufferRef,id,SEL)(o[0],@selector(buffer)));}
  else{MSG(void,id,SEL,CVPixelBufferRef,CVPixelBufferRef,CVPixelBufferRef,CVPixelBufferRef,float,CVPixelBufferRef)(sy,@selector(synthesizeFrameFromFirstFrame:secondFrame:forwardFlow:backwardFlow:timeScale:destination:),a,b,ff,fb,0.5f,dst);out=CVPixelBufferRetain(dst);}
  if(strstr(fix,"queue")){id<MTLCommandQueue>q=ivar(sy,"_commandQueue");id<MTLCommandBuffer>cb=[q commandBuffer];[cb commit];[cb waitUntilCompleted];}
  double m=mae(out,ref,w,h);CVPixelBufferRelease(out);if(m>worst)worst=m;if(m>2)printf("iter %d mae %.3f\n",i,m);if(m>100)bad++;
 }}
 printf("api=%s fix=%s decoy=%d n=%d bad=%d worst=%.3f per_iter=%.1fms\n",api,fix,decoy,n,bad,worst,-[t0 timeIntervalSinceNow]*1000/n);}}
