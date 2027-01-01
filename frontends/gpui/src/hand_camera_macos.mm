// Hand Gestures' webcam: BGRA frames from the chosen camera, delivered on a
// private serial queue to graffitty_gpui_hand_camera_frame
// (hand_camera_macos.rs). Listing cameras never asks for access.

#import <AVFoundation/AVFoundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>

extern "C" void graffitty_gpui_hand_camera_frame(const void *context, const uint8_t *bgra,
                                                 int32_t width, int32_t height, int32_t stride);
extern "C" void graffitty_gpui_hand_camera_state(const void *context, int32_t state);
extern "C" void graffitty_gpui_hand_camera_device(void *list, const char *identifier, const char *name);

// Keep in step with Shared::native_state in hand_camera.rs.
enum : int32_t {
  kWaiting = 1,
  kDenied = 2,
  kNoCamera = 3,
  kFailed = 4,
  kNoUsageDescription = 5,
  kDisconnected = 6,
};

@interface GraffittyGpuiHandCamera : NSObject <AVCaptureVideoDataOutputSampleBufferDelegate>
@end

@implementation GraffittyGpuiHandCamera {
  const void *_context;
  dispatch_queue_t _queue;
  // The camera the user chose, or nil for the automatic choice.
  NSString *_wanted;
  AVCaptureSession *_session;
  // Unplugged-camera and session-error observers, while the session runs.
  NSArray<id<NSObject>> *_observers;
  // Read and written on _queue only.
  BOOL _closed;
}

- (instancetype)initWithContext:(const void *)context device:(NSString *)wanted {
  if ((self = [super init])) {
    _context = context;
    _wanted = [wanted copy];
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

// Every camera, the automatic choice first: the built-in one, then real
// external ones, then virtual ones (OBS, for one, shows a placeholder, not
// the user).
+ (NSArray<AVCaptureDevice *> *)cameras {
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
  NSArray<AVCaptureDevice *> *found =
      [AVCaptureDeviceDiscoverySession discoverySessionWithDeviceTypes:types
                                                             mediaType:AVMediaTypeVideo
                                                              position:AVCaptureDevicePositionUnspecified]
          .devices;
  NSMutableArray<AVCaptureDevice *> *builtIn = [NSMutableArray array];
  NSMutableArray<AVCaptureDevice *> *external = [NSMutableArray array];
  NSMutableArray<AVCaptureDevice *> *virtualCameras = [NSMutableArray array];
  for (AVCaptureDevice *device in found) {
    if ([device.deviceType isEqualToString:AVCaptureDeviceTypeBuiltInWideAngleCamera]) {
      [builtIn addObject:device];
    } else if ([device.localizedName rangeOfString:@"virtual" options:NSCaseInsensitiveSearch].location !=
               NSNotFound) {
      [virtualCameras addObject:device];
    } else {
      [external addObject:device];
    }
  }
  [builtIn addObjectsFromArray:external];
  [builtIn addObjectsFromArray:virtualCameras];
  return builtIn;
}

// The chosen camera while it is connected, else the automatic choice.
+ (AVCaptureDevice *)pickCamera:(NSString *)wanted {
  NSArray<AVCaptureDevice *> *cameras = [GraffittyGpuiHandCamera cameras];
  for (AVCaptureDevice *device in cameras) {
    if (wanted && [device.uniqueID isEqualToString:wanted]) return device;
  }
  return cameras.firstObject ?: [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
}

// Runs on _queue.
- (void)startSession {
  if (_closed) return;
  AVCaptureDevice *device = [GraffittyGpuiHandCamera pickCamera:_wanted];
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
  [session addInput:input];
  // Asked after the input is attached: only then does the answer describe
  // this camera. A camera with neither size keeps the session's default.
  if ([session canSetSessionPreset:AVCaptureSessionPreset1280x720]) {
    session.sessionPreset = AVCaptureSessionPreset1280x720;
  } else if ([session canSetSessionPreset:AVCaptureSessionPreset640x480]) {
    session.sessionPreset = AVCaptureSessionPreset640x480;
  }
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
  // An unplugged camera delivers no more frames and no error of its own:
  // report it, so the panel switches or explains.
  NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
  __weak GraffittyGpuiHandCamera *weak = self;
  _observers = @[
    [center addObserverForName:AVCaptureDeviceWasDisconnectedNotification
                        object:device
                         queue:nil
                    usingBlock:^(NSNotification *) { [weak report:kDisconnected]; }],
    [center addObserverForName:AVCaptureSessionRuntimeErrorNotification
                        object:session
                         queue:nil
                    usingBlock:^(NSNotification *) { [weak report:kFailed]; }],
  ];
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
    for (id<NSObject> observer in self->_observers) {
      [NSNotificationCenter.defaultCenter removeObserver:observer];
    }
    self->_observers = nil;
    [self->_session stopRunning];
    self->_session = nil;
  });
}

@end

// Calls graffitty_gpui_hand_camera_device for each camera, the automatic
// choice first. Reads the device list only: no access prompt.
extern "C" void graffitty_gpui_hand_camera_devices(void *list) {
  @autoreleasepool {
    for (AVCaptureDevice *device in [GraffittyGpuiHandCamera cameras]) {
      graffitty_gpui_hand_camera_device(list, device.uniqueID.UTF8String, device.localizedName.UTF8String);
    }
  }
}

// `device` is a camera's uniqueID, or NULL for the automatic choice.
extern "C" void *graffitty_gpui_hand_camera_open(const void *context, const char *device) {
  NSString *wanted = device ? [NSString stringWithUTF8String:device] : nil;
  GraffittyGpuiHandCamera *camera = [[GraffittyGpuiHandCamera alloc] initWithContext:context device:wanted];
  [camera open];
  return (__bridge_retained void *)camera;
}

extern "C" void graffitty_gpui_hand_camera_close(void *handle) {
  GraffittyGpuiHandCamera *camera = (__bridge_transfer GraffittyGpuiHandCamera *)handle;
  [camera close];
}
