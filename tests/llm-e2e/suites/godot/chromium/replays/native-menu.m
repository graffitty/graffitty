// Test-only extension loaded by the disposable replay process.
#import <AppKit/AppKit.h>
#import "gdextension_interface.h"

static id observer;

static void post_key(unsigned short code, NSString *characters, NSInteger window) {
    for (NSNumber *type in @[@(NSEventTypeKeyDown), @(NSEventTypeKeyUp)]) {
        NSEvent *event = [NSEvent keyEventWithType:type.unsignedIntegerValue location:NSZeroPoint
            modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window
            context:nil characters:characters charactersIgnoringModifiers:characters isARepeat:NO keyCode:code];
        [NSApp postEvent:event atStart:NO];
    }
}

static void initialize(void *data, GDExtensionInitializationLevel level) {
    if (level != GDEXTENSION_INITIALIZATION_SCENE) return;
    NSString *directory = NSProcessInfo.processInfo.environment[@"GRAFFITTY_E2E_MENU_DIR"];
    observer = [NSNotificationCenter.defaultCenter addObserverForName:NSMenuDidBeginTrackingNotification
        object:nil queue:nil usingBlock:^(NSNotification *note) {
        NSString *spec = [directory stringByAppendingPathComponent:@"selection.json"];
        NSData *bytes = [NSData dataWithContentsOfFile:spec];
        if (!bytes) return;
        NSDictionary *selection = [NSJSONSerialization JSONObjectWithData:bytes options:0 error:NULL];
        [NSFileManager.defaultManager removeItemAtPath:spec error:NULL];
        NSInteger index = [selection[@"index"] integerValue];
        NSMenu *menu = note.object;
        BOOL valid = selection[@"index"] && index >= 0 && index < menu.numberOfItems;
        NSDictionary *receipt = @{@"native_keys": @(valid), @"index": @(index),
                                  @"items": [menu.itemArray valueForKey:@"title"]};
        NSData *json = [NSJSONSerialization dataWithJSONObject:receipt options:0 error:NULL];
        [json writeToFile:[directory stringByAppendingPathComponent:@"native-menu.json"] atomically:YES];
        NSInteger window = NSApp.keyWindow.windowNumber;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 150 * NSEC_PER_MSEC),
                       dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            if (!valid) { post_key(53, @"\033", window); return; }
            for (NSInteger i = 0; i <= index; i++) post_key(125, @"\uF701", window);
            post_key(36, @"\r", window);
        });
    }];
}

static void deinitialize(void *data, GDExtensionInitializationLevel level) {
    if (level == GDEXTENSION_INITIALIZATION_SCENE && observer) {
        [NSNotificationCenter.defaultCenter removeObserver:observer];
        observer = nil;
    }
}

GDExtensionBool menu_test_init(GDExtensionInterfaceGetProcAddress api, GDExtensionClassLibraryPtr library,
                               GDExtensionInitialization *init) {
    init->minimum_initialization_level = GDEXTENSION_INITIALIZATION_SCENE;
    init->initialize = initialize;
    init->deinitialize = deinitialize;
    return 1;
}
