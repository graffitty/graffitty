// Injected into either app by screen_checks.py. Each request file names one
// step: place or resize the window, press a key, type text, click, capture
// the windows, press, drag and release the left button, or scroll (with
// Command held, to zoom the workspace), or record frame times (perf-start,
// perf-stop-TAG, keys-N,MS), or read the app's own Metal frame (snapgpu-TAG),
// or send the next steps to another of its windows (window-NUMBER, window-main).
// The reply reports the window's frame, its screen, whether it is
// key, and the app's other visible windows.
//
// `mark-TEXT` hands TEXT to the window's first responder as AppKit's input
// method would (setMarkedText:), with no key event; `mark-` cancels it.
//
// With GRAFFITTY_SCREEN_BACKGROUND=1 the app never takes focus either, but
// its windows stay on the real screens.
//
// With GRAFFITTY_SCREEN_DISPLAY (a display ID from virtual_display.m), every
// window of the app lives on that hidden display and the app never takes
// focus: activation requests are dropped and windows order front without
// becoming key. Events still reach the window: the hook sends them to it.
#import <AppKit/AppKit.h>
#include "capture_environment.h"
#import <QuartzCore/QuartzCore.h>
#import <Metal/Metal.h>
#import <dlfcn.h>
#import <objc/runtime.h>

static NSWindow *window;
static dispatch_source_t timer;
static NSScreen *hidden;
/// The frame `place` or `size-` set. On the hidden display a window manager
/// (AeroSpace tiles every display) may resize the window; the hook puts it back.
static NSRect placed;
/// How often the placed frame was restored, reported in each reply.
static int restored;
static CFAbsoluteTime last_restore;
/// The app's main window and its placed frame while `window-N` sends steps to another window.
static NSWindow *main_window;
static NSRect main_placed;

/// The hidden test display's screen, or nil when the checks use real screens.
static NSScreen *hidden_screen(void) {
    const char *id = getenv("GRAFFITTY_SCREEN_DISPLAY");
    if (!id) return nil;
    for (NSScreen *screen in NSScreen.screens)
        if ([screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] == (unsigned)atoi(id)) return screen;
    return nil;
}

/// Marked-text updates the first responder accepted, reported in each reply.
static int marked;

/// Whether windows must never take focus (hidden display or background mode).
static BOOL background(void) {
    return getenv("GRAFFITTY_SCREEN_DISPLAY") || getenv("GRAFFITTY_SCREEN_BACKGROUND");
}

/// The screen windows are placed on: the hidden display, else the window's own.
static NSScreen *target_screen(void) {
    return hidden ?: window.screen;
}

/// Keep `w` on the hidden display, at the same offset it would have had.
static void keep_hidden(NSWindow *w) {
    if (!hidden || w.screen == hidden) return;
    NSRect frame = w.frame, screen = hidden.frame;
    frame.origin = NSMakePoint(NSMinX(screen) + 100, NSMaxY(screen) - 100 - NSHeight(frame));
    [w setFrame:frame display:NO];
}


/// Frame probe: every drawable the app takes from a CAMetalLayer, with the
/// time it reached the display (0 when it was dropped). Both apps draw
/// through CAMetalLayer, so one probe measures them alike.
static NSMutableArray<NSMutableArray *> *frames;
static void read_drawable(id<MTLTexture> texture, CAMetalLayer *layer);
static NSMutableArray<NSNumber *> *keys;
static NSLock *frames_lock;

// A display-link update can go unused. Count it only if the app presents
// it. Retain the texture before presentation when a pixel check needs it.
static void observe_drawable(id<CAMetalDrawable> drawable, CAMetalLayer *layer, BOOL linked) {
    if (!drawable) return;
    NSMutableArray *row = [NSMutableArray arrayWithObjects:@(CACurrentMediaTime()), @0, nil];
    id<MTLTexture> texture = layer.framebufferOnly ? nil : drawable.texture;
    [frames_lock lock];
    NSMutableArray *batch = frames;
    if (!linked && frames.count < 200000) [frames addObject:row];
    [frames_lock unlock];
    [drawable addPresentedHandler:^(id<MTLDrawable> shown) {
        [frames_lock lock];
        row[1] = @(shown.presentedTime);
        if (linked && frames == batch && frames.count < 200000) [frames addObject:row];
        [frames_lock unlock];
        if (texture) read_drawable(texture, layer);
    }];
}

