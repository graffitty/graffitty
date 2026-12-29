#import <objc/runtime.h>
#import <UIKit/UIKit.h>
#import <QuartzCore/QuartzCore.h>

extern void gpui_ios_scene_will_connect(void *);
extern void gpui_ios_scene_did_disconnect(void *);
extern void gpui_ios_will_enter_foreground(void *);
extern void gpui_ios_did_become_active(void *);
extern void gpui_ios_will_resign_active(void *);
extern void gpui_ios_did_enter_background(void *);
extern void gpui_ios_will_terminate(void *);
extern void *gpui_ios_get_window(void);
extern bool gpui_ios_request_frame(void *);
extern void gpui_ios_set_display_link(void *, void *);
extern void gpui_ios_set_frame_waker(void *, void (*)(void *), void *);

// UIKit sends foreground/background events to GraffittySceneDelegate.
@interface GraffittyAppDelegate : UIResponder <UIApplicationDelegate>
@end

// The app's single window scene (UIApplicationSupportsMultipleScenes = NO).
// Hands the scene to GPUI, forwards its life cycle, and owns the frame clock.
@interface GraffittySceneDelegate : UIResponder <UIWindowSceneDelegate>
- (void)connectWindowScene:(UIWindowScene *)scene;
@property(nonatomic) void *frameWindow;
@property(nonatomic) BOOL sceneActive;
@property(nonatomic, strong) CADisplayLink *displayLink;
@end

static void graffitty_ios_wake_frame(void *context) {
    GraffittySceneDelegate *delegate = (__bridge GraffittySceneDelegate *)context;
    if (delegate.sceneActive && delegate.displayLink.paused) {
        delegate.displayLink.paused = NO;
    }
}

@implementation GraffittyAppDelegate
- (BOOL)application:(UIApplication *)app didFinishLaunchingWithOptions:(NSDictionary *)options {
    // A restored session can carry the previous app's scene delegate across
    // an update, bypassing the configuration in the new Info.plist.
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(windowSceneConnecting:)
                                               name:UISceneWillConnectNotification object:nil];
    return YES;
}
- (void)windowSceneConnecting:(NSNotification *)notification {
    UIScene *scene = notification.object;
    if (![scene isKindOfClass:UIWindowScene.class] ||
        ![scene.session.role isEqualToString:UIWindowSceneSessionRoleApplication] ||
        [scene.delegate isKindOfClass:GraffittySceneDelegate.class]) return;

    // UIKit retains the delegate. Connect explicitly in case its normal
    // willConnect callback already went to the restored delegate.
    GraffittySceneDelegate *delegate = [GraffittySceneDelegate new];
    scene.delegate = delegate;
    [delegate connectWindowScene:(UIWindowScene *)scene];
}
- (void)applicationWillTerminate:(UIApplication *)app { gpui_ios_will_terminate(NULL); }
@end

