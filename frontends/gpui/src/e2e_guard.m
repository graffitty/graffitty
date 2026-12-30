// The windowless test app's native guard (feature `e2e`, `e2e.rs`).
//
// No window can reach a screen, the app never takes focus or shows in the
// Dock, and tests cannot touch the person's clipboard, browser or Finder.
// GPUI's own window code runs unchanged: the guard keeps a virtual window
// order and key window, and sends AppKit's notifications for both.
#import <AppKit/AppKit.h>
#import <objc/runtime.h>

/// Shown windows, front first. The first is the key window, unless `away`.
static NSMutableArray<NSWindow *> *shown;
/// The person is in another app: windows stay shown and none has the keyboard.
static BOOL away;
static NSMutableArray<NSString *> *blocked;
static BOOL chooseDetach;

/// Accept only the next two-button detach sheet in this test process.
void graffitty_e2e_choose_detach(void) { chooseDetach = YES; }

static NSPasteboard *board;
/// The scripted pointer, in screen points. The real mouse is never read.
static NSPoint pointer = {-10000, -10000};
static NSUInteger pressed;

static void replace(Class cls, SEL selector, id block) {
    Method method = class_getInstanceMethod(cls, selector);
    if (!method) return;
    IMP imp = imp_implementationWithBlock(block);
    // Add to `cls` itself, so an inherited method keeps its original elsewhere.
    if (!class_addMethod(cls, selector, imp, method_getTypeEncoding(method))) method_setImplementation(method, imp);
}
static void replace_class(Class cls, SEL selector, id block) { replace(object_getClass(cls), selector, block); }
static void note(NSString *what) { @synchronized(blocked) { [blocked addObject:what]; } }
static void post(NSNotificationName name, NSWindow *window) {
    [NSNotificationCenter.defaultCenter postNotificationName:name object:window];
}

static NSWindow *front_window(void) { return away ? nil : shown.firstObject; }

static void order(NSWindow *window, BOOL front, BOOL key) {
    NSWindow *old = shown.firstObject;
    BOOL appeared = ![shown containsObject:window];
    if (!key && !appeared) return;
    [shown removeObjectIdenticalTo:window];
    [shown insertObject:window atIndex:key || !shown.count ? 0 : 1];
    if (appeared) post(NSWindowDidChangeOcclusionStateNotification, window);
    if (!away && shown.firstObject != old) {
        if (old) post(NSWindowDidResignKeyNotification, old);
        post(NSWindowDidBecomeKeyNotification, shown.firstObject);
    }
}
static void order_out(NSWindow *window) {
    if (![shown containsObject:window]) return;
    BOOL key = shown.firstObject == window;
    [shown removeObjectIdenticalTo:window];
    if (key && !away) post(NSWindowDidResignKeyNotification, window);
    post(NSWindowDidChangeOcclusionStateNotification, window);
    if (key && !away && shown.count) post(NSWindowDidBecomeKeyNotification, shown.firstObject);
}