static void probe_frames(void) {
    frames = [NSMutableArray array];
    keys = [NSMutableArray array];
    frames_lock = [NSLock new];
    Method link = class_getInstanceMethod(NSClassFromString(@"CAMetalDisplayLinkUpdate"), @selector(drawable));
    if (link) {
        id (*get)(id, SEL) = (id (*)(id, SEL))method_getImplementation(link);
        method_setImplementation(link, imp_implementationWithBlock(^id(id update) {
            id<CAMetalDrawable> drawable = get(update, @selector(drawable));
            observe_drawable(drawable, drawable.layer, YES);
            return drawable;
        }));
    }
    Method method = class_getInstanceMethod(CAMetalLayer.class, @selector(nextDrawable));
    id (*original)(id, SEL) = (id (*)(id, SEL))method_getImplementation(method);
    method_setImplementation(method, imp_implementationWithBlock(^id(CAMetalLayer *layer) {
        id<CAMetalDrawable> drawable = original(layer, @selector(nextDrawable));
        observe_drawable(drawable, layer, NO);
        return drawable;
    }));
}

/// Replace `selector` on `cls` with `block` for the whole process.
static void replace(Class cls, SEL selector, id block) {
    Method method = class_getInstanceMethod(cls, selector);
    if (method) method_setImplementation(method, imp_implementationWithBlock(block));
}

/// Never take focus from the user: drop activation, and order windows front
/// without making them key.
static void stay_in_background(void) {
    replace(NSApplication.class, @selector(activateIgnoringOtherApps:), ^(id self, BOOL flag) {});
    replace(NSApplication.class, @selector(activate), ^(id self) {});
    replace(NSRunningApplication.class, @selector(activateWithOptions:), ^BOOL(id self, NSUInteger options) { return NO; });
    replace(NSWindow.class, @selector(makeKeyAndOrderFront:), ^(NSWindow *self, id sender) {
        keep_hidden(self);
        [self orderFrontRegardless];
    });
    replace(NSWindow.class, @selector(makeKeyWindow), ^(NSWindow *self) {});
    // Every way of showing a window ends in orderWindow:relativeTo:. Move the
    // window first, so it never shows for a frame on the user's screen.
    SEL order = @selector(orderWindow:relativeTo:);
    Method method = class_getInstanceMethod(NSWindow.class, order);
    void (*original)(id, SEL, NSWindowOrderingMode, NSInteger) = (void *)method_getImplementation(method);
    method_setImplementation(method, imp_implementationWithBlock(^(NSWindow *self, NSWindowOrderingMode mode, NSInteger other) {
        if (mode != NSWindowOut) {
            if (!hidden) hidden = hidden_screen();
            keep_hidden(self);
        }
        original(self, order, mode, other);
    }));
}

static void press(NSString *characters, NSString *plain, unsigned short code, NSEventModifierFlags flags) {
    [frames_lock lock]; [keys addObject:@(CACurrentMediaTime())]; [frames_lock unlock];
    for (NSNumber *type in @[@(NSEventTypeKeyDown), @(NSEventTypeKeyUp)])
        [window sendEvent:[NSEvent keyEventWithType:type.integerValue location:NSZeroPoint modifierFlags:flags
                                          timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber
                                            context:nil characters:characters charactersIgnoringModifiers:plain
                                          isARepeat:NO keyCode:code]];
}

