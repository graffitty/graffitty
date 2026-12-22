#import <AppKit/AppKit.h>
#import <objc/message.h>
#import <objc/runtime.h>

// GodotButtonView updates its shared _mouseInGroup: state on enter/exit, but
// only invalidates the buttons' drawing.
//
// AppKit caches that state in each native widget; mouseEnteredOrExited
// refreshes it without pressing the button or changing its target/action.
// Without this, only the hovered green button refreshes itself on current
// macOS.
using DisplayButtons = void (*)(id, SEL);
static DisplayButtons original_display_buttons;

// Godot restores an opaque native titlebar when it removes its custom traffic
// lights on entering fullscreen. The app already draws its own tab strip.
extern "C" void graffitty_window_fullscreen_content(uint64_t handle) {
    NSWindow *window = (__bridge NSWindow *)(void *)handle;
    if (!window || ![NSThread isMainThread] ||
        !(window.styleMask & NSWindowStyleMaskFullScreen))
        return;
    window.titlebarAppearsTransparent = YES;
    window.titleVisibility = NSWindowTitleHidden;
}

// Godot's custom traffic lights ignore the window's minimize/zoom flags.
// Dialogs keep them visible but disabled, like AppKit's own dialogs.
extern "C" void graffitty_window_dialog_buttons(uint64_t handle) {
    NSWindow *window = (__bridge NSWindow *)(void *)handle;
    Class cls = objc_getClass("GodotButtonView");
    if (!window || !cls || ![NSThread isMainThread])
        return;
    for (NSView *view in window.contentView.subviews) {
        if (![view isKindOfClass:cls])
            continue;
        static const char *const names[] = {"miniaturize_button", "zoom_button"};
        for (const char *name : names) {
            Ivar ivar = class_getInstanceVariable(cls, name);
            id button = ivar ? object_getIvar(view, ivar) : nil;
            if ([button isKindOfClass:[NSButton class]])
                [(NSButton *)button setEnabled:NO];
        }
    }
}

static void display_buttons(id object, SEL selector) {
    original_display_buttons(object, selector);
    SEL refresh = sel_registerName("mouseEnteredOrExited");
    for (NSView *button in [(NSView *)object subviews]) {
        if ([button isKindOfClass:[NSButton class]] && [button respondsToSelector:refresh]) {
            ((void (*)(id, SEL))objc_msgSend)(button, refresh);
            [button setNeedsDisplay:YES];
        }
    }
}

using ShouldTerminate = NSApplicationTerminateReply (*)(id, SEL, NSApplication *);
static ShouldTerminate original_should_terminate;
static bool in_native_quit = false;
enum class QuitReply { Idle, Pending, Scheduled };
static QuitReply quit_reply = QuitReply::Idle;
static int64_t lifecycle_receiver = 0;
static bool (*lifecycle_quit_cb)(int64_t) = nullptr;
static void (*lifecycle_screen_cb)(int64_t) = nullptr;
static bool lifecycle_observers_installed = false;

static NSApplicationTerminateReply should_terminate(id object, SEL selector, NSApplication *sender) {
    if (quit_reply != QuitReply::Idle) return NSTerminateLater;
    in_native_quit = true;
    NSApplicationTerminateReply reply = original_should_terminate(object, selector, sender);
    in_native_quit = false;
    if (reply != NSTerminateCancel || !lifecycle_receiver || !lifecycle_quit_cb)
        return reply;
    if (!lifecycle_quit_cb(lifecycle_receiver)) return reply;
    quit_reply = QuitReply::Pending;
    return NSTerminateLater;
}

extern "C" bool graffitty_macos_finish_native_quit(bool accepted) {
    if (quit_reply != QuitReply::Pending) return false;
    quit_reply = QuitReply::Scheduled;
    // A positive reply can synchronously tear down Godot. Let its script
    // callback unwind before AppKit delivers applicationWillTerminate:.
    dispatch_async(dispatch_get_main_queue(), ^{
        quit_reply = QuitReply::Idle;
        [NSApp replyToApplicationShouldTerminate:accepted];
    });
    return true;
}

extern "C" bool graffitty_macos_is_native_quit_active() {
    return in_native_quit;
}

extern "C" void graffitty_macos_watch_lifecycle(
    int64_t receiver,
    bool (*quit_cb)(int64_t),
    void (*screen_cb)(int64_t)
) {
    if (![NSThread isMainThread])
        return;
    lifecycle_receiver = receiver;
    lifecycle_quit_cb = quit_cb;
    lifecycle_screen_cb = screen_cb;

    if (!original_should_terminate) {
        Class delegate_cls = objc_getClass("GodotApplicationDelegate");
        if (delegate_cls) {
            SEL sel = @selector(applicationShouldTerminate:);
            Method method = class_getInstanceMethod(delegate_cls, sel);
            if (method) {
                original_should_terminate = (ShouldTerminate)method_getImplementation(method);
                if (!class_addMethod(delegate_cls, sel, (IMP)should_terminate, method_getTypeEncoding(method))) {
                    method_setImplementation(method, (IMP)should_terminate);
                }
            }
        }
    }

    if (!lifecycle_observers_installed) {
        lifecycle_observers_installed = true;
        NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
        [center addObserverForName:NSApplicationDidResignActiveNotification
                            object:nil
                             queue:[NSOperationQueue mainQueue]
                        usingBlock:^(__unused NSNotification *note) {
            [[NSApp mainMenu] cancelTrackingWithoutAnimation];
        }];
        [center addObserverForName:NSApplicationDidChangeScreenParametersNotification
                            object:nil
                             queue:[NSOperationQueue mainQueue]
                        usingBlock:^(__unused NSNotification *note) {
            [[NSApp mainMenu] cancelTrackingWithoutAnimation];
            if (lifecycle_receiver != 0 && lifecycle_screen_cb != nullptr) {
                lifecycle_screen_cb(lifecycle_receiver);
            }
        }];
    }
}

extern "C" void graffitty_install_window_frame() {
    if (original_display_buttons || ![NSThread isMainThread])
        return;
    Class cls = objc_getClass("GodotButtonView");
    if (!cls || !class_getInstanceMethod(cls, sel_registerName("_mouseInGroup:")))
        return;
    Method method = class_getInstanceMethod(cls, sel_registerName("displayButtons"));
    if (!method)
        return;
    original_display_buttons = (DisplayButtons)method_getImplementation(method);
    // Change only Godot's title-button container, never an AppKit class.
    if (!class_addMethod(cls, sel_registerName("displayButtons"), (IMP)display_buttons,
                         method_getTypeEncoding(method))) {
        method_setImplementation(method, (IMP)display_buttons);
    }
}