static void watchMonitors(void);
void graffitty_e2e_guard(void) {
    watchMonitors();
    shown = [NSMutableArray array];
    blocked = [NSMutableArray array];
    board = [NSPasteboard pasteboardWithUniqueName];

    Class w = NSWindow.class;
    replace(w, @selector(makeKeyAndOrderFront:), ^(NSWindow *s, id sender) { order(s, YES, YES); });
    replace(w, @selector(orderFront:), ^(NSWindow *s, id sender) { order(s, YES, NO); });
    replace(w, @selector(orderFrontRegardless), ^(NSWindow *s) { order(s, YES, NO); });
    replace(w, @selector(orderBack:), ^(NSWindow *s, id sender) { order(s, YES, NO); });
    replace(w, @selector(orderOut:), ^(NSWindow *s, id sender) { order_out(s); });
    replace(w, @selector(orderWindow:relativeTo:), ^(NSWindow *s, NSWindowOrderingMode mode, NSInteger other) {
        if (mode == NSWindowOut) order_out(s); else order(s, YES, NO);
    });
    replace(w, @selector(makeKeyWindow), ^(NSWindow *s) { order(s, YES, YES); });
    replace(w, @selector(makeMainWindow), ^(NSWindow *s) {});
    replace(w, @selector(isKeyWindow), ^BOOL(NSWindow *s) { return front_window() == s; });
    replace(w, @selector(isMainWindow), ^BOOL(NSWindow *s) { return front_window() == s; });
    replace(w, @selector(isVisible), ^BOOL(NSWindow *s) { return [shown containsObject:s]; });
    replace(w, @selector(occlusionState), ^NSWindowOcclusionState(NSWindow *s) {
        return [shown containsObject:s] ? NSWindowOcclusionStateVisible : 0;
    });
    // An unordered window has no screen; frames need one to pace themselves.
    replace(w, @selector(screen), ^NSScreen *(NSWindow *s) { return NSScreen.screens.firstObject; });
    replace(w, @selector(miniaturize:), ^(NSWindow *s, id sender) { note(@"minimize"); order_out(s); });
    replace(w, @selector(performWindowDragWithEvent:), ^(NSWindow *s, NSEvent *event) { note(@"move window"); });
    replace(w, @selector(toggleFullScreen:), ^(NSWindow *s, id sender) { note(@"fullscreen"); });
    replace(w, @selector(beginSheet:completionHandler:), ^(NSWindow *s, NSWindow *sheet, id handler) { order(sheet, YES, YES); });
    replace(w, @selector(endSheet:), ^(NSWindow *s, NSWindow *sheet) { order_out(sheet); });
    Method close = class_getInstanceMethod(w, @selector(close));
    void (*original)(id, SEL) = (void *)method_getImplementation(close);
    method_setImplementation(close, imp_implementationWithBlock(^(NSWindow *s) {
        order_out(s);
        original(s, @selector(close));
    }));

    Class app = NSApplication.class;
    BOOL (*policy)(id, SEL, NSInteger) = (void *)class_getMethodImplementation(app, @selector(setActivationPolicy:));
    replace(app, @selector(setActivationPolicy:), ^BOOL(id s, NSInteger wanted) {
        return policy(s, @selector(setActivationPolicy:), NSApplicationActivationPolicyProhibited);
    });
    replace(app, @selector(activateIgnoringOtherApps:), ^(id s, BOOL flag) {});
    replace(app, @selector(activate), ^(id s) {});
    replace(app, @selector(isActive), ^BOOL(id s) { return front_window() != nil; });
    replace(app, @selector(hide:), ^(id s, id sender) { note(@"hide"); });
    replace(app, @selector(hideOtherApplications:), ^(id s, id sender) { note(@"hide others"); });
    replace(app, @selector(unhideAllApplications:), ^(id s, id sender) {});
    replace(app, @selector(mainWindow), ^NSWindow *(id s) { return front_window(); });
    replace(app, @selector(keyWindow), ^NSWindow *(id s) { return front_window(); });
    replace(app, @selector(orderedWindows), ^NSArray *(id s) { return [shown copy]; });
    replace(app, @selector(requestUserAttention:), ^NSInteger(id s, NSUInteger kind) { note(@"attention"); return 0; });
    replace(app, @selector(orderFrontCharacterPalette:), ^(id s, id sender) { note(@"character palette"); });
    replace(NSRunningApplication.class, @selector(activateWithOptions:), ^BOOL(id s, NSUInteger options) { return NO; });

    replace_class(NSEvent.class, @selector(mouseLocation), ^NSPoint(id s) { return pointer; });
    replace_class(NSEvent.class, @selector(pressedMouseButtons), ^NSUInteger(id s) { return pressed; });
    replace(w, @selector(mouseLocationOutsideOfEventStream), ^NSPoint(NSWindow *s) {
        return NSMakePoint(pointer.x - s.frame.origin.x, pointer.y - s.frame.origin.y);
    });

    replace_class(NSPasteboard.class, @selector(generalPasteboard), ^NSPasteboard *(id s) { return board; });
    replace_class(NSPasteboard.class, @selector(pasteboardWithName:), ^NSPasteboard *(id s, NSString *name) { return board; });

    Class space = NSWorkspace.class;
    replace(space, @selector(openURL:), ^BOOL(id s, NSURL *url) {
        note([@"open " stringByAppendingString:url.absoluteString ?: @""]);
        return YES;
    });
    replace(space, @selector(openURL:configuration:completionHandler:), ^(id s, NSURL *url, id config, id handler) {
        note([@"open " stringByAppendingString:url.absoluteString ?: @""]);
    });
    replace(space, @selector(selectFile:inFileViewerRootedAtPath:), ^BOOL(id s, NSString *path, NSString *root) {
        note([@"reveal " stringByAppendingString:path ?: @""]);
        return YES;
    });
    replace(space, @selector(activateFileViewerSelectingURLs:), ^(id s, NSArray *urls) { note(@"reveal"); });

    // Native panels, alerts and menus default to Cancel.
    for (Class panel in @[NSSavePanel.class, NSOpenPanel.class]) {
        replace(panel, @selector(beginWithCompletionHandler:), ^(id s, void (^handler)(NSModalResponse)) {
            note(@"file panel");
            void (^done)(NSModalResponse) = [handler copy];
            dispatch_async(dispatch_get_main_queue(), ^{ done(NSModalResponseCancel); });
        });
        replace(panel, @selector(runModal), ^NSInteger(id s) { note(@"file panel"); return NSModalResponseCancel; });
    }
    replace(NSAlert.class, @selector(runModal), ^NSInteger(NSAlert *s) {
        note([@"alert " stringByAppendingString:s.messageText]);
        return NSModalResponseCancel;
    });
    replace(NSAlert.class, @selector(beginSheetModalForWindow:completionHandler:), ^(NSAlert *s, NSWindow *parent, void (^handler)(NSModalResponse)) {
        note([@"alert " stringByAppendingString:s.messageText]);
        // GPUI tags each button with its answer; Escape's button is Cancel.
        NSInteger answer = s.buttons.lastObject.tag;
        for (NSButton *button in s.buttons) if ([button.keyEquivalent isEqual:@"\x1b"]) answer = button.tag;
        if (chooseDetach) {
            chooseDetach = NO;
            NSArray *labels = [s.buttons valueForKey:@"title"];
            if ([labels isEqual:@[@"Detach", @"Cancel"]] || [labels isEqual:@[@"Detach and Quit", @"Cancel"]])
                answer = s.buttons.firstObject.tag;
        }
        void (^done)(NSModalResponse) = [handler copy];
        dispatch_async(dispatch_get_main_queue(), ^{ done(answer); });
    });
    replace(NSMenu.class, @selector(popUpMenuPositioningItem:atLocation:inView:), ^BOOL(id s, id item, NSPoint at, id view) {
        note(@"native menu");
        return NO;
    });
    replace(NSSound.class, @selector(play), ^BOOL(id s) { return YES; });
}