static void type(NSString *text) {
    // ANSI key codes in the order of `letters`.
    NSString *letters = @"asdfhgzxcv bqwerty123465=97-80]ou[ip\rlj'k;\\,/nm.";
    static const unsigned short codes[] = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 49, 11, 12, 13, 14, 15, 17, 16, 18, 19, 20, 21, 22, 23,
                                           24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44,
                                           45, 46, 47};
    for (NSUInteger i = 0; i < text.length; i++) {
        NSString *c = [text substringWithRange:NSMakeRange(i, 1)], *lower = c.lowercaseString;
        NSUInteger k = [letters rangeOfString:lower].location;
        if (k == NSNotFound) abort();
        press(c, lower, codes[k], [c isEqual:lower] ? 0 : NSEventModifierFlagShift);
    }
}

// Post to this app's queue so its local tab-strip event monitor sees the press.
static void mouse_clicks(NSEventType type, NSPoint point, NSInteger clicks) {
    NSPoint location = NSMakePoint(point.x, NSHeight(window.frame) - point.y);
    NSEvent *event = [NSEvent mouseEventWithType:type location:location modifierFlags:0
                                      timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber
                                        context:nil eventNumber:1 clickCount:clicks pressure:1];
    if (type == NSEventTypeMouseMoved) {
        // Synthetic moves bypass AppKit's tracking area. Deliver them to
        // this window only, then restore the platform's tracking policy.
        BOOL accepts = window.acceptsMouseMovedEvents;
        window.acceptsMouseMovedEvents = YES;
        [window sendEvent:event];
        window.acceptsMouseMovedEvents = accepts;
    } else {
        [NSApp postEvent:event atStart:NO];
    }
}

static void mouse(NSEventType type, NSPoint point) {
    mouse_clicks(type, point, 1);
}

static void click(NSPoint point) {
    mouse(NSEventTypeLeftMouseDown, point);
    mouse(NSEventTypeLeftMouseUp, point);
}

// A trackpad-style pixel scroll at a window point measured from the top left.
// `lines` makes it a mouse-wheel scroll of DY notches instead.
static void scroll(NSPoint point, double dy, BOOL command, int64_t phase, BOOL lines) {
    CGEventRef event = CGEventCreateScrollWheelEvent(NULL, lines ? kCGScrollEventUnitLine : kCGScrollEventUnitPixel, 1, (int32_t)dy);
    if (command) CGEventSetFlags(event, kCGEventFlagMaskCommand);
    if (phase) {
        // A trackpad gesture: continuous (precise) deltas with a phase.
        CGEventSetIntegerValueField(event, kCGScrollWheelEventIsContinuous, 1);
        CGEventSetIntegerValueField(event, kCGScrollWheelEventScrollPhase, phase);
    }
    CGFloat primary = NSScreen.screens.firstObject.frame.size.height;
    NSRect frame = window.frame;
    // An NSEvent made from a CGEvent has no window, so its locationInWindow is
    // the flipped global location: place it where the window coordinates land.
    CGEventSetLocation(event, CGPointMake(point.x, primary - (NSHeight(frame) - point.y)));
    NSEvent *wheel = [NSEvent eventWithCGEvent:event];
    CFRelease(event);
    [window sendEvent:wheel];
}

/// GPU capture: screencapture needs the screen-recording permission, so
/// `snapgpu-TAG` reads the app's own Metal drawable instead. The window's
/// layers stop being framebuffer-only, and the next drawable that reaches the
/// display is copied to a shared texture and written as TAG.png (device
/// pixels). Works for any app drawing through CAMetalLayer (GPUI, and Godot
/// through MoltenVK).
/// Pending captures: each window's Metal layer and the file it goes to.
static NSMutableDictionary<NSValue *, NSString *> *gpu_paths;
static NSMutableDictionary<NSValue *, NSNumber *> *gpu_frames; // frames written, for TAG-first.png
static CFAbsoluteTime gpu_asked;
static int gpu_nudge; // 0 none, 1 resized (skip frames), 2 restored
static CFAbsoluteTime gpu_restored;
static NSLock *gpu_lock;

static void layers_of(CALayer *layer, NSMutableArray<CAMetalLayer *> *out) {
    if ([layer isKindOfClass:CAMetalLayer.class]) [out addObject:(CAMetalLayer *)layer];
    for (CALayer *child in layer.sublayers) layers_of(child, out);
}

