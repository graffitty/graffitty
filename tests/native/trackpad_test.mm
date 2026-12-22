#import <AppKit/AppKit.h>
#include <cassert>
#include <cmath>
#include <vector>
extern "C" void graffitty_install_trackpad();
struct Packet { double px, py, cx, cy, factor, x, y; void *window; };
static std::vector<Packet> packets;
struct Contact { int index, phase; double x, y, dx, dy; };
static std::vector<Contact> contacts;
extern "C" void graffitty_screen_touch(void *, double, double, int index, int phase,
    double x, double y, double dx, double dy) {
    contacts.push_back({index, phase, x, y, dx, dy});
}
static int scrolls = 0;
extern "C" void graffitty_trackpad_event(void *window, double, double, double x, double y,
    double px, double py, double cx, double cy, double factor) {
    packets.push_back({px, py, cx, cy, factor, x, y, window});
}
// This fixture exercises pinch routing; ordinary scrolling stays with Godot.
extern "C" bool graffitty_pan_event(void *, double, double, double, double,
    double, double, uint64_t, uint64_t, uint64_t, double) { return false; }
@interface GodotContentView : NSView
@end
@implementation GodotContentView
- (void)magnifyWithEvent:(NSEvent *)event { assert(false && "Native bridge owns magnification"); }
- (void)scrollWheel:(NSEvent *)event { scrolls++; }
@end
@interface TestTouch : NSTouch
@property NSPoint point;
@property NSTouchType type;
@end
@implementation TestTouch
- (id<NSObject, NSCopying>)identity { return @(self.hash); }
- (NSPoint)locationInView:(NSView *)view { return self.point; }
- (NSPoint)normalizedPosition { return self.point; }
- (NSSize)deviceSize { return NSMakeSize(100, 100); }
@end
@interface TestGesture : NSEvent
@property NSSet<NSTouch *> *points;
@property NSEventPhase testPhase;
@property CGFloat amount;
@property BOOL forbidTouches;
@end
@implementation TestGesture
- (NSSet<NSTouch *> *)touchesMatchingPhase:(NSTouchPhase)phase inView:(NSView *)view {
    assert(!self.forbidTouches && "Magnify callbacks must never query raw touches");
    return self.points;
}
- (NSPoint)locationInWindow { return NSMakePoint(100, 100); }
- (NSEventPhase)phase { return self.testPhase; }
- (CGFloat)magnification { return self.amount; }
@end
// AppKit validates transitions only while dispatching a native input stream.
// Supply that state storage when invoking recognizer callbacks in isolation.
@interface GraffittyScreenTouch : NSGestureRecognizer
@property(copy) void (^receive)(NSWindow *, double, double, int, int, double, double, double, double);
@end
@interface TestScreenTouch : GraffittyScreenTouch
@end
@implementation TestScreenTouch {
    NSGestureRecognizerState _testState;
}
- (NSGestureRecognizerState)state { return _testState; }
- (void)setState:(NSGestureRecognizerState)value { _testState = value; }
@end
int main() {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 600, 400)
            styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        GodotContentView *view = [[GodotContentView alloc] initWithFrame:NSMakeRect(0, 0, 600, 400)];
        window.contentView = view;
        assert(!window.isKeyWindow); // Direct callbacks do not establish native event delivery.
        graffitty_install_trackpad();
        graffitty_install_trackpad(); // Installing for another terminal must be idempotent.
        TestTouch *a = [TestTouch new], *b = [TestTouch new];
        if (@available(macOS 27.0, *)) {
            GodotContentView *lateView = [[GodotContentView alloc] initWithFrame:view.bounds];
            [view addSubview:lateView];
            assert(lateView.gestureRecognizers.count == 1);
            [lateView removeFromSuperview];
            assert(view.gestureRecognizers.count == 1);
            assert([view.gestureRecognizers.firstObject isKindOfClass:GraffittyScreenTouch.class]);
            TestScreenTouch *screen = [TestScreenTouch new];
            screen.receive = ((GraffittyScreenTouch *)view.gestureRecognizers.firstObject).receive;
            [view addGestureRecognizer:screen];
            assert(screen.allowedTouchTypes == NSTouchTypeMaskDirect);
            assert(![screen.delegate gestureRecognizer:screen shouldAttemptToRecognizeWithEvent:[TestGesture new]]);
            a.type = NSTouchTypeIndirect;
            assert(![screen.delegate gestureRecognizer:screen shouldReceiveTouch:a]);
            a.type = b.type = NSTouchTypeDirect;
            assert([screen.delegate gestureRecognizer:screen shouldReceiveTouch:a]);
            TestGesture *input = [TestGesture new];
            a.point = NSMakePoint(50, 80);
            input.points = [NSSet setWithObject:a];
            [screen touchesBeganWithEvent:input];
            assert(screen.state == NSGestureRecognizerStateBegan);
            assert(contacts.size() == 1 && contacts.back().phase == 0);
            assert(contacts.back().x == 50 && contacts.back().y == 320);
            int first = contacts.back().index;
            a.point = NSMakePoint(53, 90);
            [screen touchesMovedWithEvent:input];
            assert(contacts.back().index == first && contacts.back().phase == 1);
            assert(contacts.back().dx == 3 && contacts.back().dy == -10);
            b.point = NSMakePoint(150, 80);
            input.points = [NSSet setWithObject:b];
            [screen touchesBeganWithEvent:input];
            int second = contacts.back().index;
            assert(second != first && contacts.back().phase == 0);
            b.point = NSMakePoint(170, 90);
            [screen touchesMovedWithEvent:input];
            assert(contacts.back().dx == 20 && contacts.back().dy == -10);
            [screen touchesEndedWithEvent:input];
            assert(contacts.back().index == second && contacts.back().phase == 2);
            assert(screen.state == NSGestureRecognizerStateChanged);
            [screen touchesCancelledWithEvent:input];
            assert(contacts.size() == 6 && contacts.back().index == first && contacts.back().phase == 3);
            assert(packets.empty());
            packets.clear();
        }
        a.type = b.type = NSTouchTypeIndirect;
        a.point = NSMakePoint(.2, .4); b.point = NSMakePoint(.6, .4);
        TestGesture *event = [TestGesture new];
        event.points = [NSSet setWithObjects:a, b, nil];
        [view scrollWheel:event]; assert(scrolls == 1);
        [view touchesBeganWithEvent:event];
        event.testPhase = NSEventPhaseBegan; event.amount = .2;
        event.forbidTouches = YES;
        [view magnifyWithEvent:event];
        event.forbidTouches = NO;
        assert(packets.size() == 1 && std::abs(packets.back().factor - 1.2) < 1e-6);
        // An asymmetric expansion has centroid motion but no shared pan.
        b.point = NSMakePoint(.7, .4);
        [view touchesMovedWithEvent:event]; assert(packets.size() == 1);
        b.point = NSMakePoint(.6, .4);
        [view touchesMovedWithEvent:event]; assert(packets.size() == 1);
        a.point = NSMakePoint(.3, .5); b.point = NSMakePoint(.7, .5);
        [view touchesMovedWithEvent:event];
        assert(packets.size() == 2);
        // Ten trackpad points translate sixty view points in both axes.
        assert(std::abs(packets.back().cx - packets.back().px - 60) < 1e-6);
        assert(std::abs(packets.back().cy - packets.back().py + 60) < 1e-6);
        [view scrollWheel:event]; assert(scrolls == 1); // No doubled pan.
        event.testPhase = NSEventPhaseEnded; event.amount = 0;
        event.forbidTouches = YES;
        [view magnifyWithEvent:event];
        event.forbidTouches = NO;
        [view scrollWheel:event]; assert(scrolls == 1);
        // Pan continues after native magnification ends, at the same anchor.
        a.point = NSMakePoint(.4, .6); b.point = NSMakePoint(.8, .6);
        [view touchesMovedWithEvent:event];
        assert(packets.size() == 3);
        assert(std::abs(packets.back().cx - packets.back().px - 60) < 1e-6);
        assert(std::abs(packets.back().cy - packets.back().py + 60) < 1e-6);
        auto center = packets.back();
        event.testPhase = NSEventPhaseBegan; event.amount = .1;
        event.forbidTouches = YES;
        [view magnifyWithEvent:event];
        event.forbidTouches = NO;
        assert(packets.back().cx == center.cx && packets.back().cy == center.cy);
        // Lifting one finger restores ordinary scrolling immediately.
        event.points = [NSSet setWithObject:a];
        [view touchesEndedWithEvent:event];
        [view scrollWheel:event]; assert(scrolls == 2);
        auto released = packets.size();
        event.testPhase = NSEventPhaseEnded; event.amount = 0;
        [view magnifyWithEvent:event];
        assert(packets.size() == released);
        [view scrollWheel:event]; assert(scrolls == 3);
        // Native-only devices must not leave scrolling suppressed on gesture end.
        event.testPhase = NSEventPhaseBegan; event.amount = .1;
        event.forbidTouches = YES;
        [view magnifyWithEvent:event];
        event.testPhase = NSEventPhaseEnded; event.amount = 0;
        [view magnifyWithEvent:event];
        event.forbidTouches = NO;
        [view scrollWheel:event]; assert(scrolls == 4);
        event.points = [NSSet setWithObjects:a, b, nil];
        [view touchesBeganWithEvent:event];
        event.testPhase = NSEventPhaseBegan; event.amount = .1;
        [view magnifyWithEvent:event];
        auto count = packets.size();
        [view touchesCancelledWithEvent:event];
        [view scrollWheel:event]; assert(scrolls == 5);
        a.point = NSMakePoint(.5, .7); b.point = NSMakePoint(.9, .7);
        [view touchesMovedWithEvent:event]; assert(packets.size() == count);
        assert(!window.isKeyWindow); // Native handlers must not activate their window.
        puts("PASS native Mac touch-only sampling, continuous pan, anchor retention, lift, native-only zoom, and cancellation");
    }
}
