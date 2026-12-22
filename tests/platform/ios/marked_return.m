// Link with frontends/godot/extension/src/ios_text_editor.m in a simulator application.
#import <UIKit/UIKit.h>
#include <stdbool.h>

extern void gft_editor_open(void *, int64_t, bool, bool, int, bool,
                            const char *, const char *, int, int, int);
extern void gft_editor_close(void);

static int submissions;
static NSString *submitted;
static int selectionStart, selectionEnd;

void gft_editor_event(int64_t owner, int action, const char *text, int start, int end) {
    if (owner == 42 && action == 1) {
        submissions++;
        submitted = @(text);
        selectionStart = start;
        selectionEnd = end;
    }
}

static void check(BOOL condition, const char *message) {
    if (!condition) {
        fprintf(stderr, "FAIL %s\n", message);
        exit(1);
    }
}

@interface MarkedReturnApp : UIResponder <UIApplicationDelegate>
@property(nonatomic, strong) UIWindow *window;
@end

@implementation MarkedReturnApp
- (BOOL)application:(UIApplication *)app didFinishLaunchingWithOptions:(NSDictionary *)options {
    self.window = [[UIWindow alloc] initWithFrame:UIScreen.mainScreen.bounds];
    UIViewController *controller = [UIViewController new];
    self.window.rootViewController = controller;
    [self.window makeKeyAndVisible];
    dispatch_async(dispatch_get_main_queue(), ^{
        gft_editor_open((__bridge void *)controller, 42, false, true, 0, false, "🌙", "Name", 1, 1, 0);
        UITextField *field = (UITextField *)controller.view.subviews.lastObject.subviews.lastObject;
        check([field isKindOfClass:UITextField.class] && field.isFirstResponder, "field focus");
        [field setMarkedText:@"한" selectedRange:NSMakeRange(1, 0)];
        check(field.markedTextRange != nil && submissions == 0, "marked text before Done");
        check(![field.delegate textFieldShouldReturn:field], "return delegate");
        check(submissions == 1, "expected exactly one submission");
        check(field.markedTextRange == nil && [submitted isEqualToString:@"🌙한"], "committed text");
        check(selectionStart == 2 && selectionEnd == 2, "Unicode scalar selection");
        gft_editor_close();
        puts("PASS marked Done committed the final syllable once at scalar offset 2");
        fflush(stdout);
        exit(0);
    });
    return YES;
}
@end

int main(int argc, char **argv) {
    @autoreleasepool { return UIApplicationMain(argc, argv, nil, NSStringFromClass(MarkedReturnApp.class)); }
}
