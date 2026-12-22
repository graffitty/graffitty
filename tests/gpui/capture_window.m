// Capture only the fixture's own NSWindow through ScreenCaptureKit.
#import <AppKit/AppKit.h>
#include "capture_environment.h"
#import <QuartzCore/QuartzCore.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <unistd.h>
#include "gdextension_interface.h"
#include "same_frame_capture.m"

static NSArray *pointerInContent(NSRect screenRect) {
    NSPoint mouse = NSEvent.mouseLocation;
    return @[@(mouse.x - NSMinX(screenRect)), @(NSMaxY(screenRect) - mouse.y)];
}

static void captureFixture(NSString *filename) {
    BOOL indicator = getenv("GRAFFITTY_TEST_INDICATORS") && [filename containsString:@"-"];
    BOOL marked = [filename hasSuffix:@"-marked.png"];
    BOOL fixedRipple = (getenv("GRAFFITTY_TEST_RIPPLE_1100") || getenv("GRAFFITTY_TEST_TRAIL_MS")) && ([filename isEqualToString:@"godot-ripple-window.png"] || [filename isEqualToString:@"gpui-1100.png"]);
    BOOL rippleFrame = (fixedRipple || marked || [filename hasPrefix:@"gpui-"]) && getenv("GRAFFITTY_TEST_SHEET_RIPPLE");
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, rippleFrame ? 0 : NSEC_PER_SEC / 5), dispatch_get_main_queue(), ^{
      NSWindow *fixture = nil;
      for (NSWindow *window in NSApp.windows) {
          uintptr_t handle = strtoull(getenv("GRAFFITTY_FIXTURE_WINDOW_HANDLE") ?: "0", NULL, 10);
          if ((handle && handle==(uintptr_t)(__bridge void *)window) ||
              [window.title isEqualToString:@"Flat 2D fixture"]) {
              fixture = window;
              break;
          }
      }
      if (!fixture && getenv("GRAFFITTY_TEST_WIRE_COLORS")) fixture = NSApp.mainWindow;
      if (!fixture && (getenv("GRAFFITTY_TEST_AGENTS_PANEL") || getenv("GRAFFITTY_TEST_SESSIONS_PANEL") || getenv("GRAFFITTY_TEST_GRAPH_PORTS") || getenv("GRAFFITTY_TEST_PANE_STRIP")) && strcmp(getprogname(), "graffitty-gpui") == 0) fixture = NSApp.mainWindow;
      if (!fixture && getenv("GRAFFITTY_TEST_LAYOUT_ZOOM") && [filename isEqualToString:@"gpui.png"]) {
          // Establish capture geometry while GPUI still owns its default-fit Main View.
          // The title is set only after the shared layout matches Godot and zoom has settled.
          NSWindow *launchWindow = NSApp.mainWindow;
          if (!launchWindow) {
              for (NSWindow *candidate in NSApp.windows) {
                  if (candidate.visible && candidate.canBecomeMainWindow) {
                      launchWindow = candidate;
                      break;
                  }
              }
          }
          if (launchWindow) {
              [NSApp activateIgnoringOtherApps:YES];
              [launchWindow makeKeyAndOrderFront:nil];
              NSSize extent = NSMakeSize(1280, 800);
              launchWindow.contentMinSize = extent;
              launchWindow.contentMaxSize = extent;
              [launchWindow setContentSize:extent];
          }
      }
      if (!fixture) {
          captureFixture(filename);
          return;
      }
      fixture.collectionBehavior = NSWindowCollectionBehaviorMoveToActiveSpace;
      if (getenv("GRAFFITTY_TEST_TRAIL_MS") && (!NSApp.active || !fixture.keyWindow)) {
          [NSApp activateIgnoringOtherApps:YES];
          [fixture makeKeyAndOrderFront:nil];
          dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 5),
                         dispatch_get_main_queue(), ^{ captureFixture(filename); });
          return;
      }
      [fixture makeKeyAndOrderFront:nil];
      [fixture orderFrontRegardless];
      NSInteger number = fixture.windowNumber;
      BOOL physical = getenv("GRAFFITTY_TEST_PHYSICAL_WINDOW") != NULL;
      BOOL narrow = getenv("GRAFFITTY_TEST_NARROW") != NULL;
      BOOL layoutZoom = getenv("GRAFFITTY_TEST_LAYOUT_ZOOM") != NULL;
      BOOL layout = [filename isEqualToString:@"godot.png"] || [filename isEqualToString:@"gpui.png"];
      if (layout) {
          NSSize extent = NSMakeSize(narrow ? 800 : 1280, 800);
          fixture.contentMinSize = extent;
          fixture.contentMaxSize = extent;
          [fixture setContentSize:extent];
      }
      if (physical && getenv("GRAFFITTY_TEST_TRAIL_MS") && [filename hasPrefix:@"gpui"]) {
          NSString *dir = NSProcessInfo.processInfo.environment[@"GRAFFITTY_TEST_EVIDENCE"];
          NSData *data = [NSData dataWithContentsOfFile:[dir stringByAppendingPathComponent:@"godot-ripple-window.png.json"]];
          NSDictionary *reference = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL] : nil;
          for (NSScreen *screen in NSScreen.screens) {
              if ([screen.deviceDescription[@"NSScreenNumber"] isEqual:reference[@"display"]] && fixture.screen != screen) {
                  NSRect area = screen.visibleFrame;
                  [fixture setFrameOrigin:NSMakePoint(NSMidX(area) - NSWidth(fixture.frame) / 2,
                                                      NSMidY(area) - NSHeight(fixture.frame) / 2)];
                  dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 5),
                                 dispatch_get_main_queue(), ^{ captureFixture(filename); });
                  return;
              }
          }
      }
      // Present the settled camera even when AppKit has paused the display link.
      if (layoutZoom && [filename isEqualToString:@"gpui.png"]) {
          for (NSView *view in fixture.contentView.subviews) {
              [view.layer setNeedsDisplay];
              [view.layer displayIfNeeded];
          }
          [CATransaction flush];
      }
      NSNumber *display = fixture.screen.deviceDescription[@"NSScreenNumber"];
      NSRect view = fixture.contentView.bounds;
      if (!physical && !narrow && !layoutZoom && !rippleFrame && !layout) {
          NSRect original = fixture.frame;
          original.size = NSMakeSize(1280, 800);
          if (getenv("GRAFFITTY_TEST_SHEET_RIPPLE")) {
              fixture.minSize = original.size;
              fixture.maxSize = original.size;
          }
          NSRect temporary = original;
          temporary.size.width += 1;
          [fixture setFrame:temporary display:YES];
          [fixture setFrame:original display:YES];
          [fixture.contentView.layer setNeedsDisplay];
          [fixture.contentView.layer displayIfNeeded];
      }
      BOOL park = getenv("GRAFFITTY_TEST_PARK_POINTER") != NULL;
      NSRect screenRect = [fixture convertRectToScreen:[fixture.contentView convertRect:view toView:nil]];
      if (park) {
          NSPoint point = NSMakePoint(NSMinX(screenRect) + 800, NSMaxY(screenRect) - 400);
          CGPoint quartz = CGPointMake(point.x, NSMaxY(NSScreen.screens.firstObject.frame) - point.y);
          CGEventRef move = CGEventCreateMouseEvent(NULL, kCGEventMouseMoved, quartz, kCGMouseButtonLeft);
          CGWarpMouseCursorPosition(quartz);
          CGEventPost(kCGHIDEventTap, move);
          CFRelease(move);
      }
      dispatch_after(dispatch_time(DISPATCH_TIME_NOW, rippleFrame ? 0 : NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        NSArray *pointerBefore = park ? pointerInContent(screenRect) : nil;
        [SCShareableContent getCurrentProcessShareableContentWithCompletionHandler:^(
                                SCShareableContent *content, NSError *error) {
          for (SCWindow *window in content.windows) {
              if (window.windowID != number || window.owningApplication.processID != getpid())
                  continue;
              SCContentFilter *filter =
                  [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
              SCStreamConfiguration *config = [SCStreamConfiguration new];
              // Capture one pixel per logical point even when a window manager tiles the fixture.
              config.width = rippleFrame ? lround(filter.contentRect.size.width) : (narrow ? 800 : 1280);
              config.height = rippleFrame ? lround(filter.contentRect.size.height) : 800;
              if ((physical && (getenv("GRAFFITTY_TEST_WIRE_COLORS") || marked || fixedRipple || indicator || [filename containsString:@"-strip-"])) || [filename isEqualToString:@"godot-window-marked.png"]) {
                  config.width = lround(filter.contentRect.size.width * filter.pointPixelScale);
                  config.height = lround(filter.contentRect.size.height * filter.pointPixelScale);
              }
              if (rippleFrame || indicator || getenv("GRAFFITTY_TEST_WIRE_COLORS")) config.colorSpaceName = kCGColorSpaceSRGB;
              config.showsCursor = NO;
              config.ignoreShadowsSingleWindow = YES;
              [SCScreenshotManager
                  captureImageWithFilter:filter
                           configuration:config
                       completionHandler:^(CGImageRef image, NSError *failure) {
                         if (!image) {
                             NSLog(@"GPUI fixture capture failed %@", failure);
                             if (getenv("GRAFFITTY_TEST_GRAPH_PORTS")) captureFixture(filename);
                             return;
                         }
                         NSBitmapImageRep *bitmap =
                             [[NSBitmapImageRep alloc] initWithCGImage:image];
                         NSString *directory =
                             NSProcessInfo.processInfo.environment[@"GRAFFITTY_TEST_EVIDENCE"];
                         if (layout || narrow || layoutZoom || (physical && (marked || fixedRipple || indicator || [filename containsString:@"-strip-"]))) {
                             NSMutableDictionary *metrics = [@{@"display": display, @"pixels_per_point": @(filter.pointPixelScale),
                                 @"content_points": @[@(view.size.width), @(view.size.height)],
                                 @"filter_points": @[@(filter.contentRect.size.width), @(filter.contentRect.size.height)],
                                 @"pixels": @[@(CGImageGetWidth(image)), @(CGImageGetHeight(image))]} mutableCopy];
                             if (park) {
                                 metrics[@"pointer_before"] = pointerBefore;
                                 metrics[@"pointer_after"] = pointerInContent(screenRect);
                             }
                             [[NSJSONSerialization dataWithJSONObject:metrics options:0 error:NULL]
                                 writeToFile:[directory stringByAppendingPathComponent:[filename stringByAppendingString:@".json"]] atomically:YES];
                         }
                         [[bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}]
                             writeToFile:[directory stringByAppendingPathComponent:filename]
                              atomically:YES];
                         if (getenv("GRAFFITTY_TEST_SAME_FRAME") && [filename isEqualToString:@"gpui-4300.png"]) {
                             dispatch_async(dispatch_get_main_queue(), ^{
                                 armed = true;
                                 [fixture.contentView setNeedsDisplay:YES];
                                 [fixture displayIfNeeded];
                             });
                         }
                         if (getenv("GRAFFITTY_TEST_SHEET_RIPPLE") && [filename isEqualToString:@"gpui.png"]) {
                             dispatch_async(dispatch_get_main_queue(), ^{
                                 id view = fixture.contentView;
                                 if (![view respondsToSelector:@selector(insertText:replacementRange:)])
                                     view = fixture.firstResponder;
                                 [view insertText:@"x" replacementRange:NSMakeRange(NSNotFound, 0)];
                                 for (NSNumber *ms in @[@1100, @4300]) {
                                     dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (ms.intValue + (getenv("GRAFFITTY_TEST_RIPPLE_1100") ? 200 : 0)) * NSEC_PER_MSEC),
                                         dispatch_get_main_queue(), ^{ captureFixture([NSString stringWithFormat:@"gpui-%@.png", ms]); });
                                 }
                             });
                         }
                         if (!getenv("GRAFFITTY_TEST_TYPING_ZOOM")) return;
                         if ([filename isEqualToString:@"gpui.png"]) {
                             dispatch_async(dispatch_get_main_queue(), ^{
                                 id view = fixture.contentView;
                                 if (![view respondsToSelector:@selector(insertText:replacementRange:)])
                                     view = fixture.firstResponder;
                                 [view insertText:@"x" replacementRange:NSMakeRange(NSNotFound, 0)];
                                 captureFixture(@"approaching.png");
                             });
                         } else if ([filename isEqualToString:@"approaching.png"]) {
                             captureFixture(@"zoom.png");
                         } else if ([filename isEqualToString:@"zoom.png"]) {
                             dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 6 * NSEC_PER_SEC),
                                            dispatch_get_main_queue(), ^{ captureFixture(@"rest.png"); });
                         }
                       }];
              return;
          }
          NSLog(@"GPUI fixture window unavailable %@", error);
          if (getenv("GRAFFITTY_TEST_GRAPH_PORTS")) captureFixture(filename);
        }];
      });
    });
}