/// Puts the scripted pointer at `x`, `y` points from the top left of `view`'s
/// window. `button` is AppKit's number and -1 none; `down` is 1, 0, or -1 for a move.
void graffitty_e2e_pointer(void *view, double x, double y, int button, int down) {
    NSWindow *window = ((__bridge NSView *)view).window;
    NSRect frame = window.frame;
    pointer = NSMakePoint(frame.origin.x + x, frame.origin.y + window.contentView.frame.size.height - y);
    if (button < 0) { if (down < 0) pressed = 0; return; }
    if (down == 0) pressed &= ~(1UL << button); else pressed |= 1UL << button;
}

/// Switches to another app, or back.
void graffitty_e2e_set_active(int active) {
    if (away == !active) return;
    away = !active;
    // As AppKit does, after the current event.
    dispatch_async(dispatch_get_main_queue(), ^{
        if (shown.count) post(active ? NSWindowDidBecomeKeyNotification : NSWindowDidResignKeyNotification, shown.firstObject);
        [NSNotificationCenter.defaultCenter
            postNotificationName:active ? NSApplicationDidBecomeActiveNotification : NSApplicationDidResignActiveNotification
                          object:NSApp];
    });
}

/// Native actions the guard stopped since the last call, one per line.
char *graffitty_e2e_blocked(void) {
    @synchronized(blocked) {
        NSString *all = [blocked componentsJoinedByString:@"\n"];
        [blocked removeAllObjects];
        return strdup(all.UTF8String);
    }
}

