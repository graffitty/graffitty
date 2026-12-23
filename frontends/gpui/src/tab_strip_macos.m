// AppKit handles left clicks in a titled window's drag region before GPUI sees them.
#import <AppKit/AppKit.h>
#import <objc/runtime.h>
#import <Carbon/Carbon.h>

@interface GFTTabStripInput : NSObject
@property(copy) NSData *controls;
@property CGFloat barHeight;
@property BOOL pressed;
@property BOOL suspendedMove;
@property(strong) id monitor;
@property(weak) NSWindow *suspendedWindow;
@property(weak) NSView *view;
@property(strong) NSTrackingArea *area;
- (void)restoreMovement;
@end

@implementation GFTTabStripInput
- (void)restoreMovement {
    if (_suspendedMove) _suspendedWindow.movable = YES;
    _suspendedMove = NO;
    _suspendedWindow = nil;
}
- (void)windowInactive:(NSNotification *)notification {
    if (notification.object == _view.window || notification.object == _suspendedWindow) {
        // A preview or drop target can become key mid-drag. The original
        // view must continue forwarding the captured release.
        if (_pressed && [notification.name isEqualToString:NSWindowDidResignKeyNotification]
            && (NSEvent.pressedMouseButtons & 1)) return;
        _pressed = NO;
        [self restoreMovement];
    }
}
- (void)mouseExited:(NSEvent *)event {
    if (!_pressed) [self restoreMovement];
}
- (void)dealloc {
    [self restoreMovement];
    if (_area) [_view removeTrackingArea:_area];
    [NSNotificationCenter.defaultCenter removeObserver:self];
    if (_monitor) [NSEvent removeMonitor:_monitor];
}
@end