static void awaitGodotFrame(NSString *ready, NSString *filename, int attempts);
static void captureIndicatorFrames(NSString *app) {
    BOOL agents = getenv("GRAFFITTY_TEST_AGENTS_PANEL") && [app isEqualToString:@"gpui"];
    BOOL sessions = getenv("GRAFFITTY_TEST_SESSIONS_PANEL") && [app isEqualToString:@"gpui"];
    BOOL ports = getenv("GRAFFITTY_TEST_GRAPH_PORTS") && [app isEqualToString:@"gpui"];
    BOOL strip = getenv("GRAFFITTY_TEST_PANE_STRIP") != NULL;
    BOOL headers = getenv("GRAFFITTY_TEST_HEADER_HOVER") && [app isEqualToString:@"gpui"];
    if (!headers && !strip && !ports && !sessions && !agents && !getenv("GRAFFITTY_TEST_INDICATORS")) return;
    NSString *directory = NSProcessInfo.processInfo.environment[@"GRAFFITTY_TEST_EVIDENCE"];
    NSArray *stages = sessions ? @[@"hover", @"drop", @"compact", @"click"] : agents ? @[@"expanded-parent", @"compact-parent", @"compact-child", @"expanded-child"] : @[@"pan", @"fit", @"return"];
    if (strip) stages = @[@"strip-above", @"strip-below", @"strip-visible", @"strip-wide", @"strip-exit", @"strip-return"];
    if (headers) stages = @[@"header-0-entered", @"header-0-exited", @"header-1-entered", @"header-1-exited"];
    if (ports) stages = @[@"port-idle", @"port-output", @"port-input", @"port-unnamed"];
    if (sessions && getenv("GRAFFITTY_TEST_SESSIONS_REOPEN")) stages = @[@"reopen-expanded", @"reopen-compact"];
    for (NSString *stage in stages) {
        NSString *name = [NSString stringWithFormat:@"%@-%@", app, stage];
        if (strip && [app isEqualToString:@"godot"] && ![stage isEqualToString:@"strip-visible"] && ![stage isEqualToString:@"strip-wide"]) continue;
        NSString *suffix = strip && [app isEqualToString:@"godot"] ? @"-window.png" : @".png";
        awaitGodotFrame([directory stringByAppendingPathComponent:[name stringByAppendingString:@".ready"]],
                        [name stringByAppendingString:suffix], 500);
    }
}