static void write_texture(id<MTLTexture> texture, CAMetalLayer *layer, NSString *path) {
    id<MTLDevice> device = texture.device;
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:texture.pixelFormat
        width:texture.width height:texture.height mipmapped:NO];
    desc.storageMode = MTLStorageModeShared;
    desc.usage = MTLTextureUsageShaderRead;
    id<MTLTexture> copy = [device newTextureWithDescriptor:desc];
    id<MTLCommandQueue> queue = [device newCommandQueue];
    id<MTLCommandBuffer> buffer = [queue commandBuffer];
    id<MTLBlitCommandEncoder> blit = [buffer blitCommandEncoder];
    [blit copyFromTexture:texture toTexture:copy];
    [blit endEncoding];
    [buffer commit];
    [buffer waitUntilCompleted];
    size_t w = texture.width, h = texture.height;
    MTLPixelFormat format = texture.pixelFormat;
    BOOL half = format == MTLPixelFormatRGBA16Float;
    size_t bytes = half ? 8 : 4;
    NSMutableData *data = [NSMutableData dataWithLength:w * h * bytes];
    [copy getBytes:data.mutableBytes bytesPerRow:w * bytes fromRegion:MTLRegionMake2D(0, 0, w, h) mipmapLevel:0];
    CGColorSpaceRef space = layer.colorspace ? CGColorSpaceRetain(layer.colorspace)
        : CGColorSpaceCreateWithName(half ? kCGColorSpaceExtendedLinearSRGB : kCGColorSpaceSRGB);
    CGBitmapInfo info = half ? (kCGBitmapFloatComponents | kCGBitmapByteOrder16Little | kCGImageAlphaPremultipliedLast)
        : (kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst);
    if (format == MTLPixelFormatRGBA8Unorm || format == MTLPixelFormatRGBA8Unorm_sRGB)
        info = kCGBitmapByteOrder32Big | kCGImageAlphaPremultipliedLast;
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)data);
    CGImageRef image = CGImageCreate(w, h, half ? 16 : 8, bytes * 8, w * bytes, space, info, provider, NULL, NO,
                                     kCGRenderingIntentDefault);
    // Flatten to 8-bit sRGB, opaque over black like the window server shows it.
    CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef context = CGBitmapContextCreate(NULL, w, h, 8, w * 4, srgb,
                                                 kCGBitmapByteOrder32Big | kCGImageAlphaNoneSkipLast);
    CGContextSetRGBFillColor(context, 0, 0, 0, 1);
    CGContextFillRect(context, CGRectMake(0, 0, w, h));
    CGContextDrawImage(context, CGRectMake(0, 0, w, h), image);
    CGImageRef flat = CGBitmapContextCreateImage(context);
    NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:flat];
    [[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:path atomically:YES];
    [[NSString stringWithFormat:@"%lu %lu %lu", (unsigned long)w, (unsigned long)h, (unsigned long)format]
        writeToFile:[path stringByAppendingString:@".txt"] atomically:YES encoding:NSUTF8StringEncoding error:nil];
    CGImageRelease(flat); CGContextRelease(context); CGColorSpaceRelease(srgb);
    CGImageRelease(image); CGDataProviderRelease(provider); CGColorSpaceRelease(space);
}

static void read_drawable(id<MTLTexture> texture, CAMetalLayer *layer) {
    if (!gpu_lock) return;
    NSValue *key = [NSValue valueWithNonretainedObject:layer];
    [gpu_lock lock];
    NSString *path = gpu_nudge == 1 || layer.framebufferOnly ? nil : gpu_paths[key];
    // After a nudge the app may draw a few frames until it settles (GPUI
    // draws exact pane edges once a pane has held still): keep the last frame
    // of the 0.4 s after the restore, and the first as TAG-first.png.
    BOOL settling = path && gpu_nudge == 2 && CFAbsoluteTimeGetCurrent() - gpu_restored < 0.4;
    if (path && !settling) [gpu_paths removeObjectForKey:key];
    int index = path ? [gpu_frames[key] intValue] : 0;
    if (path) gpu_frames[key] = @(index + 1);
    [gpu_lock unlock];
    if (!path) return;
    if (settling && index == 0)
        write_texture(texture, layer, [[path stringByDeletingPathExtension] stringByAppendingString:@"-first.png"]);
    write_texture(texture, layer, path);
}