void gft_set_tab_strip_controls(NSView *view, const double (*rects)[4], size_t count, double height) {
    static char association;
    GFTTabStripInput *input = objc_getAssociatedObject(view, &association);
    if (!input) {
        input = [GFTTabStripInput new];
        objc_setAssociatedObject(view, &association, input, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        input.view = view;
        input.area = [[NSTrackingArea alloc] initWithRect:NSZeroRect options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect owner:input userInfo:nil];
        [view addTrackingArea:input.area];
        for (NSString *name in @[NSWindowDidResignKeyNotification, NSWindowWillCloseNotification]) {
            [NSNotificationCenter.defaultCenter addObserver:input selector:@selector(windowInactive:) name:name object:nil];
        }
        __weak GFTTabStripInput *weakInput = input;
        __weak NSView *weakView = view;
        NSEventMask mask = NSEventMaskMouseMoved | NSEventMaskLeftMouseDown | NSEventMaskLeftMouseDragged | NSEventMaskLeftMouseUp;
        input.monitor = [NSEvent addLocalMonitorForEventsMatchingMask:mask handler:^NSEvent *(NSEvent *event) {
            NSView *surface = weakView;
            GFTTabStripInput *state = weakInput;
            NSWindow *window = surface.window;
            if (!window || event.window != window || !state) return event;
            if (event.type != NSEventTypeLeftMouseDragged) {
                NSPoint p = [surface convertPoint:event.locationInWindow fromView:nil];
                if (!surface.isFlipped) p.y = NSMaxY(surface.bounds) - p.y;
                BOOL inBar = p.y >= 0 && p.y < state.barHeight && p.x >= 0 && p.x < NSWidth(surface.bounds);
                // AppKit owns resize presses along the frame, including both
                // upper corners. Keep the lower half of the 8 pt tab margin draggable.
                if ((window.styleMask & NSWindowStyleMaskResizable) &&
                    (p.y < 4 || p.x < 4 || p.x >= NSWidth(surface.bounds) - 4))
                    inBar = NO;
                BOOL control = NO;
                const NSRect *targets = state.controls.bytes;
                for (NSUInteger i = 0; inBar && i < state.controls.length / sizeof(NSRect); ++i) {
                    if (NSPointInRect(p, targets[i])) {
                        control = YES;
                        break;
                    }
                }
                BOOL overControls = control && event.locationInWindow.y >= NSMaxY(window.contentLayoutRect);
                // WindowServer can start moving the title bar before the drag reaches GPUI.
                if (overControls && window.movable) {
                    window.movable = NO;
                    state.suspendedWindow = window;
                    state.suspendedMove = YES;
                } else if (!overControls && state.suspendedMove && (!state.pressed || event.type == NSEventTypeLeftMouseUp)) {
                    [state restoreMovement];
                }
                if (event.type == NSEventTypeMouseMoved) return event;
                if (event.type == NSEventTypeLeftMouseDown) state.pressed = overControls;
                if (event.type == NSEventTypeLeftMouseDown && inBar && !control
                    && window.movable && !(window.styleMask & NSWindowStyleMaskFullScreen)
                    && !(event.modifierFlags & NSEventModifierFlagControl)) {
                    // Keep native buttons and the empty space above them distinct.
                    for (NSWindowButton kind = NSWindowCloseButton; kind <= NSWindowZoomButton; ++kind) {
                        NSButton *button = [window standardWindowButton:kind];
                        if (button && !button.hiddenOrHasHiddenAncestor &&
                            NSPointInRect([button convertPoint:event.locationInWindow fromView:nil], button.bounds))
                            return event;
                    }
                    if (event.clickCount == 2) {
                        NSString *action = [[NSUserDefaults standardUserDefaults] stringForKey:@"AppleActionOnDoubleClick"];
                        if ([action isEqualToString:@"Minimize"]) [window performMiniaturize:nil];
                        else if (![action isEqualToString:@"None"]) [window performZoom:nil];
                    } else {
                        [window performWindowDragWithEvent:event];
                    }
                    return nil;
                }
            }
            if (!state.pressed) return event;
            switch (event.type) {
                case NSEventTypeLeftMouseDown:
                    if (!window.isKeyWindow) [window makeKeyAndOrderFront:nil];
                    [surface mouseDown:event];
                    break;
                case NSEventTypeLeftMouseDragged: [surface mouseDragged:event]; break;
                case NSEventTypeLeftMouseUp:
                    state.pressed = NO;
                    [surface mouseUp:event];
                    break;
                default: return event;
            }
            return nil;
        }];
    }
    input.barHeight = height;
    _Static_assert(sizeof(NSRect) == sizeof(*rects), "expected four doubles per AppKit rect");
    input.controls = [NSData dataWithBytes:rects length:count * sizeof(*rects)];
}

#import "sidecar.h"

void *gft_install_sidecar(NSView *view, const void *sender,
                          void (*deliver)(const void *, int, int, float, float)) {
    if (@available(macOS 27.0, *)) {
        GraffittyScreenTouch *screen = [GraffittyScreenTouch new];
        screen.receive = ^(NSWindow *window, double w, double h, int index, int phase,
                           double x, double y, double dx, double dy) {
            deliver(sender, index, phase, x, y);
        };
        [view addGestureRecognizer:screen];
        return (__bridge_retained void *)screen;
    }
    return NULL;
}

void gft_remove_sidecar(void *token) {
    GraffittyScreenTouch *screen = (__bridge_transfer GraffittyScreenTouch *)token;
    screen.receive = nil;
    [screen.view removeGestureRecognizer:screen];
}

// AppKit associates indirect contacts with the receiving view during dispatch.
// A local event monitor runs before that association and can miss the pan.
static char pinchTouchKey;
typedef void (^PinchTouches)(NSEvent *, BOOL, BOOL);
typedef void (*GFTPinchDeliver)(const void *, float, float, float, float, float, float, float);

static void pinchTouches(NSView *view, SEL selector, NSEvent *event) {
    PinchTouches receive = objc_getAssociatedObject(view, &pinchTouchKey);
    if (receive) {
        receive(event,
                selector == @selector(touchesBeganWithEvent:),
                selector == @selector(touchesCancelledWithEvent:));
    }
    // GPUIView inherits these handlers from NSView. Preserve responder forwarding.
    IMP inherited = class_getMethodImplementation(NSView.class, selector);
    ((void (*)(id, SEL, NSEvent *))inherited)(view, selector, event);
}

@interface GFTPinchState : NSObject
@property(nonatomic) BOOL active;
@property(nonatomic) BOOL tracking;
@property(nonatomic) BOOL magnifyEnded;
@property(nonatomic) NSRect touchBounds;
// `anchor` is where the gesture began: it decides whether the gesture acts on
// the workspace. `center` moves with the shared finger motion and may leave
// the window without stopping the pan.
@property(nonatomic) NSPoint center;
@property(nonatomic) NSPoint anchor;
@property(nonatomic, copy) NSSet *touchIds;
- (void)reset;
- (void)handleTouchesCount:(NSUInteger)count
                     began:(BOOL)began
                 cancelled:(BOOL)cancelled
                        lo:(NSPoint)lo
                        hi:(NSPoint)hi
                  touchIds:(NSSet *)ids
                    sender:(const void *)sender
                   deliver:(GFTPinchDeliver)deliver;
- (BOOL)shouldSwallowScrollWheelWithPrecise:(BOOL)precise
                                      phase:(NSEventPhase)phase
                              momentumPhase:(NSEventPhase)momentumPhase;
- (void)handleMagnifyAtPoint:(NSPoint)point
               magnification:(CGFloat)magnification
                       phase:(NSEventPhase)phase
                      sender:(const void *)sender
                     deliver:(GFTPinchDeliver)deliver;
@end

@implementation GFTPinchState
- (void)reset {
    _active = NO;
    _tracking = NO;
    _magnifyEnded = NO;
    _touchIds = nil;
}

- (void)handleTouchesCount:(NSUInteger)count
                     began:(BOOL)began
                 cancelled:(BOOL)cancelled
                        lo:(NSPoint)lo
                        hi:(NSPoint)hi
                  touchIds:(NSSet *)ids
                    sender:(const void *)sender
                   deliver:(GFTPinchDeliver)deliver {
    // trackpad.mm: the pinch anchor starts at the pointer, and while both
    // fingers stay down it pans by the motion they share on each axis, times 6
    // (indirect trackpad travel is short). Magnification and pan stay
    // one-to-one; two-finger scrolling is held back during the pinch.
    static const CGFloat pinchPanGain = 6.0;
    if (cancelled || count != 2) {
        [self reset];
        return;
    }
    // If touchesEndedWithEvent: was missed, a new two-finger contact arrives via
    // touchesBeganWithEvent: or a different NSTouch.identity pair. Clear stale
    // pinch state instead of panning from old touchBounds or blocking scrolling.
    BOOL newContact = _tracking && (began || (_touchIds && (!ids || ![_touchIds isEqualToSet:ids])));
    if (newContact) {
        _active = NO;
        _magnifyEnded = NO;
    } else if (_tracking && _active) {
        // Only motion shared by both fingers pans: a still finger
        // plus a spreading one must not drag the zoom anchor.
        CGFloat (^shared)(CGFloat, CGFloat) = ^CGFloat(CGFloat a, CGFloat b) {
            return a * b > 0 ? copysign(MIN(fabs(a), fabs(b)), a) : 0;
        };
        NSPoint previous = _center;
        _center = NSMakePoint(
            previous.x + shared(lo.x - NSMinX(_touchBounds), hi.x - NSMaxX(_touchBounds)) * pinchPanGain,
            previous.y + shared(lo.y - NSMinY(_touchBounds), hi.y - NSMaxY(_touchBounds)) * pinchPanGain);
        if (!NSEqualPoints(previous, _center) && deliver) {
            deliver(sender, 1.0f, (float)previous.x, (float)previous.y,
                    (float)(_center.x - previous.x), (float)(_center.y - previous.y),
                    (float)_anchor.x, (float)_anchor.y);
        }
    }
    _touchBounds = NSMakeRect(lo.x, lo.y, hi.x - lo.x, hi.y - lo.y);
    _touchIds = [ids copy];
    _tracking = YES;
}

- (BOOL)shouldSwallowScrollWheelWithPrecise:(BOOL)precise
                                      phase:(NSEventPhase)phase
                              momentumPhase:(NSEventPhase)momentumPhase {
    if (!_active) return NO;
    // Discrete physical mouse wheels cannot originate from a trackpad pinch.
    BOOL discreteWheel = !precise && phase == NSEventPhaseNone && momentumPhase == NSEventPhaseNone;
    // Momentum scrolling only begins after fingers have lifted off the trackpad.
    BOOL postLiftMomentum = phase == NSEventPhaseNone && momentumPhase != NSEventPhaseNone;
    if (discreteWheel || (_magnifyEnded && postLiftMomentum)) {
        if (_magnifyEnded) [self reset];
        return NO;
    }
    return YES;
}

- (void)handleMagnifyAtPoint:(NSPoint)point
               magnification:(CGFloat)magnification
                       phase:(NSEventPhase)phase
                      sender:(const void *)sender
                     deliver:(GFTPinchDeliver)deliver {
    BOOL finishing = (phase & (NSEventPhaseEnded | NSEventPhaseCancelled)) != 0;
    if (!_active && finishing) return;
    if (!_active) {
        _center = _anchor = point;
        _active = YES;
        _magnifyEnded = NO;
    } else if (!finishing) {
        _magnifyEnded = NO;
    }
    if (magnification != 0.0 && deliver) {
        deliver(sender, (float)(1.0 + magnification), (float)_center.x, (float)_center.y,
                0.0f, 0.0f, (float)_anchor.x, (float)_anchor.y);
    }
    // Magnification can end before the fingers lift; keep panning
    // until they do. Devices without raw touches end with the gesture.
    if (phase & NSEventPhaseCancelled) {
        [self reset];
    } else if (finishing) {
        if (!_tracking) {
            [self reset];
        } else {
            _magnifyEnded = YES;
        }
    }
}
@end

static NSArray *gftPinchAddResetObservers(id (^windowProvider)(void), GFTPinchState *state) {
    NSNotificationCenter *notifications = NSNotificationCenter.defaultCenter;
    id resignKey = [notifications addObserverForName:NSWindowDidResignKeyNotification object:nil queue:nil usingBlock:^(NSNotification *note) {
        id window = windowProvider();
        if (window && note.object == window) [state reset];
    }];
    id willClose = [notifications addObserverForName:NSWindowWillCloseNotification object:nil queue:nil usingBlock:^(NSNotification *note) {
        id window = windowProvider();
        if (window && note.object == window) [state reset];
    }];
    id appInactive = [notifications addObserverForName:NSApplicationDidResignActiveNotification object:nil queue:nil usingBlock:^(NSNotification *note) {
        (void)note;
        [state reset];
    }];
    return @[resignKey, willClose, appInactive];
}

@interface GFTPinchMonitor : NSObject
@property(weak) NSView *view;
@property(strong) id events;
@property(strong) NSArray *observers;
@property(strong) id touches;
@end
@implementation GFTPinchMonitor
@end

// GPUI 0.2 does not expose AppKit magnification through its input event API.
void *gft_monitor_pinch(NSView *view, const void *sender,
                        void (*deliver)(const void *, float, float, float, float, float, float, float)) {
    __weak NSView *weakView = view;
    view.allowedTouchTypes |= NSTouchTypeMaskIndirect;
    GFTPinchState *state = [GFTPinchState new];
    PinchTouches receive = ^(NSEvent *event, BOOL began, BOOL cancelled) {
        if (cancelled) {
            [state reset];
            return;
        }
        NSSet<NSTouch *> *touches = [event touchesMatchingPhase:NSTouchPhaseTouching inView:weakView];
        if (touches.count != 2) {
            [state reset];
            return;
        }
        NSPoint lo = NSMakePoint(INFINITY, INFINITY), hi = NSMakePoint(-INFINITY, -INFINITY);
        NSMutableSet *ids = [NSMutableSet setWithCapacity:2];
        for (NSTouch *touch in touches) {
            id identity = touch.identity ? [touch.identity copyWithZone:NULL] : nil;
            if (identity) [ids addObject:identity];
            NSPoint p = NSMakePoint(touch.normalizedPosition.x * touch.deviceSize.width,
                                    -touch.normalizedPosition.y * touch.deviceSize.height);
            lo.x = MIN(lo.x, p.x); lo.y = MIN(lo.y, p.y);
            hi.x = MAX(hi.x, p.x); hi.y = MAX(hi.y, p.y);
        }
        [state handleTouchesCount:touches.count
                            began:began
                        cancelled:NO
                               lo:lo
                               hi:hi
                         touchIds:ids.count == 2 ? ids : nil
                           sender:sender
                          deliver:deliver];
    };
    Class surfaceClass = NSClassFromString(@"GPUIView");
    for (NSString *name in @[@"touchesBeganWithEvent:", @"touchesMovedWithEvent:",
                             @"touchesEndedWithEvent:", @"touchesCancelledWithEvent:"]) {
        SEL selector = NSSelectorFromString(name);
        Method method = class_getInstanceMethod(NSView.class, selector);
        if (surfaceClass) class_addMethod(surfaceClass, selector, (IMP)pinchTouches, method_getTypeEncoding(method));
    }
    objc_setAssociatedObject(view, &pinchTouchKey, receive, OBJC_ASSOCIATION_COPY_NONATOMIC);
    NSEventMask mask = NSEventMaskMagnify | NSEventMaskScrollWheel | NSEventMaskRightMouseDragged | NSEventMaskOtherMouseDragged;
    NSArray *observers = gftPinchAddResetObservers(^id { return weakView.window; }, state);
    id monitor = [NSEvent addLocalMonitorForEventsMatchingMask:mask
        handler:^NSEvent *(NSEvent *event) {
            NSView *surface = weakView;
            if (!surface.window || event.window != surface.window) {
                if (event.window && (event.type == NSEventTypeMagnify || event.type == NSEventTypeScrollWheel)) {
                    [state reset];
                }
                return event;
            }
            // GPUI decodes the button number, but registers only mouseDragged: with AppKit.
            if (event.type == NSEventTypeRightMouseDragged || event.type == NSEventTypeOtherMouseDragged) {
                [surface mouseDragged:event];
                return nil;
            }
            if (event.type == NSEventTypeScrollWheel) {
                return [state shouldSwallowScrollWheelWithPrecise:event.hasPreciseScrollingDeltas
                                                            phase:event.phase
                                                    momentumPhase:event.momentumPhase]
                           ? nil
                           : event;
            }
            // Magnify.
            NSPoint p = [surface convertPoint:event.locationInWindow fromView:nil];
            if (!surface.isFlipped) p.y = NSMaxY(surface.bounds) - p.y;
            [state handleMagnifyAtPoint:p
                          magnification:event.magnification
                                  phase:event.phase
                                 sender:sender
                                deliver:deliver];
            return nil;
        }];
    GFTPinchMonitor *token = [GFTPinchMonitor new];
    token.view = view;
    token.events = monitor;
    token.observers = observers;
    token.touches = objc_getAssociatedObject(view, &pinchTouchKey);
    return (__bridge_retained void *)token;
}

void gft_remove_pinch_monitor(void *monitor) {
    GFTPinchMonitor *token = (__bridge_transfer GFTPinchMonitor *)monitor;
    NSView *view = token.view;
    // A newer monitor of the same view keeps its own touches.
    if (view && objc_getAssociatedObject(view, &pinchTouchKey) == token.touches)
        objc_setAssociatedObject(view, &pinchTouchKey, nil, OBJC_ASSOCIATION_ASSIGN);
    [NSEvent removeMonitor:token.events];
    for (id observer in token.observers) {
        [NSNotificationCenter.defaultCenter removeObserver:observer];
    }
}

void *gft_pinch_state_new(void) {
    @autoreleasepool {
        return (__bridge_retained void *)[GFTPinchState new];
    }
}

void gft_pinch_state_free(void *ptr) {
    if (!ptr) return;
    @autoreleasepool {
        GFTPinchState *state = (__bridge_transfer GFTPinchState *)ptr;
        (void)state;
    }
}

bool gft_pinch_state_is_active(void *ptr) {
    GFTPinchState *state = (__bridge GFTPinchState *)ptr;
    return state.active;
}

bool gft_pinch_state_is_tracking(void *ptr) {
    GFTPinchState *state = (__bridge GFTPinchState *)ptr;
    return state.tracking;
}

void gft_pinch_state_touches(void *ptr, uint32_t count, bool began, bool cancelled,
                             double lo_x, double lo_y, double hi_x, double hi_y,
                             uint64_t id0, uint64_t id1,
                             const void *sender, GFTPinchDeliver deliver) {
    @autoreleasepool {
        GFTPinchState *state = (__bridge GFTPinchState *)ptr;
        NSSet *ids = nil;
        if (count == 2) {
            // Distinct heap strings verify isEqual: semantics rather than pointer equality.
            NSString *s0 = [NSString stringWithFormat:@"touch-%llu", (unsigned long long)id0];
            NSString *s1 = [NSString stringWithFormat:@"touch-%llu", (unsigned long long)id1];
            ids = [NSSet setWithObjects:s0, s1, nil];
        }
        [state handleTouchesCount:count
                            began:began
                        cancelled:cancelled
                               lo:NSMakePoint(lo_x, lo_y)
                               hi:NSMakePoint(hi_x, hi_y)
                         touchIds:ids.count == 2 ? ids : nil
                           sender:sender
                          deliver:deliver];
    }
}

void gft_pinch_state_magnify(void *ptr, double x, double y, double magnification,
                             uint64_t phase, const void *sender, GFTPinchDeliver deliver) {
    @autoreleasepool {
        GFTPinchState *state = (__bridge GFTPinchState *)ptr;
        [state handleMagnifyAtPoint:NSMakePoint(x, y)
                      magnification:magnification
                              phase:(NSEventPhase)phase
                             sender:sender
                            deliver:deliver];
    }
}

bool gft_pinch_state_swallows_scroll(void *ptr, bool precise, uint64_t phase, uint64_t momentum_phase) {
    @autoreleasepool {
        GFTPinchState *state = (__bridge GFTPinchState *)ptr;
        return [state shouldSwallowScrollWheelWithPrecise:precise
                                                    phase:(NSEventPhase)phase
                                            momentumPhase:(NSEventPhase)momentum_phase];
    }
}

void gft_pinch_state_test_notification(void *ptr, int kind, bool same_window) {
    @autoreleasepool {
        GFTPinchState *state = (__bridge GFTPinchState *)ptr;
        NSObject *window = [NSObject new];
        NSObject *otherWindow = [NSObject new];
        NSArray *observers = gftPinchAddResetObservers(^id { return window; }, state);
        NSString *name = nil;
        id object = same_window ? window : otherWindow;
        if (kind == 0) {
            name = NSWindowDidResignKeyNotification;
        } else if (kind == 1) {
            name = NSWindowWillCloseNotification;
        } else if (kind == 2) {
            name = NSApplicationDidResignActiveNotification;
            object = nil;
        }
        if (name) {
            [NSNotificationCenter.defaultCenter postNotificationName:name object:object];
        }
        for (id observer in observers) {
            [NSNotificationCenter.defaultCenter removeObserver:observer];
        }
    }
}

// Whether the active input source is an input method (Korean, Japanese,
// Chinese...), which must see printable keys to compose text.
bool gft_input_method_active(void) {
    TISInputSourceRef source = TISCopyCurrentKeyboardInputSource();
    if (!source) return false;
    CFStringRef type = TISGetInputSourceProperty(source, kTISPropertyInputSourceType);
    bool method = type && CFEqual(type, kTISTypeKeyboardInputMode);
    CFRelease(source);
    return method;
}

// Probe with a local state so AppKit still owns the actual composition.
bool gft_option_dead_key(void) {
    NSEvent *event = NSApp.currentEvent;
    if (event.type != NSEventTypeKeyDown || !(event.modifierFlags & NSEventModifierFlagOption)) return false;
    TISInputSourceRef source = TISCopyCurrentKeyboardLayoutInputSource();
    if (!source) return false;
    CFDataRef data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
    UInt32 state = 0;
    if (data) {
        UniChar chars[8];
        UniCharCount count = 0;
        UInt32 modifiers = optionKey;
        if (event.modifierFlags & NSEventModifierFlagShift) modifiers |= shiftKey;
        if (event.modifierFlags & NSEventModifierFlagCapsLock) modifiers |= alphaLock;
        OSStatus status = UCKeyTranslate((const UCKeyboardLayout *)CFDataGetBytePtr(data),
            event.keyCode, kUCKeyActionDown, modifiers >> 8,
            LMGetKbdType(), 0, &state, 8, &count, chars);
        if (status != noErr) state = 0;
    }
    CFRelease(source);
    return state != 0;
}

uint32_t gft_tab_drop_display(NSView *view, double x, double y, double *dx, double *dy) {
    NSWindow *window = view.window;
    if (!window) return 0;
    NSRect source = window.frame;
    NSPoint point = NSMakePoint(NSMinX(source) + x, NSMaxY(source) - y);
    for (NSScreen *screen in NSScreen.screens) {
        NSRect frame = screen.frame;
        if (NSPointInRect(point, frame)) {
            *dx = point.x - NSMinX(frame);
            *dy = NSMaxY(frame) - point.y;
            return [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
        }
    }
    return 0;
}
