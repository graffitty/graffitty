#import <AppKit/AppKit.h>
#import <objc/runtime.h>
#include <assert.h>

extern void *gft_monitor_pinch(NSView *, const void *,
    void (*)(const void *, float, float, float, float, float, float, float));
extern void gft_remove_pinch_monitor(void *);

extern void *gft_install_sidecar(NSView *, const void *,
    void (*)(const void *, int, int, float, float));
extern void gft_remove_sidecar(void *);
static void contact(const void *sender, int index, int phase, float x, float y) {
    assert(false && "Indirect trackpad input reached Sidecar");
}

extern void gft_set_tab_strip_controls(NSView *, const double (*)[4], size_t, double);

@interface GPUIView : NSView
@property int downs, drags, ups;
@end
@implementation GPUIView
- (BOOL)isFlipped { return YES; }
- (void)mouseDown:(NSEvent *)e { ++_downs; }
- (void)mouseDragged:(NSEvent *)e { ++_drags; }
- (void)mouseUp:(NSEvent *)e { ++_ups; }
@end

@interface Finger : NSTouch
@property NSPoint normalizedPosition;
@end
@implementation Finger
@synthesize normalizedPosition;
- (NSSize)deviceSize { return NSMakeSize(100, 100); }
@end

@interface Gesture : NSEvent
@property NSSet<NSTouch *> *contacts;
@property NSView *surface;
@end
@implementation Gesture
- (NSSet<NSTouch *> *)touchesMatchingPhase:(NSTouchPhase)phase inView:(NSView *)view {
    assert(view == self.surface && phase == NSTouchPhaseTouching);
    return self.contacts;
}
- (NSWindow *)window { return self.surface.window; }
- (NSPoint)locationInWindow { return NSMakePoint(100, 100); }
- (NSEventType)type { return NSEventTypeMagnify; }
- (NSEventPhase)phase { return NSEventPhaseChanged; }
- (CGFloat)magnification { return 0.125; }
@end

// Capture the actual monitor without injecting events into the desktop.
typedef NSEvent *(^Handler)(NSEvent *);
static Handler magnify;
static id capture(id obj, SEL cmd, NSEventMask mask, Handler handler) {
    assert(mask & NSEventMaskMagnify);
    magnify = [handler copy];
    return [NSObject new];
}
static void removeToken(id obj, SEL cmd, id token) { magnify = nil; }
// Exercise the actual event monitor without moving a desktop window.
@interface DragWindow : NSWindow
@property int moves;
@end
@implementation DragWindow
- (BOOL)isKeyWindow { return YES; }
- (NSRect)contentLayoutRect { return NSMakeRect(0, 0, 600, 368); }
- (void)performWindowDragWithEvent:(NSEvent *)event { ++_moves; }
@end

@interface Press : NSEvent
@property NSWindow *target;
@property NSPoint at;
@property NSEventType kind;
@end
@implementation Press
- (NSWindow *)window { return _target; }
- (NSPoint)locationInWindow { return _at; }
- (NSEventType)type { return _kind; }
- (NSInteger)clickCount { return 1; }
- (NSEventModifierFlags)modifierFlags { return 0; }
@end

static Handler titleMouse;
static id captureTitle(id obj, SEL cmd, NSEventMask mask, Handler handler) {
    assert(mask & NSEventMaskLeftMouseDown);
    titleMouse = [handler copy];
    return [NSObject new];
}