__attribute__((constructor)) static void waitForFixture(void) {
    detach_capture_library();
    if (getenv("GRAFFITTY_TEST_WIRE_COLORS")) {
        dispatch_async(dispatch_get_main_queue(), ^{
            NSString *dir = NSProcessInfo.processInfo.environment[@"GRAFFITTY_TEST_EVIDENCE"];
            for (NSString *stage in @[@"related", @"unrelated"]) {
                awaitGodotFrame([dir stringByAppendingPathComponent:[stage stringByAppendingString:@".ready"]],
                                [stage stringByAppendingString:@".png"], 600);
            }
        });
    } else if (strcmp(getprogname(), "graffitty-gpui") == 0) {
        captureFixture(@"gpui.png");
        captureIndicatorFrames(@"gpui");
    }
}

static void awaitGodotFrame(NSString *ready, NSString *filename, int attempts) {
    if ([[NSFileManager defaultManager] fileExistsAtPath:ready]) {
        captureFixture(filename);
    } else if (attempts > 0) {
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 10), dispatch_get_main_queue(), ^{
            awaitGodotFrame(ready, filename, attempts - 1);
        });
    }
}

static void fixtureLevel(void *data, GDExtensionInitializationLevel level) {}
GDExtensionBool capture_godot(GDExtensionInterfaceGetProcAddress api, GDExtensionClassLibraryPtr library,
                              GDExtensionInitialization *init) {
    init->minimum_initialization_level = GDEXTENSION_INITIALIZATION_SCENE;
    init->userdata = NULL;
    init->initialize = fixtureLevel;
    init->deinitialize = fixtureLevel;
    NSLog(@"Capturing Godot fixture window");
    captureFixture(@"godot.png");
    captureIndicatorFrames(@"godot");
    if (getenv("GRAFFITTY_TEST_GODOT_FRAME")) {
        NSString *dir = NSProcessInfo.processInfo.environment[@"GRAFFITTY_TEST_EVIDENCE"];
        awaitGodotFrame([dir stringByAppendingPathComponent:@"godot-frame.json"], @"godot-window-marked.png", 300);
    }
    if (getenv("GRAFFITTY_TEST_RIPPLE_1100") || getenv("GRAFFITTY_TEST_TRAIL_MS")) {
        NSString *dir = NSProcessInfo.processInfo.environment[@"GRAFFITTY_TEST_EVIDENCE"];
        awaitGodotFrame([dir stringByAppendingPathComponent:@"godot-ripple.json"], @"godot-ripple-window.png", 300);
    }
    return 1;
}