@implementation GraffittySceneDelegate
- (void)attachWindow:(void *)window displayLink:(CADisplayLink *)link {
    if (self.frameWindow == window) return;
    if (self.frameWindow) {
        gpui_ios_set_frame_waker(self.frameWindow, NULL, NULL);
        gpui_ios_set_display_link(self.frameWindow, NULL);
    }
    self.frameWindow = window;
    if (window) {
        gpui_ios_set_display_link(window, (__bridge void *)link);
        gpui_ios_set_frame_waker(window, graffitty_ios_wake_frame, (__bridge void *)self);
    }
}
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
    if ([scene isKindOfClass:UIWindowScene.class]) [self connectWindowScene:(UIWindowScene *)scene];
}
- (void)connectWindowScene:(UIWindowScene *)scene {
    if (self.displayLink) return;
    self.sceneActive = (scene.activationState != UISceneActivationStateBackground);
    // GPUI builds its UIWindow with initWithWindowScene: on this scene.
    gpui_ios_scene_will_connect((__bridge void *)scene);
    self.displayLink = [CADisplayLink displayLinkWithTarget:self selector:@selector(frame:)];
    self.displayLink.paused = !self.sceneActive;
    [self attachWindow:gpui_ios_get_window() displayLink:self.displayLink];
    [self.displayLink addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
    [NSNotificationCenter.defaultCenter addObserver:self
                                           selector:@selector(stopFrames)
                                               name:UIApplicationWillTerminateNotification
                                             object:nil];
}
- (void)frame:(CADisplayLink *)link {
    void *window = gpui_ios_get_window();
    [self attachWindow:window displayLink:link];
    if (!window) {
        link.paused = YES;
        return;
    }
    bool wantsMore = gpui_ios_request_frame(window);
    void *current = gpui_ios_get_window();
    if (current != window) {
        // Hand the same tick to the destination. A second switch waits for
        // the next tick instead of recursively drawing the whole stack.
        [self attachWindow:current displayLink:link];
        wantsMore = current && gpui_ios_request_frame(current);
        void *next = gpui_ios_get_window();
        if (next != current) {
            [self attachWindow:next displayLink:link];
            wantsMore = (next != NULL);
        }
    }
    if (!wantsMore) {
        link.paused = YES;
    }
}
// Detach GPUI and break the display link's retain cycle. Safe to repeat.
- (void)stopFrames {
    [NSNotificationCenter.defaultCenter removeObserver:self
                                                  name:UIApplicationWillTerminateNotification
                                                object:nil];
    self.sceneActive = NO;
    [self attachWindow:NULL displayLink:nil];
    [self.displayLink invalidate];
    self.displayLink = nil;
}
- (void)sceneWillEnterForeground:(UIScene *)scene { gpui_ios_will_enter_foreground(NULL); }
- (void)sceneDidBecomeActive:(UIScene *)scene {
    self.sceneActive = YES;
    gpui_ios_did_become_active(NULL);
    [self attachWindow:gpui_ios_get_window() displayLink:self.displayLink];
    self.displayLink.paused = NO;
}
- (void)sceneWillResignActive:(UIScene *)scene {
    self.sceneActive = NO;
    self.displayLink.paused = YES;
    gpui_ios_will_resign_active(NULL);
}
- (void)sceneDidEnterBackground:(UIScene *)scene { gpui_ios_did_enter_background(NULL); }
- (void)sceneDidDisconnect:(UIScene *)scene {
    [self stopFrames];
    gpui_ios_scene_did_disconnect((__bridge void *)scene);
}
@end

// The Metal view occupies the safe area. Keep the launch artwork in its
// full-window parent so the centre and wall match UIKit on a notched phone.
void graffitty_ios_launch_cover(void *metalView, float opacity) {
    UIView *view = (__bridge UIView *)metalView;
    UIView *container = view.superview;
    if (!container) return;
    static char coverKey;
    UIView *cover = objc_getAssociatedObject(view, &coverKey);
    if (opacity <= 0) {
        [cover removeFromSuperview];
        objc_setAssociatedObject(view, &coverKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        return;
    }
    if (!cover) {
        NSString *name = [NSBundle.mainBundle objectForInfoDictionaryKey:@"UILaunchStoryboardName"];
        if (!name || ![NSBundle.mainBundle URLForResource:name withExtension:@"storyboardc"]) return;
        UIStoryboard *storyboard = [UIStoryboard storyboardWithName:name bundle:nil];
        cover = storyboard.instantiateInitialViewController.view;
        cover.frame = container.bounds;
        cover.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
        cover.accessibilityElementsHidden = YES;
        [container addSubview:cover];
        objc_setAssociatedObject(view, &coverKey, cover, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    cover.alpha = opacity;
}

void graffitty_ios_main(void) {
    @autoreleasepool {
        char *arguments[] = { "Graffitty", NULL };
        UIApplicationMain(1, arguments, nil, NSStringFromClass(GraffittyAppDelegate.class));
    }
}

// One retained layer per restore cover. Core Animation keeps ticking while
// the main thread constructs the initial workspace.
void *graffitty_restore_spinner(void *view, void *retained, float x, float y, float size) {
    CAShapeLayer *ring = (__bridge_transfer CAShapeLayer *)retained;
    if (!view) {
        [ring removeFromSuperlayer];
        return NULL;
    }
    UIView *host = (__bridge UIView *)view;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    if (!ring) {
        ring = CAShapeLayer.layer;
        ring.fillColor = nil;
        ring.strokeColor = [UIColor colorWithRed:0.85 green:0.87 blue:0.90 alpha:1].CGColor;
        ring.lineWidth = 2;
        ring.lineCap = kCALineCapRound;
        ring.strokeEnd = 0.75;
        CABasicAnimation *spin = [CABasicAnimation animationWithKeyPath:@"transform.rotation.z"];
        spin.byValue = @(2 * M_PI);
        spin.duration = 2;
        spin.repeatCount = HUGE_VALF;
        [ring addAnimation:spin forKey:@"spin"];
    }
    if (ring.superlayer != host.layer) [host.layer addSublayer:ring];
    ring.position = CGPointMake(x + size/2, y + size/2);
    ring.bounds = CGRectMake(0, 0, size, size);
    ring.path = [UIBezierPath bezierPathWithOvalInRect:CGRectInset(ring.bounds, 2, 2)].CGPath;
    [CATransaction commit];
    return (__bridge_retained void *)ring;
}
