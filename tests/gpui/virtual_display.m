// A hidden test display. Screen checks put the apps' windows here, so they
// run without covering or taking focus from the user's own screens.
//
// Usage: virtual_display [WIDTH HEIGHT]   (points; default 1280 800)
// Prints "ID X Y WIDTH HEIGHT" (the display's global frame in points) once
// it is active, or "0" on failure. The display exists until stdin closes or
// the process gets SIGTERM.
//
// The activation sequence, mirror guard and Retina modes are adapted from
// the author's macOS display helper (vd_helper.m). For `snap2x-` captures,
// the display uses two pixels per point along each axis.
// It shares one point of edge with a corner of
// the main display, so the pointer cannot wander onto it.
//
// Build: xcrun clang -fobjc-arc -framework AppKit -framework CoreGraphics \
//   -F/System/Library/PrivateFrameworks -framework SkyLight virtual_display.m
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <signal.h>
#include <sys/file.h>
#include <unistd.h>

@interface CGVirtualDisplayMode: NSObject
- (instancetype)initWithWidth:(unsigned int)width height:(unsigned int)height refreshRate:(double)refreshRate;
@end

@interface CGVirtualDisplaySettings: NSObject
@property (nonatomic) unsigned int hiDPI;
@property (retain, nonatomic) NSArray *modes;
@end

@interface CGVirtualDisplayDescriptor: NSObject
@property (retain, nonatomic) NSString *name;
@property (nonatomic) unsigned int vendorID;
@property (nonatomic) unsigned int productID;
@property (nonatomic) unsigned int serialNum;
@property (nonatomic) unsigned int maxPixelsWide;
@property (nonatomic) unsigned int maxPixelsHigh;
@property (nonatomic) CGSize sizeInMillimeters;
@property (nonatomic) CGPoint whitePoint;
@property (nonatomic) CGPoint redPrimary;
@property (nonatomic) CGPoint greenPrimary;
@property (nonatomic) CGPoint bluePrimary;
- (void)setDispatchQueue:(dispatch_queue_t)queue;
@end

@interface CGVirtualDisplay: NSObject
@property (readonly, nonatomic) unsigned int displayID;
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)descriptor;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)settings;
@end

extern CGError SLSBeginDisplayConfiguration(CGDisplayConfigRef *);
extern CGError SLSConfigureDisplayEnabled(CGDisplayConfigRef, CGDirectDisplayID, bool);
extern CGError SLSConfigureDisplayOrigin(CGDisplayConfigRef, CGDirectDisplayID, int32_t, int32_t);
extern CGError SLSCompleteDisplayConfiguration(CGDisplayConfigRef, CGConfigureOption, uint32_t);

static CGVirtualDisplay *display;

static void fail(const char *why) {
    fprintf(stderr, "virtual_display: %s\n", why);
    printf("0\n");
    fflush(stdout);
    exit(1);
}

