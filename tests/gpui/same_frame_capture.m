// Compiled into the injected comparison fixture only.
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>

#include <stdatomic.h>

static atomic_bool armed;
static void captureFixture(NSString *filename);

bool gft_capture_drawable(CAMetalLayer *layer, id<MTLCommandBuffer> commands,
                          id<CAMetalDrawable> drawable) {
    BOOL indicator = getenv("GRAFFITTY_TEST_INDICATORS") != NULL;
    BOOL border = getenv("GRAFFITTY_TEST_BORDER_FRAMES") != NULL;
    static int capturedFrames;
    int frame = 0;
    NSString *directory = NSProcessInfo.processInfo.environment[@"GRAFFITTY_TEST_EVIDENCE"];
    if (border) {
        if (capturedFrames >= 3 || ![[NSFileManager defaultManager] fileExistsAtPath:[directory stringByAppendingPathComponent:@"gpui.png"]]) return false;
        frame = capturedFrames++;
        NSData *geometry = [NSData dataWithContentsOfFile:[directory stringByAppendingPathComponent:@"paint-geometry.json"]];
        [geometry writeToFile:[directory stringByAppendingPathComponent:[NSString stringWithFormat:@"border-%d.json",frame]] atomically:YES];
    } else if (indicator) {
        static bool captured;
        if (captured) return false;
        NSString *directory = NSProcessInfo.processInfo.environment[@"GRAFFITTY_TEST_EVIDENCE"];
        if (![[NSFileManager defaultManager] fileExistsAtPath:[directory stringByAppendingPathComponent:@"first-fit.ready"]]) return false;
        captured = true;
    } else if (!atomic_exchange(&armed, false)) return false;
    id<MTLTexture> texture = drawable.texture;
    NSUInteger width = texture.width, height = texture.height;
    NSUInteger stride = (width * 4 + 255) & ~255UL;
    const NSUInteger blocks = 34, side = 8, markerStride = 1280;
    uint32_t nonce = arc4random();
    id<MTLBuffer> marker = [texture.device newBufferWithLength:markerStride * side options:MTLResourceStorageModeShared];
    for (NSUInteger y = 0; y < side; ++y) {
        uint32_t *row = (uint32_t *)((char *)marker.contents + markerStride * y);
        for (NSUInteger i = 0; i < blocks; ++i) {
            uint32_t color = i == 0 ? 0xffff00ff : i == 33 ? 0xffffff00 :
                ((nonce >> (i - 1)) & 1) ? 0xffffffff : 0xff000000;
            for (NSUInteger x = 0; x < side; ++x) row[i * side + x] = color;
        }
    }
    id<MTLBuffer> pixels = [texture.device newBufferWithLength:stride * height options:MTLResourceStorageModeShared];
    id<MTLBlitCommandEncoder> blit = [commands blitCommandEncoder];
    if (!border) [blit copyFromBuffer:marker sourceOffset:0 sourceBytesPerRow:markerStride sourceBytesPerImage:markerStride * side
              sourceSize:MTLSizeMake(blocks * side, side, 1) toTexture:texture destinationSlice:0 destinationLevel:0
       destinationOrigin:MTLOriginMake(24, 64, 0)];
    [blit copyFromTexture:texture sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0, 0, 0)
               sourceSize:MTLSizeMake(width, height, 1) toBuffer:pixels destinationOffset:0
   destinationBytesPerRow:stride destinationBytesPerImage:stride * height];
    [blit endEncoding];

    NSColorSpace *screen = NSApp.keyWindow.screen.colorSpace ?: NSScreen.mainScreen.colorSpace;
    CGColorSpaceRef space = layer.colorspace ?: screen.CGColorSpace;
    CGColorSpaceRetain(space);
    NSDictionary *meta = @{@"nonce": @(nonce), @"marker_device_origin": @[@24,@64],
        @"block_device_pixels": @(side), @"drawable_size": @[@(width),@(height)],
        @"layer_color_space": layer.colorspace ? (__bridge NSString *)CGColorSpaceGetName(space) : @"untagged",
        @"interpreted_drawable_space": (__bridge NSString *)CGColorSpaceGetName(space) ?: screen.localizedName};
    [commands addCompletedHandler:^(id<MTLCommandBuffer> completed) {
        if (completed.status == MTLCommandBufferStatusCompleted) {
            CGDataProviderRef data = CGDataProviderCreateWithData(NULL, pixels.contents, stride * height, NULL);
            CGImageRef image = CGImageCreate(width,height,8,32,stride,space,
                kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst,data,NULL,false,kCGRenderingIntentDefault);
            NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:image];
            [[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}]
                writeToFile:[directory stringByAppendingPathComponent:border ? [NSString stringWithFormat:@"border-%d.png", frame] : @"drawable-marked.png"] atomically:YES];
            if (!border) [[NSJSONSerialization dataWithJSONObject:meta options:0 error:NULL]
                writeToFile:[directory stringByAppendingPathComponent:@"frame.json"] atomically:YES];
            CGImageRelease(image);
            CGDataProviderRelease(data);
            if (!indicator && !border) dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 2), dispatch_get_main_queue(), ^{
                captureFixture(@"window-marked.png");
            });
        }
        CGColorSpaceRelease(space);
    }];
    return !indicator && !border;
}
