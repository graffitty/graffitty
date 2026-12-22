// Loaded only in the isolated engine launched by macos_native_quit_e2e.py.
#import <AppKit/AppKit.h>
#import <objc/runtime.h>

typedef void (*QuitReply)(id, SEL, BOOL);
static QuitReply originalReply;

static void recordReply(id application, SEL selector, BOOL accepted) {
    fprintf(stderr, "AppKit received reply %s\n", accepted ? "YES" : "NO");
    fflush(stderr);
    originalReply(application, selector, accepted);
}

__attribute__((constructor)) static void installObserver(void) {
    Method method = class_getInstanceMethod(NSApplication.class, @selector(replyToApplicationShouldTerminate:));
    originalReply = (QuitReply)method_setImplementation(method, (IMP)recordReply);
}
