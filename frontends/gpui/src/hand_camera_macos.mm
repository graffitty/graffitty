// Hand Gestures' webcam: BGRA frames from the user's camera, delivered on a
// private serial queue to graffitty_gpui_hand_camera_frame (hand_camera.rs).

#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>

extern "C" void graffitty_gpui_hand_camera_frame(const void *context, const uint8_t *bgra,
                                                 int32_t width, int32_t height, int32_t stride);
extern "C" void graffitty_gpui_hand_camera_state(const void *context, int32_t state);

// Keep in step with Shared::native_state in hand_camera.rs.
enum : int32_t { kWaiting = 1, kDenied = 2, kNoCamera = 3, kFailed = 4, kNoUsageDescription = 5 };

@interface GraffittyGpuiHandCamera : NSObject <AVCaptureVideoDataOutputSampleBufferDelegate>
@end

@implementation GraffittyGpuiHandCamera {
  const void *_context;
  dispatch_queue_t _queue;
  AVCaptureSession *_session;
  // Read and written on _queue only.
  BOOL _closed;
}

- (instancetype)initWithContext:(const void *)context {
  if ((self = [super init])) {
    _context = context;
    _queue = dispatch_queue_create("graffitty.hand-camera", DISPATCH_QUEUE_SERIAL);
  }
  return self;
}

// Asking for access without a usage string terminates the process, so a
// build without one reports it instead of asking.
+ (BOOL)hasUsageDescription {
  id text = [NSBundle.mainBundle objectForInfoDictionaryKey:@"NSCameraUsageDescription"];
  return [text isKindOfClass:NSString.class] && [(NSString *)text length] > 0;
}

// Every state report runs on _queue, after close no more.
- (void)report:(int32_t)state {
  dispatch_async(_queue, ^{
    if (!self->_closed) graffitty_gpui_hand_camera_state(self->_context, state);
  });
}

- (void)open {
  AVAuthorizationStatus status = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
  if (status == AVAuthorizationStatusAuthorized) {
    dispatch_async(_queue, ^{ [self startSession]; });
  } else if (status == AVAuthorizationStatusNotDetermined) {
    if (![GraffittyGpuiHandCamera hasUsageDescription]) {
      [self report:kNoUsageDescription];
      return;
    }
    [self report:kWaiting];
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo
                             completionHandler:^(BOOL granted) {
                               dispatch_async(self->_queue, ^{
                                 if (self->_closed) return;
                                 if (granted) [self startSession];
                                 else graffitty_gpui_hand_camera_state(self->_context, kDenied);
                               });
                             }];
  } else {
    // Denied, or restricted by a profile.
    [self report:kDenied];
  }
}

// The system default can be a virtual camera (OBS, for one) that shows a
// placeholder, not the user. Prefer the built-in camera, then a real external
// one, then whatever is left.
+ (AVCaptureDevice *)pickCamera {
  NSMutableArray<AVCaptureDeviceType> *types =
      [NSMutableArray arrayWithObject:AVCaptureDeviceTypeBuiltInWideAngleCamera];
  if (@available(macOS 14.0, *)) {
    [types addObject:AVCaptureDeviceTypeExternal];
    [types addObject:AVCaptureDeviceTypeContinuityCamera];
  } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    [types addObject:AVCaptureDeviceTypeExternalUnknown];
#pragma clang diagnostic pop
  }
  NSArray<AVCaptureDevice *> *devices =
      [AVCaptureDeviceDiscoverySession discoverySessionWithDeviceTypes:types
                                                             mediaType:AVMediaTypeVideo
                                                              position:AVCaptureDevicePositionUnspecified]
          .devices;
  AVCaptureDevice *external = nil;
  for (AVCaptureDevice *device in devices) {
    if ([device.deviceType isEqualToString:AVCaptureDeviceTypeBuiltInWideAngleCamera]) return device;
    BOOL virtualCamera =
        [device.localizedName rangeOfString:@"virtual" options:NSCaseInsensitiveSearch].location != NSNotFound;
    if (!external && !virtualCamera) external = device;
  }
  return external ?: [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
}

// Runs on _queue.
- (void)startSession {
  if (_closed) return;
  AVCaptureDevice *device = [GraffittyGpuiHandCamera pickCamera];
  if (!device) {
    graffitty_gpui_hand_camera_state(_context, kNoCamera);
    return;
  }
  NSError *error = nil;
  AVCaptureDeviceInput *input = [AVCaptureDeviceInput deviceInputWithDevice:device error:&error];
  AVCaptureSession *session = [AVCaptureSession new];
  if (!input || ![session canAddInput:input]) {
    graffitty_gpui_hand_camera_state(_context, kFailed);
    return;
  }
  [session beginConfiguration];
  session.sessionPreset = [session canSetSessionPreset:AVCaptureSessionPreset1280x720]
                              ? AVCaptureSessionPreset1280x720
                              : AVCaptureSessionPreset640x480;
  [session addInput:input];
  AVCaptureVideoDataOutput *output = [AVCaptureVideoDataOutput new];
  output.videoSettings = @{(id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_32BGRA)};
  output.alwaysDiscardsLateVideoFrames = YES;
  [output setSampleBufferDelegate:self queue:_queue];
  if (![session canAddOutput:output]) {
    [session commitConfiguration];
    graffitty_gpui_hand_camera_state(_context, kFailed);
    return;
  }
  [session addOutput:output];
  [session commitConfiguration];
  [session startRunning];
  _session = session;
}

- (void)captureOutput:(AVCaptureOutput *)output
    didOutputSampleBuffer:(CMSampleBufferRef)sample
           fromConnection:(AVCaptureConnection *)connection {
  if (_closed) return;
  CVImageBufferRef pixels = CMSampleBufferGetImageBuffer(sample);
  if (!pixels || CVPixelBufferGetPixelFormatType(pixels) != kCVPixelFormatType_32BGRA) return;
  if (CVPixelBufferLockBaseAddress(pixels, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) return;
  const uint8_t *base = (const uint8_t *)CVPixelBufferGetBaseAddress(pixels);
  if (base) {
    graffitty_gpui_hand_camera_frame(_context, base, (int32_t)CVPixelBufferGetWidth(pixels),
                                     (int32_t)CVPixelBufferGetHeight(pixels),
                                     (int32_t)CVPixelBufferGetBytesPerRow(pixels));
  }
  CVPixelBufferUnlockBaseAddress(pixels, kCVPixelBufferLock_ReadOnly);
}

// After this returns no callback touches the context again.
- (void)close {
  dispatch_sync(_queue, ^{
    self->_closed = YES;
    [self->_session stopRunning];
    self->_session = nil;
  });
}

@end

extern "C" void *graffitty_gpui_hand_camera_open(const void *context) {
  GraffittyGpuiHandCamera *camera = [[GraffittyGpuiHandCamera alloc] initWithContext:context];
  [camera open];
  return (__bridge_retained void *)camera;
}

extern "C" void graffitty_gpui_hand_camera_close(void *handle) {
  GraffittyGpuiHandCamera *camera = (__bridge_transfer GraffittyGpuiHandCamera *)handle;
  [camera close];
}