/// The main window as TAG.png, every other visible window (Godot shows its
/// dialogs and menus as their own windows) as TAG-wNUMBER.png.
static void ask_gpu(NSString *dir, NSString *tag) {
    NSMutableDictionary *paths = [NSMutableDictionary dictionary];
    for (NSWindow *w in NSApp.windows) {
        if (!w.visible || !w.contentView.layer) continue;
        NSMutableArray<CAMetalLayer *> *layers = [NSMutableArray array];
        layers_of(w.contentView.layer, layers);
        NSString *name = w == window ? tag : [NSString stringWithFormat:@"%@-w%ld", tag, (long)w.windowNumber];
        for (CAMetalLayer *layer in layers) {
            layer.framebufferOnly = NO;
            paths[[NSValue valueWithNonretainedObject:layer]] =
                [dir stringByAppendingPathComponent:[name stringByAppendingString:@".png"]];
            break; // One drawable surface per window.
        }
    }
    [gpu_lock lock];
    gpu_paths = paths;
    gpu_frames = [NSMutableDictionary dictionary];
    gpu_asked = CFAbsoluteTimeGetCurrent();
    gpu_nudge = 0;
    [gpu_lock unlock];
}

/// A static window draws no new frame: after 0.2 s, resize the windows by
/// half a point and back, and capture the frames after they are back.
static void nudge_gpu(void) {
    [gpu_lock lock];
    BOOL waiting = gpu_paths.count && gpu_nudge == 0 && CFAbsoluteTimeGetCurrent() - gpu_asked > 0.2;
    if (waiting) gpu_nudge = 1;
    [gpu_lock unlock];
    if (!waiting) return;
    NSMutableArray<NSWindow *> *windows = [NSMutableArray array];
    NSMutableArray<NSValue *> *frames = [NSMutableArray array];
    for (NSWindow *w in NSApp.windows) {
        if (!w.visible) continue;
        [windows addObject:w];
        [frames addObject:[NSValue valueWithRect:w.frame]];
        [w setFrame:NSInsetRect(w.frame, 0, -0.5) display:YES];
    }
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        for (NSUInteger i = 0; i < windows.count; i++) [windows[i] setFrame:frames[i].rectValue display:YES];
        [gpu_lock lock];
        gpu_nudge = 2;
        gpu_restored = CFAbsoluteTimeGetCurrent();
        [gpu_lock unlock];
    });
}

static NSArray<NSWindow *> *others(void) {
    NSMutableArray *list = [NSMutableArray array];
    for (NSWindow *w in NSApp.windows)
        if (w != window && w.visible) [list addObject:w];
    return list;
}

static void capture(NSWindow *target, NSString *path, BOOL device) {
    typedef CGImageRef (*Grab)(CGRect, CGWindowListOption, CGWindowID, CGWindowImageOption);
    Grab grab = dlsym(RTLD_DEFAULT, "CGWindowListCreateImage");
    CGImageRef image = grab(CGRectNull, kCGWindowListOptionIncludingWindow, (CGWindowID)target.windowNumber,
                            kCGWindowImageBoundsIgnoreFraming |
                                (device ? kCGWindowImageBestResolution : kCGWindowImageNominalResolution));
    if (!image) return;
    NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:image];
    [[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:path atomically:YES];
    CGImageRelease(image);
}

