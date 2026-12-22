// GPUI paints full-range BT.601 NV12. Chromium shares immutable BGRA textures.
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <CoreImage/CoreImage.h>
#import <QuartzCore/CAMetalLayer.h>

@interface GFTSurfaceRenderer : NSObject
@property(nonatomic, strong) id<MTLDevice> device;
@property(nonatomic, strong) CIContext *context;
@end
@implementation GFTSurfaceRenderer
@end

void *gft_surface_renderer(NSView *view) {
    if (![view.layer isKindOfClass:CAMetalLayer.class]) return NULL;
    id<MTLDevice> device = ((CAMetalLayer *)view.layer).device;
    if (!device) return NULL;
    GFTSurfaceRenderer *renderer = [GFTSurfaceRenderer new];
    renderer.device = device;
    return (__bridge_retained void *)renderer;
}
void *gft_surface_device(GFTSurfaceRenderer *renderer) {
    return (__bridge void *)renderer.device;
}
void gft_surface_renderer_release(void *renderer) {
    CFRelease(renderer);
}
CVPixelBufferRef gft_surface_picture(GFTSurfaceRenderer *renderer, void *ownedTexture) {
    @autoreleasepool {
        id<MTLTexture> texture = (__bridge_transfer id<MTLTexture>)ownedTexture;
        CIContext *context;
        @synchronized (renderer) {
            if (!renderer.context) renderer.context = [CIContext contextWithMTLDevice:renderer.device
                options:@{kCIContextCacheIntermediates:@NO}];
            context = renderer.context;
        }
        if (!context) return NULL;
        CVPixelBufferRef pixel = NULL;
        NSDictionary *properties = @{(id)kCVPixelBufferMetalCompatibilityKey:@YES,
                                      (id)kCVPixelBufferIOSurfacePropertiesKey:@{}};
        if (CVPixelBufferCreate(NULL, texture.width, texture.height,
            kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, (__bridge CFDictionaryRef)properties, &pixel)) return NULL;
        CVBufferSetAttachment(pixel,kCVImageBufferYCbCrMatrixKey,kCVImageBufferYCbCrMatrix_ITU_R_601_4,kCVAttachmentMode_ShouldPropagate);
        CIImage *image = [CIImage imageWithMTLTexture:texture options:nil];
        if (!image) { CVPixelBufferRelease(pixel); return NULL; }
        image = [image imageByApplyingOrientation:kCGImagePropertyOrientationDownMirrored];
        [context render:image toCVPixelBuffer:pixel];
        return pixel;
    }
}

void gft_place_window(NSView *view, double x, double y, double width, double height) {
    NSWindow *window = view.window;
    NSRect display = window.screen.frame;
    [window setFrame:NSMakeRect(NSMinX(display)+x, NSMaxY(display)-y-height, width, height) display:YES];
}

extern bool graffitty_desktop_blur(uint64_t handle, bool enabled, int radius, uint64_t display);
bool gft_set_window_blur(NSView *view, int radius) {
    return graffitty_desktop_blur((uintptr_t)(__bridge void *)view.window, radius > 0, radius, 0);
}

void gft_place_on_display(NSView *view, uint32_t displayID, double x, double y,
                          double width, double height) {
    for (NSScreen *screen in NSScreen.screens) {
        if ([screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] != displayID) continue;
        NSRect frame = screen.frame;
        [view.window setFrame:NSMakeRect(NSMinX(frame)+x, NSMaxY(frame)-y-height, width, height) display:YES];
        return;
    }
}

uint32_t gft_window_display(NSView *view) {
    return [view.window.screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
}
