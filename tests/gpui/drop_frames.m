// Debug fixture. Measure pane edges from the drawable and log only presented frames.
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>

static NSString *path(NSString *name) {
    return [@(getenv("GRAFFITTY_TEST_DROP_FRAMES")) stringByAppendingPathComponent:name];
}

static void record(NSDictionary *entry) {
    static NSObject *lock;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ lock = [NSObject new]; });
    @synchronized(lock) {
        NSData *line = [NSJSONSerialization dataWithJSONObject:entry options:0 error:NULL];
        FILE *file = fopen(path(@"frames.jsonl").fileSystemRepresentation, "a");
        fwrite(line.bytes, 1, line.length, file);
        fputc('\n', file);
        fclose(file);
    }
}

static NSDictionary *gesture;
static NSWindow *window;
static void mouse(NSEventType type, NSArray *xy) {
    NSPoint location = NSMakePoint([xy[0] doubleValue], NSHeight(window.contentView.bounds) - [xy[1] doubleValue]);
    NSEvent *event = [NSEvent mouseEventWithType:type location:location modifierFlags:0
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber context:nil
        eventNumber:0 clickCount:1 pressure:1];
    [NSApp sendEvent:event];
}

static void drive(void) {
    static int stage;
    if (!gesture) {
        NSData *data = [NSData dataWithContentsOfFile:path(@"gesture.json")];
        if (data) gesture = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
    } else if (!stage && [[NSFileManager defaultManager] fileExistsAtPath:path(@"drag")]) {
        window = NSApp.keyWindow ?: NSApp.mainWindow;
        if (window) {
            mouse(NSEventTypeLeftMouseDown, gesture[@"from"]);
            mouse(NSEventTypeLeftMouseDragged, gesture[@"to"]);
            stage = 1;
        }
    } else if (stage == 1 && [[NSFileManager defaultManager] fileExistsAtPath:path(@"release")]) {
        double at = CACurrentMediaTime();
        mouse(NSEventTypeLeftMouseUp, gesture[@"to"]);
        record(@{@"release": @(at)});
        stage = 2;
    }
    if (stage < 2) dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5*NSEC_PER_MSEC), dispatch_get_main_queue(), ^{ drive(); });
}

__attribute__((constructor)) static void start(void) {
    dispatch_async(dispatch_get_main_queue(), ^{ drive(); });
}

// Invoked synchronously by GPUI after painting, before Metal presents the drawable.
bool gft_capture_drawable(CAMetalLayer *layer, id<MTLCommandBuffer> commands, id<CAMetalDrawable> drawable) {
    if (!gesture) return false;
    static NSUInteger sequence;
    NSUInteger frame = sequence++;
    id<MTLTexture> texture = drawable.texture;
    NSUInteger width = texture.width, height = texture.height, stride = (width*4+255)&~255UL;
    id<MTLBuffer> pixels = [texture.device newBufferWithLength:stride*height options:MTLResourceStorageModeShared];
    id<MTLBlitCommandEncoder> blit = [commands blitCommandEncoder];
    [blit copyFromTexture:texture sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0,0,0)
        sourceSize:MTLSizeMake(width,height,1) toBuffer:pixels destinationOffset:0
        destinationBytesPerRow:stride destinationBytesPerImage:stride*height];
    [blit endEncoding];
    int moved = [gesture[@"moved"] intValue] & 255, other = [gesture[@"other"] intValue] & 255;
    double submitted = CACurrentMediaTime();
    [drawable addPresentedHandler:^(id<MTLDrawable> presented) {
        if (presented.presentedTime <= 0) return;
        int box[2][4] = {{(int)width,(int)height,-1,-1},{(int)width,(int)height,-1,-1}};
        int phase = -1;
        for (int y=0; y<height; y++) {
            const uint32_t *row = (const uint32_t *)((const char *)pixels.contents + y*stride);
            for (int x=0; x<width; x++) {
                uint32_t c = row[x];
                if ((c & 0xfffffc00) != 0xff1de800) continue;
                int idx = (c & 255) == moved ? 0 : (c & 255) == other ? 1 : -1;
                if (idx < 0) continue;
                box[idx][0] = MIN(x,box[idx][0]); box[idx][1] = MIN(y,box[idx][1]);
                box[idx][2] = MAX(x,box[idx][2]); box[idx][3] = MAX(y,box[idx][3]);
                phase = (c >> 8) & 3;
            }
        }
        NSMutableArray *bounds = [NSMutableArray new];
        for (int i=0; i<2; i++) [bounds addObject:@[@(box[i][0]), @(box[i][1]), @(box[i][2]+1), @(box[i][3]+1)]];
        record(@{@"frame":@(frame), @"submitted":@(submitted), @"presented":@(presented.presentedTime),
                 @"phase":@(phase), @"bounds":bounds});
    }];
    return false;
}