static void handle(NSString *command, NSString *dir) {
    if ([command isEqual:@"start"]) {
        if (hidden || background()) {
            [window orderFrontRegardless];
        } else {
            [NSApp activateIgnoringOtherApps:YES];
            [window makeKeyAndOrderFront:nil];
        }
    } else if ([command hasPrefix:@"size-"]) {
        // size-W,H: a larger window at the same offset, for load checks.
        NSArray *wh = [[command substringFromIndex:5] componentsSeparatedByString:@","];
        NSRect screen = target_screen().frame;
        placed = NSMakeRect(NSMinX(screen) + 100, NSMinY(screen) + 100, [wh[0] doubleValue], [wh[1] doubleValue]);
        [window setFrame:placed display:YES];
    } else if ([command isEqual:@"place"]) {
        // A fixed size at a fixed offset on the target screen.
        NSRect screen = target_screen().frame;
        placed = NSMakeRect(NSMinX(screen) + 100, NSMinY(screen) + 100, 860, 540);
        [window setFrame:placed display:YES];
    } else if ([command isEqual:@"prefix"]) {
        press(@"\x01", @"a", 0, NSEventModifierFlagControl);
    } else if ([command isEqual:@"colon"]) {
        press(@":", @":", 41, NSEventModifierFlagShift);
    } else if ([command isEqual:@"enter"]) {
        press(@"\r", @"\r", 36, 0);
    } else if ([command isEqual:@"tab"]) {
        press(@"\t", @"\t", 48, 0);
    } else if ([command isEqual:@"escape"]) {
        press(@"\x1b", @"\x1b", 53, 0);
    } else if ([command isEqual:@"escape-down"] || [command isEqual:@"escape-repeat"] ||
               [command isEqual:@"escape-up"]) {
        // Separate events let a test inspect a held key without blocking the UI thread.
        NSEventType type = [command isEqual:@"escape-up"] ? NSEventTypeKeyUp : NSEventTypeKeyDown;
        [window sendEvent:[NSEvent keyEventWithType:type location:NSZeroPoint modifierFlags:0
                                          timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber
                                            context:nil characters:@"\x1b" charactersIgnoringModifiers:@"\x1b"
                                          isARepeat:[command isEqual:@"escape-repeat"] keyCode:53]];
    } else if ([command hasPrefix:@"text-"]) {
        type([command substringFromIndex:5]);
    } else if ([command hasPrefix:@"mark-"]) {
        // mark-TEXT: an input-method composition update for this window only.
        NSString *text = [command substringFromIndex:5];
        id responder = window.firstResponder;
        if ([responder conformsToProtocol:@protocol(NSTextInputClient)]
            || [responder respondsToSelector:@selector(setMarkedText:selectedRange:replacementRange:)]) {
            [(id<NSTextInputClient>)responder setMarkedText:text selectedRange:NSMakeRange(text.length, 0)
                                           replacementRange:NSMakeRange(NSNotFound, 0)];
            marked++;
        }
    } else if ([command hasPrefix:@"click-"]) {
        NSArray *xy = [[command substringFromIndex:6] componentsSeparatedByString:@","];
        click(NSMakePoint([xy[0] doubleValue], [xy[1] doubleValue]));
    } else if ([command hasPrefix:@"dclick-"]) {
        // dclick-X,Y: a double click, the second press carrying clickCount 2.
        NSArray *xy = [[command substringFromIndex:7] componentsSeparatedByString:@","];
        NSPoint point = NSMakePoint([xy[0] doubleValue], [xy[1] doubleValue]);
        click(point);
        mouse_clicks(NSEventTypeLeftMouseDown, point, 2);
        mouse_clicks(NSEventTypeLeftMouseUp, point, 2);
    } else if ([command hasPrefix:@"down-"] || [command hasPrefix:@"drag-"] || [command hasPrefix:@"up-"] ||
               [command hasPrefix:@"move-"]) {
        // A press, a move with the button held, a release, or a plain move.
        NSRange dash = [command rangeOfString:@"-"];
        NSString *kind = [command substringToIndex:dash.location];
        NSArray *xy = [[command substringFromIndex:dash.location + 1] componentsSeparatedByString:@","];
        NSEventType type = [kind isEqual:@"down"] ? NSEventTypeLeftMouseDown
                           : [kind isEqual:@"drag"] ? NSEventTypeLeftMouseDragged
                           : [kind isEqual:@"move"] ? NSEventTypeMouseMoved : NSEventTypeLeftMouseUp;
        mouse(type, NSMakePoint([xy[0] doubleValue], [xy[1] doubleValue]));
    } else if ([command hasPrefix:@"scroll-"] || [command hasPrefix:@"cmdscroll-"]
               || [command hasPrefix:@"cmdwheel-"]) {
        // scroll-X,Y,DY[,PHASE]: DY pixels, positive scrolls toward older lines.
        // PHASE (1 began, 2 changed, 4 ended) makes it a trackpad gesture.
        // cmdscroll- holds Command, which zooms the workspace.
        // cmdwheel-X,Y,N: N mouse-wheel notches with Command held.
        BOOL wheel = [command hasPrefix:@"cmdwheel-"];
        BOOL zoom = wheel || [command hasPrefix:@"cmdscroll-"];
        NSArray *v = [[command substringFromIndex:wheel ? 9 : zoom ? 10 : 7] componentsSeparatedByString:@","];
        scroll(NSMakePoint([v[0] doubleValue], [v[1] doubleValue]), [v[2] doubleValue], zoom,
               v.count > 3 ? [v[3] longLongValue] : 0, wheel);
    } else if ([command isEqual:@"zoom-cycle"]) {
        // Three identical trackpad cycles at 60 Hz, centered on the workspace.
        for (int i = 0; i < 180; ++i) {
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, i * NSEC_PER_SEC / 60),
                           dispatch_get_main_queue(), ^{
                scroll(NSMakePoint(454, 272), i % 60 < 30 ? -5 : 5, YES, i ? 2 : 1, NO);
            });
        }
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC),
                       dispatch_get_main_queue(), ^{
            scroll(NSMakePoint(454, 272), 0, YES, 4, NO);
        });
    } else if ([command isEqual:@"perf-start"]) {
        [frames_lock lock]; frames = [NSMutableArray array]; [keys removeAllObjects]; [frames_lock unlock];
    } else if ([command hasPrefix:@"perf-stop-"]) {
        // perf-stop-TAG: TAG-frames.json with [taken, presented] per frame and key times.
        [frames_lock lock];
        NSDictionary *out = @{@"frames": [frames copy], @"keys": [keys copy], @"now": @(CACurrentMediaTime())};
        [frames_lock unlock];
        [[NSJSONSerialization dataWithJSONObject:out options:0 error:nil]
            writeToFile:[dir stringByAppendingPathComponent:[[command substringFromIndex:10] stringByAppendingString:@"-frames.json"]] atomically:YES];
    } else if ([command hasPrefix:@"keys-"]) {
        // keys-N,MS: N letters, one every MS milliseconds, off the main thread's timer.
        NSArray *v = [[command substringFromIndex:5] componentsSeparatedByString:@","];
        int n = [v[0] intValue]; double ms = [v[1] doubleValue];
        for (int i = 0; i < n; i++)
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(i * ms * NSEC_PER_MSEC)), dispatch_get_main_queue(), ^{
                NSString *c = [NSString stringWithFormat:@"%c", 'a' + i % 26];
                press(c, c, 0, 0);
            });
    } else if ([command hasPrefix:@"window-"]) {
        // window-NUMBER: later steps (keys, clicks, snapgpu) go to that window
        // of the app, such as a dialog; `window-main` returns to the main window.
        NSString *which = [command substringFromIndex:7];
        if (!main_window) {
            main_window = window;
            main_placed = placed;
        }
        if ([which isEqual:@"main"]) {
            window = main_window;
            placed = main_placed;
        } else {
            for (NSWindow *w in NSApp.windows)
                if (w.windowNumber == which.integerValue) {
                    window = w;
                    placed = NSZeroRect;
                }
        }
    } else if ([command hasPrefix:@"snapgpu-"]) {
        // snapgpu-TAG: TAG.png (and TAG-wNUMBER.png per other window) from
        // the next presented Metal frames, in device pixels.
        ask_gpu(dir, [command substringFromIndex:8]);
    } else if ([command hasPrefix:@"snap-"] || [command hasPrefix:@"snap2x-"]) {
        // The main window as TAG.png, every other visible window as TAG-wNUMBER.png.
        // `snap-` captures one pixel per point; `snap2x-` every device pixel.
        BOOL device = [command hasPrefix:@"snap2x-"];
        NSString *tag = [command substringFromIndex:device ? 7 : 5];
        capture(window, [dir stringByAppendingPathComponent:[tag stringByAppendingString:@".png"]], device);
        for (NSWindow *w in others())
            capture(w, [dir stringByAppendingPathComponent:[NSString stringWithFormat:@"%@-w%ld.png", tag, (long)w.windowNumber]], device);
    }
}