// ColorSync persists a profile for every distinct display serial. Reuse the
// first free identity across runs, including when tests run concurrently.
static unsigned display_serial(void) {
    for (unsigned slot = 1; slot <= 32; ++slot) {
        NSString *name = [NSString stringWithFormat:@"graffitty-display-%u.lock", slot];
        NSString *path = [NSTemporaryDirectory() stringByAppendingPathComponent:name];
        int fd = open(path.fileSystemRepresentation, O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (fd < 0) fail("could not open display lock");
        // Keep the lock until this helper exits. Never unlink a shared lock.
        if (flock(fd, LOCK_EX | LOCK_NB) == 0) return 0x47460000u + slot;
        close(fd);
    }
    fail("no free test display identity");
    return 0;
}

static BOOL active(CGDirectDisplayID id) {
    CGDirectDisplayID list[32];
    uint32_t count = 0;
    if (CGGetActiveDisplayList(32, list, &count) != kCGErrorSuccess) return NO;
    for (uint32_t i = 0; i < count; i++)
        if (list[i] == id) return YES;
    return NO;
}

/// A corner of the main display where a WIDTH x HEIGHT display overlaps no
/// other display.
static CGPoint corner(CGDirectDisplayID self, double width, double height) {
    CGRect main = CGDisplayBounds(CGMainDisplayID());
    CGPoint corners[] = {
        {CGRectGetMaxX(main), CGRectGetMaxY(main)}, {CGRectGetMinX(main) - width, CGRectGetMaxY(main)},
        {CGRectGetMaxX(main), CGRectGetMinY(main) - height}, {CGRectGetMinX(main) - width, CGRectGetMinY(main) - height},
    };
    CGDirectDisplayID list[32];
    uint32_t count = 0;
    CGGetActiveDisplayList(32, list, &count);
    for (int c = 0; c < 4; c++) {
        CGRect frame = CGRectMake(corners[c].x, corners[c].y, width, height);
        BOOL clear = YES;
        for (uint32_t i = 0; i < count; i++)
            if (list[i] != self && CGRectIntersectsRect(CGRectInset(CGDisplayBounds(list[i]), 1, 1), frame)) clear = NO;
        if (clear) return corners[c];
    }
    return corners[0];
}

/// macOS may mirror a new display or make it the main one; undo both.
static void unmirror(CGDirectDisplayID id, CGDirectDisplayID main) {
    CGDisplayConfigRef config = NULL;
    if (CGBeginDisplayConfiguration(&config) != kCGErrorSuccess || !config) return;
    if (CGDisplayMirrorsDisplay(main) == id) CGConfigureDisplayMirrorOfDisplay(config, main, kCGNullDirectDisplay);
    if (CGDisplayIsInMirrorSet(id) || CGDisplayMirrorsDisplay(id)) CGConfigureDisplayMirrorOfDisplay(config, id, kCGNullDirectDisplay);
    if (CGMainDisplayID() == id) CGConfigureDisplayOrigin(config, main, 0, 0);
    CGCompleteDisplayConfiguration(config, kCGConfigureForSession);
}

/// Select the WIDTH x HEIGHT point mode backed at 2x; macOS starts at 1x.
static void retina(CGDirectDisplayID id, int width, int height) {
    NSDictionary *options = @{(NSString *)kCGDisplayShowDuplicateLowResolutionModes: @YES};
    CFArrayRef modes = CGDisplayCopyAllDisplayModes(id, (__bridge CFDictionaryRef)options);
    if (!modes) return;
    for (CFIndex i = 0; i < CFArrayGetCount(modes); i++) {
        CGDisplayModeRef mode = (CGDisplayModeRef)CFArrayGetValueAtIndex(modes, i);
        if ((int)CGDisplayModeGetWidth(mode) == width && (int)CGDisplayModeGetPixelWidth(mode) == width * 2
            && (int)CGDisplayModeGetHeight(mode) == height) {
            CGDisplaySetDisplayMode(id, mode, NULL);
            break;
        }
    }
    CFRelease(modes);
    for (int i = 0; i < 80 && (int)CGDisplayPixelsWide(id) != width; i++) usleep(25000);
}

/// Move the display to `origin`. WindowServer snaps a display that only
/// touches at a corner back to a full edge, so `origin` shares one point of
/// edge with the main display.
static void move_to(CGDirectDisplayID id, CGPoint origin) {
    CGDisplayConfigRef config = NULL;
    if (CGBeginDisplayConfiguration(&config) != kCGErrorSuccess || !config) return;
    CGConfigureDisplayOrigin(config, id, (int32_t)origin.x, (int32_t)origin.y);
    CGCompleteDisplayConfiguration(config, kCGConfigureForSession);
}

static void stop(int signal) {
    (void)signal;
    exit(0);
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        int width = argc == 3 ? atoi(argv[1]) : 1280, height = argc == 3 ? atoi(argv[2]) : 800;
        if (width < 320 || height < 240 || width > 3840 || height > 2160) fail("size out of range");
        if (!NSClassFromString(@"CGVirtualDisplay")) fail("CGVirtualDisplay is unavailable");
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        signal(SIGTERM, stop);
        signal(SIGINT, stop);
        signal(SIGHUP, stop);
        CGDirectDisplayID main = CGMainDisplayID();

        CGVirtualDisplayDescriptor *descriptor = [CGVirtualDisplayDescriptor new];
        descriptor.name = @"Graffitty test display";
        descriptor.vendorID = 0x4746;
        descriptor.productID = 1;
        descriptor.serialNum = display_serial();
        descriptor.maxPixelsWide = (unsigned)width * 2;
        descriptor.maxPixelsHigh = (unsigned)height * 2;
        // A plausible 27" panel: WindowServer rejects implausible sizes.
        descriptor.sizeInMillimeters = CGSizeMake(597, 336);
        descriptor.whitePoint = CGPointMake(0.3127, 0.3290);
        descriptor.redPrimary = CGPointMake(0.64, 0.33);
        descriptor.greenPrimary = CGPointMake(0.30, 0.60);
        descriptor.bluePrimary = CGPointMake(0.15, 0.06);
        [descriptor setDispatchQueue:dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0)];

        // Retina: the pixel mode backs the point mode at 2x.
        CGVirtualDisplaySettings *settings = [CGVirtualDisplaySettings new];
        settings.hiDPI = 1;
        settings.modes = @[
            [[CGVirtualDisplayMode alloc] initWithWidth:(unsigned)width * 2 height:(unsigned)height * 2 refreshRate:60],
            [[CGVirtualDisplayMode alloc] initWithWidth:(unsigned)width height:(unsigned)height refreshRate:60],
        ];
        display = [[CGVirtualDisplay alloc] initWithDescriptor:descriptor];
        if (!display || ![display applySettings:settings] || !display.displayID) fail("could not create the display");
        CGDirectDisplayID id = display.displayID;

        CGPoint origin = corner(id, width, height);
        CGDisplayConfigRef config = NULL;
        if (SLSBeginDisplayConfiguration(&config) == kCGErrorSuccess && config) {
            SLSConfigureDisplayEnabled(config, id, true);
            SLSConfigureDisplayOrigin(config, id, (int32_t)origin.x, (int32_t)origin.y);
            SLSCompleteDisplayConfiguration(config, kCGConfigureForSession, 0);
        }
        for (int i = 0; i < 80 && !active(id); i++) usleep(25000);
        unmirror(id, main);
        for (int i = 0; i < 80 && (!active(id) || CGDisplayIsInMirrorSet(id)); i++) usleep(25000);
        retina(id, width, height);
        CGRect bounds = CGDisplayBounds(main);
        origin = corner(id, width, height);
        // One point of shared edge, on the corner's side.
        origin.y += origin.y >= CGRectGetMaxY(bounds) ? -1 : 1;
        move_to(id, origin);
        for (int i = 0; i < 40 && !CGPointEqualToPoint(CGDisplayBounds(id).origin, origin); i++) usleep(25000);
        CGRect frame = CGDisplayBounds(id);
        if (!active(id) || CGDisplayIsInMirrorSet(id) || CGMainDisplayID() != main) {
            display = nil;
            fail("the display did not become a separate, non-main display");
        }
        printf("%u %.0f %.0f %.0f %.0f\n", id, frame.origin.x, frame.origin.y, frame.size.width, frame.size.height);
        fflush(stdout);

        dispatch_async(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
            char c;
            while (read(STDIN_FILENO, &c, 1) > 0) {}
            exit(0);
        });
        [[NSRunLoop mainRunLoop] run];
    }
    return 0;
}
