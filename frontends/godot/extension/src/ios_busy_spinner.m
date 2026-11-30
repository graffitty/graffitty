#import <UIKit/UIKit.h>
#import <QuartzCore/QuartzCore.h>

// OS adapter only: turns Godot's busy spinner in Core Animation.
//
// Godot runs its frame loop on the main thread. Work that blocks it, such as
// building a workspace, would freeze a spinner Godot draws. A layer animation
// runs in the system's render server, so it keeps turning until Godot hides
// it. The views never take touches. Called on Godot's main thread.
static NSMutableDictionary<NSNumber *, UIView *> *gft_spinners(void) {
    static NSMutableDictionary<NSNumber *, UIView *> *views;
    if (!views) views = [NSMutableDictionary dictionary];
    return views;
}

// Lucide's loader-circle: a 288-degree arc, radius 9 and stroke 2 on a
// 24-unit square, with round caps.
static UIView *gft_spinner_view(uint32_t argb) {
    UIView *view = [[UIView alloc] initWithFrame:CGRectZero];
    view.userInteractionEnabled = NO;
    view.isAccessibilityElement = NO;
    view.backgroundColor = UIColor.clearColor;
    CAShapeLayer *arc = [CAShapeLayer layer];
    arc.fillColor = UIColor.clearColor.CGColor;
    arc.lineCap = kCALineCapRound;
    arc.strokeColor = [UIColor colorWithRed:((argb >> 16) & 0xff) / 255.0
                                      green:((argb >> 8) & 0xff) / 255.0
                                       blue:(argb & 0xff) / 255.0
                                      alpha:((argb >> 24) & 0xff) / 255.0].CGColor;
    [view.layer addSublayer:arc];
    return view;
}

// Show spinner `spinner` over a `size`-pixel square at surface pixels (x, y),
// starting at `degrees` so it continues the turn Godot was drawing.
void gft_ios_spinner_update(void *window_handle, int64_t spinner, float x, float y, float size,
                            float degrees, uint32_t argb, float period_seconds, bool visible) {
    NSNumber *key = @(spinner);
    UIView *view = gft_spinners()[key];
    if (!visible) {
        [view.layer removeAllAnimations];
        [view removeFromSuperview];
        [gft_spinners() removeObjectForKey:key];
        return;
    }
    UIViewController *controller = (__bridge UIViewController *)window_handle;
    if (![controller isKindOfClass:UIViewController.class] || !controller.view) return;
    CGFloat scale = controller.view.contentScaleFactor > 0 ? controller.view.contentScaleFactor : 1;
    CGRect frame = CGRectMake(x / scale, y / scale, size / scale, size / scale);
    BOOL starting = view == nil;
    if (starting) {
        view = gft_spinner_view(argb);
        gft_spinners()[key] = view;
        [controller.view addSubview:view];
    }
    // Position and bounds leave the rotation animation's transform alone.
    view.bounds = CGRectMake(0, 0, frame.size.width, frame.size.height);
    view.center = CGPointMake(CGRectGetMidX(frame), CGRectGetMidY(frame));
    CAShapeLayer *arc = (CAShapeLayer *)view.layer.sublayers.firstObject;
    CGFloat unit = frame.size.width / 24.0;
    arc.frame = view.bounds;
    arc.lineWidth = 2 * unit;
    arc.path = [UIBezierPath bezierPathWithArcCenter:CGPointMake(frame.size.width / 2, frame.size.height / 2)
                                              radius:9 * unit
                                          startAngle:0
                                            endAngle:288.0 * M_PI / 180.0
                                           clockwise:YES].CGPath;
    if (!starting) return;
    CGFloat from = degrees * M_PI / 180.0;
    CABasicAnimation *turn = [CABasicAnimation animationWithKeyPath:@"transform.rotation.z"];
    turn.fromValue = @(from);
    turn.toValue = @(from + 2 * M_PI);
    turn.duration = period_seconds > 0 ? period_seconds : 1;
    turn.repeatCount = HUGE_VALF;
    turn.removedOnCompletion = NO;
    [view.layer addAnimation:turn forKey:@"gft-turn"];
    // Godot may hold this run-loop turn for over a second: send the layer to
    // the render server now, not when the turn ends.
    [CATransaction flush];
}