__attribute__((constructor)) static void start(void) {
    detach_capture_library();
    const char *root = getenv("GRAFFITTY_SCREEN_HOOK");
    if (!root) return;
    NSString *dir = @(root);
    gpu_lock = [NSLock new];
    probe_frames();
    if (background()) stay_in_background();
    timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dispatch_get_main_queue());
    dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, 0), NSEC_PER_SEC / 50, 0);
    dispatch_source_set_event_handler(timer, ^{
      if (getenv("GRAFFITTY_SCREEN_DISPLAY") && !hidden) {
          hidden = hidden_screen();
          if (!hidden) return; // The display is still coming up.
      }
      for (NSWindow *w in NSApp.windows)
          if (w.visible) keep_hidden(w);
      // At most once a second, so a window manager that keeps resizing the
      // window cannot starve the app; `restored` makes such a fight visible.
      NSRect now = window.frame;
      if (hidden && window && !NSIsEmptyRect(placed) && CFAbsoluteTimeGetCurrent() - last_restore > 1
          && (fabs(NSWidth(now) - NSWidth(placed)) > 1 || fabs(NSHeight(now) - NSHeight(placed)) > 1
              || fabs(NSMinX(now) - NSMinX(placed)) > 1 || fabs(NSMinY(now) - NSMinY(placed)) > 1)) {
          last_restore = CFAbsoluteTimeGetCurrent();
          restored++;
          [window setFrame:placed display:YES];
      }
      nudge_gpu();
      if (!window)
          for (NSWindow *w in NSApp.windows)
              if (w.visible && w.canBecomeKeyWindow) { window = w; break; }
      NSString *request = [dir stringByAppendingPathComponent:@"request"];
      NSString *command = [NSString stringWithContentsOfFile:request encoding:NSUTF8StringEncoding error:nil];
      if (!command || !window) return;
      handle(command, dir);
      NSMutableArray *windows = [NSMutableArray array];
      for (NSWindow *w in others())
          [windows addObject:@{@"window": @(w.windowNumber), @"frame": NSStringFromRect(w.frame),
                               @"key": @(w.isKeyWindow), @"title": w.title ?: @""}];
      NSDictionary *reply = @{@"window": @(window.windowNumber), @"frame": NSStringFromRect(window.frame),
                              @"screen": NSStringFromRect(window.screen.frame), @"key": @(window.isKeyWindow),
                              @"visible": NSStringFromRect(window.screen.visibleFrame),
                              @"restored": @(restored),
                              @"marked": @(marked),
                              @"backing": @[@(window.backingScaleFactor), @(window.screen.backingScaleFactor)],
                              @"active": @(NSApp.isActive),
                              @"key_window": NSApp.keyWindow ? @{@"window": @(NSApp.keyWindow.windowNumber),
                                  @"class": NSStringFromClass(NSApp.keyWindow.class), @"visible": @(NSApp.keyWindow.visible),
                                  @"frame": NSStringFromRect(NSApp.keyWindow.frame)} : [NSNull null],
                              @"others": windows};
      [[NSFileManager defaultManager] removeItemAtPath:request error:nil];
      [[NSJSONSerialization dataWithJSONObject:reply options:0 error:nil]
          writeToFile:[dir stringByAppendingPathComponent:@"reply"] atomically:YES];
    });
    dispatch_resume(timer);
}
