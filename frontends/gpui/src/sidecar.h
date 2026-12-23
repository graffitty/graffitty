// Sidecar only delivers direct contacts to a recognizer. Forward each finger
// to the app so the control it landed on can own a tap, scroll, resize or pinch.
#import <AppKit/AppKit.h>

typedef void (^ScreenContact)(NSWindow *, double, double, int, int, double, double, double, double);
typedef enum ContactPhase { Down, Move, Up, Cancel } ContactPhase;
@interface GraffittyScreenTouch : NSGestureRecognizer <NSGestureRecognizerDelegate>
@property(copy) ScreenContact receive;
@end
@implementation GraffittyScreenTouch {
    int _next;
    NSMutableDictionary<id<NSCopying>, NSNumber *> *_indices;
    NSMutableDictionary<NSNumber *, NSValue *> *_points;
}
- (instancetype)init {
    if ((self = [super initWithTarget:nil action:NULL])) {
        self.delegate = self;
        self.allowedTouchTypes = NSTouchTypeMaskDirect;
        _indices = [NSMutableDictionary new];
        _points = [NSMutableDictionary new];
    }
    return self;
}
- (BOOL)gestureRecognizer:(NSGestureRecognizer *)sender shouldAttemptToRecognizeWithEvent:(NSEvent *)event {
    return NO;
}
- (BOOL)gestureRecognizer:(NSGestureRecognizer *)sender shouldReceiveTouch:(NSTouch *)touch {
    return touch.type == NSTouchTypeDirect;
}
- (void)send:(NSNumber *)index phase:(ContactPhase)phase point:(NSPoint)p {
    NSView *view = self.view;
    NSPoint old = phase == Down ? p : _points[index].pointValue;
    if (phase == Move && NSEqualPoints(old, p)) return;
    if (phase == Down || phase == Move) _points[index] = [NSValue valueWithPoint:p];
    else [_points removeObjectForKey:index];
    if (!view.window || !self.receive) return;
    self.receive(view.window, NSWidth(view.bounds), NSHeight(view.bounds),
        index.intValue, phase, p.x, p.y, p.x - old.x, p.y - old.y);
}
- (void)sample:(NSEvent *)event phase:(NSTouchPhase)phase {
    NSView *view = self.view;
    for (NSTouch *touch in [event touchesMatchingPhase:phase inView:view]) {
        if (touch.type != NSTouchTypeDirect) continue;
        NSNumber *index = _indices[touch.identity];
        if (phase == NSTouchPhaseBegan) {
            if (index) continue;
            index = @(_next++);
            _indices[touch.identity] = index;
        } else if (!index) continue;
        NSPoint p = [touch locationInView:view];
        p.x -= NSMinX(view.bounds);
        p.y = view.isFlipped ? p.y - NSMinY(view.bounds) : NSMaxY(view.bounds) - p.y;
        if (phase == NSTouchPhaseEnded) [_indices removeObjectForKey:touch.identity];
        [self send:index phase:phase == NSTouchPhaseBegan ? Down : phase == NSTouchPhaseEnded ? Up : Move point:p];
    }
    if (_indices.count) self.state = self.state == NSGestureRecognizerStatePossible ?
        NSGestureRecognizerStateBegan : NSGestureRecognizerStateChanged;
    else self.state = self.state == NSGestureRecognizerStatePossible ?
        NSGestureRecognizerStateFailed : NSGestureRecognizerStateEnded;
}
- (void)touchesBeganWithEvent:(NSEvent *)event { [self sample:event phase:NSTouchPhaseBegan]; }
- (void)touchesMovedWithEvent:(NSEvent *)event { [self sample:event phase:NSTouchPhaseMoved]; }
- (void)touchesEndedWithEvent:(NSEvent *)event { [self sample:event phase:NSTouchPhaseEnded]; }
- (void)cancelContacts {
    [_indices removeAllObjects];
    for (NSNumber *index in _points.allKeys)
        [self send:index phase:Cancel point:_points[index].pointValue];
}
- (void)touchesCancelledWithEvent:(NSEvent *)event {
    [self cancelContacts];
    self.state = self.state == NSGestureRecognizerStatePossible ? NSGestureRecognizerStateFailed : NSGestureRecognizerStateCancelled;
}
- (void)reset {
    [self cancelContacts];
    [super reset];
}
@end