/// Windows the window server lists on screen for this app: always 0.
int graffitty_e2e_onscreen(void) {
    CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID);
    int count = 0;
    for (NSDictionary *info in (__bridge NSArray *)list)
        if ([info[(id)kCGWindowOwnerPID] intValue] == getpid()) count++;
    if (list) CFRelease(list);
    return count;
}

/// Local event monitors, oldest first: the trackpad reaches the app only through them.
@interface GFTMonitor : NSObject
@property NSEventMask mask;
@property(copy) NSEvent *(^handler)(NSEvent *);
@property(strong) id token;
@end
@implementation GFTMonitor
@end
static NSMutableArray<GFTMonitor *> *monitors;

/// A trackpad pinch as AppKit hands it to a monitor.
@interface GFTPinchEvent : NSEvent
@property(weak) NSWindow *target;
@property NSPoint at;
@property CGFloat amount;
@property NSEventPhase step;
@end
@implementation GFTPinchEvent
- (NSEventType)type { return NSEventTypeMagnify; }
- (NSWindow *)window { return self.target; }
- (NSPoint)locationInWindow { return self.at; }
- (CGFloat)magnification { return self.amount; }
- (NSEventPhase)phase { return self.step; }
@end

static void watchMonitors(void) {
    monitors = [NSMutableArray new];
    Method add = class_getClassMethod(NSEvent.class, @selector(addLocalMonitorForEventsMatchingMask:handler:));
    id (*added)(id, SEL, NSEventMask, NSEvent *(^)(NSEvent *)) = (void *)method_getImplementation(add);
    method_setImplementation(add, imp_implementationWithBlock(^id(id type, NSEventMask mask, NSEvent *(^handler)(NSEvent *)) {
        GFTMonitor *monitor = [GFTMonitor new];
        monitor.mask = mask;
        monitor.handler = handler;
        monitor.token = added(type, @selector(addLocalMonitorForEventsMatchingMask:handler:), mask, handler);
        [monitors addObject:monitor];
        return monitor.token;
    }));
    Method remove = class_getClassMethod(NSEvent.class, @selector(removeMonitor:));
    void (*removed)(id, SEL, id) = (void *)method_getImplementation(remove);
    method_setImplementation(remove, imp_implementationWithBlock(^(id type, id token) {
        [monitors filterUsingPredicate:[NSPredicate predicateWithBlock:^BOOL(GFTMonitor *monitor, NSDictionary *_) {
            return monitor.token != token;
        }]];
        removed(type, @selector(removeMonitor:), token);
    }));
}

/// One step of a trackpad pinch at a point of `view`'s window. The first
/// monitor that keeps the event ends its way, as in AppKit. `phase`: 0 began,
/// 1 changed, 2 ended, 3 cancelled.
void graffitty_e2e_pinch(void *view, double x, double y, double amount, int phase) {
    NSWindow *window = ((__bridge NSView *)view).window;
    GFTPinchEvent *event = [GFTPinchEvent new];
    event.target = window;
    event.at = NSMakePoint(x, window.contentView.frame.size.height - y);
    event.amount = amount;
    event.step = phase == 0 ? NSEventPhaseBegan : phase == 1 ? NSEventPhaseChanged : phase == 2 ? NSEventPhaseEnded : NSEventPhaseCancelled;
    for (GFTMonitor *monitor in [monitors copy])
        if ((monitor.mask & NSEventMaskMagnify) && !monitor.handler(event)) return;
}