static void testTitleDrag(void) {
    DragWindow *w = [[DragWindow alloc] initWithContentRect:NSMakeRect(0, 0, 600, 400)
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskResizable | NSWindowStyleMaskFullSizeContentView
        backing:NSBackingStoreBuffered defer:YES];
    GPUIView *v = [[GPUIView alloc] initWithFrame:w.contentView.bounds];
    w.contentView = v;
    double controls[][4] = {{81,11,28,28}, {117,8,200,34}, {320,8,200,34}, {527,11,28,28}};
    gft_set_tab_strip_controls(v, controls, 4, 42);
    Press *e = [Press new];
    e.target = w;
    e.kind = NSEventTypeLeftMouseDown;
    NSButton *close = [w standardWindowButton:NSWindowCloseButton];
    NSPoint center = [close convertPoint:NSMakePoint(NSMidX(close.bounds), NSMidY(close.bounds)) toView:nil];
    e.at = center;
    assert(titleMouse(e) == e && w.moves == 0);
    // Hovering a tab suspends movement. Crossing the resize edge must
    // return the original press to AppKit even after such a hover.
    NSPoint edges[] = {{180,0}, {180,3.5}, {2,2}, {598,2}, {1,20}, {599,20}};
    for (int i = 0; i < 6; ++i) {
        e.kind = NSEventTypeMouseMoved;
        e.at = [v convertPoint:NSMakePoint(180, 20) toView:nil];
        assert(titleMouse(e) == e && !w.movable);
        e.kind = NSEventTypeLeftMouseDown;
        e.at = [v convertPoint:edges[i] toView:nil];
        assert(titleMouse(e) == e && w.movable && w.moves == 0);
    }
    NSPoint gaps[] = {{180,5}, {113,20}, {center.x,5}, {318,20}, {570,15}};
    for (int i = 0; i < 5; ++i) {
        e.at = [v convertPoint:gaps[i] toView:nil];
        assert(!titleMouse(e) && w.moves == i + 1);
    }
    for (int i = 0; i < 4; ++i) {
        e.kind = NSEventTypeLeftMouseDown;
        e.at = [v convertPoint:NSMakePoint(controls[i][0] + 10, 20) toView:nil];
        assert(!titleMouse(e) && !w.movable);
        e.kind = NSEventTypeLeftMouseDragged;
        e.at = [v convertPoint:NSMakePoint(113, 20) toView:nil];
        assert(!titleMouse(e));
        e.kind = NSEventTypeLeftMouseUp;
        assert(!titleMouse(e) && w.movable);
    }
    assert(w.moves == 5 && v.downs == 4 && v.drags == 4 && v.ups == 4);
    e.kind = NSEventTypeLeftMouseDown;
    e.at = [v convertPoint:NSMakePoint(180, 43) toView:nil];
    assert(titleMouse(e) == e && w.moves == 5);
    titleMouse = nil;
}
static int count;
static float zoom, x, dx;
static void packet(const void *sender, float z, float cx, float cy, float pan, float dy, float ax, float ay) {
    count++;
    zoom = z;
    x = cx;
    dx = pan;
}
int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 600, 400)
            styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:YES];
        GPUIView *view = [[GPUIView alloc] initWithFrame:window.contentView.bounds];
        window.contentView = view;
        void *screen = gft_install_sidecar(view, NULL, contact);
        if (@available(macOS 27.0, *)) {
            assert(screen && view.gestureRecognizers.count == 1);
            assert(view.gestureRecognizers.firstObject.allowedTouchTypes == NSTouchTypeMaskDirect);
        } else {
            assert(!screen);
        }
        Method add = class_getClassMethod(NSEvent.class, @selector(addLocalMonitorForEventsMatchingMask:handler:));
        Method remove = class_getClassMethod(NSEvent.class, @selector(removeMonitor:));
        IMP oldAdd = method_setImplementation(add, (IMP)capture);
        IMP oldRemove = method_setImplementation(remove, (IMP)removeToken);
        void *token = gft_monitor_pinch(view, NULL, packet);
        Gesture *e = [Gesture new];
        e.surface = view;
        Finger *a = [Finger new], *b = [Finger new];
        a.normalizedPosition = NSMakePoint(.2, .5);
        b.normalizedPosition = NSMakePoint(.5, .5);
        e.contacts = [NSSet setWithObjects:a, b, nil];
        [view touchesBeganWithEvent:e];
        magnify(e);
        assert(count == 1 && zoom == 1.125);
        float start = x;
        b.normalizedPosition = NSMakePoint(.55, .5);
        [view touchesMovedWithEvent:e];
        assert(count == 1);
        a.normalizedPosition = NSMakePoint(.22, .5);
        b.normalizedPosition = NSMakePoint(.60, .5);
        [view touchesMovedWithEvent:e];
        assert(count == 2 && dx == 12 && x == start);
        magnify(e);
        assert(count == 3 && zoom == 1.125 && x == start + 12);
        [view touchesCancelledWithEvent:e];
        [view touchesBeganWithEvent:e];
        a.normalizedPosition = NSMakePoint(.25, .5);
        b.normalizedPosition = NSMakePoint(.63, .5);
        [view touchesMovedWithEvent:e];
        assert(count == 3);
        gft_remove_pinch_monitor(token);
        gft_remove_sidecar(screen);
        assert(view.gestureRecognizers.count == 0);
        method_setImplementation(add, (IMP)captureTitle);
        @autoreleasepool { testTitleDrag(); }
        method_setImplementation(add, oldAdd);
        method_setImplementation(remove, oldRemove);
    }
}
