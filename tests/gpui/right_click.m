// AppKit's synthetic mouseEventWithType: sets buttonNumber to zero even for a right click.
#import <AppKit/AppKit.h>
void gft_post_fixture_right_click(NSEvent *event) {
    CGEventRef cg = event.CGEvent;
    CGEventSetIntegerValueField(cg, kCGMouseEventButtonNumber, kCGMouseButtonRight);
    [NSApp postEvent:[NSEvent eventWithCGEvent:cg] atStart:NO];
}

static void post_key_pair(NSView *view, NSString *text, unsigned short code) {
    NSWindow *window = view.window;
    for (NSNumber *type in @[@(NSEventTypeKeyDown), @(NSEventTypeKeyUp)]) {
        NSEvent *event = [NSEvent keyEventWithType:type.unsignedIntegerValue
            location:NSZeroPoint modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
            windowNumber:window.windowNumber context:nil characters:text
            charactersIgnoringModifiers:text isARepeat:NO keyCode:code];
        dispatch_async(dispatch_get_main_queue(), ^{
            if (event.type == NSEventTypeKeyDown) [view keyDown:event];
            else [view keyUp:event];
        });
    }
}

void gft_post_fixture_return(NSView *view) {
    post_key_pair(view, @"\r", 36);
}

void gft_post_fixture_page_key(NSView *view) {
    post_key_pair(view, @"k", 40);
}

void gft_fixture_agent_key(NSView *view, bool forward, bool custom) {
    NSString *text = custom ? (forward ? @"n" : @"p") : (forward ? @"]" : @"[");
    unsigned short key = custom ? (forward ? 45 : 35) : (forward ? 30 : 33);
    NSEventModifierFlags mods = NSEventModifierFlagCommand | (custom ? NSEventModifierFlagOption : 0);
    for (NSNumber *type in @[@(NSEventTypeKeyDown), @(NSEventTypeKeyUp)]) {
        NSEvent *event = [NSEvent keyEventWithType:type.unsignedIntegerValue location:NSZeroPoint
            modifierFlags:mods timestamp:NSProcessInfo.processInfo.systemUptime
            windowNumber:view.window.windowNumber context:nil characters:text
            charactersIgnoringModifiers:text isARepeat:NO keyCode:key];
        [NSApp postEvent:event atStart:NO];
    }
}

void gft_close_fixture_window(NSView *view) {
    dispatch_async(dispatch_get_main_queue(), ^{ [view.window performClose:nil]; });
}

// Godot's macOS wheel factor is 0.3 times AppKit's non-precise line delta.
@interface GFTLineWheel : NSEvent
@property NSPoint wheelPosition;
@end
@implementation GFTLineWheel
- (NSEventType)type { return NSEventTypeScrollWheel; }
- (NSPoint)locationInWindow { return self.wheelPosition; }
- (BOOL)hasPreciseScrollingDeltas { return NO; }
- (CGFloat)scrollingDeltaX { return 0; }
- (CGFloat)scrollingDeltaY { return 1.0 / 0.3; }
- (NSEventModifierFlags)modifierFlags { return 0; }
- (NSEventPhase)phase { return NSEventPhaseNone; }
- (NSEventPhase)momentumPhase { return NSEventPhaseNone; }
@end

void gft_fixture_line_wheel(NSView *view) {
    GFTLineWheel *wheel = [GFTLineWheel new];
    wheel.wheelPosition = [view convertPoint:NSMakePoint(NSMidX(view.bounds), NSMidY(view.bounds)) toView:nil];
    dispatch_async(dispatch_get_main_queue(), ^{ [view scrollWheel:wheel]; });
}

bool gft_fixture_input_menu(const char *menu, const char *item) {
    NSMenu *edit = [NSApp.mainMenu itemWithTitle:[NSString stringWithUTF8String:menu]].submenu;
    NSInteger index = [edit indexOfItemWithTitle:[NSString stringWithUTF8String:item]];
    if (!edit || index < 0) return false;
    dispatch_async(dispatch_get_main_queue(), ^{
        [edit update];
        NSMenuItem *selection = [edit itemAtIndex:index];
        NSLog(@"Input Settings selection enabled=%d keyWindow=%@ action=%@", selection.enabled, NSApp.keyWindow.title, NSStringFromSelector(selection.action));
        if (selection.enabled) [NSApp sendAction:selection.action to:selection.target from:selection];
    });
    return true;
}

void gft_fixture_back(NSView *view, bool down) {
    NSPoint p = [view convertPoint:NSMakePoint(NSMidX(view.bounds), NSMidY(view.bounds)) toView:nil];
    NSEvent *event = [NSEvent mouseEventWithType:down ? NSEventTypeOtherMouseDown : NSEventTypeOtherMouseUp
        location:p modifierFlags:NSEventModifierFlagControl | NSEventModifierFlagShift
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:view.window.windowNumber
        context:nil eventNumber:0 clickCount:1 pressure:down ? 1. : 0.];
    CGEventRef cg = event.CGEvent;
    CGEventSetIntegerValueField(cg,kCGMouseEventButtonNumber,3);
    NSEvent *back = [NSEvent eventWithCGEvent:cg];
    dispatch_async(dispatch_get_main_queue(), ^{ if(down)[view otherMouseDown:back]; else [view otherMouseUp:back]; });
}

NSInteger gft_fixture_menu_state(const char *menu, const char *item) {
    NSMenu *submenu = [NSApp.mainMenu itemWithTitle:[NSString stringWithUTF8String:menu]].submenu;
    NSMenuItem *entry = [submenu itemWithTitle:[NSString stringWithUTF8String:item]];
    return entry ? entry.state : -1;
}
