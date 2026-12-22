#import <UIKit/UIKit.h>

extern void gft_editor_event(int64_t owner, int action, const char *text, int start, int end);

// Godot counts Unicode scalars. UIKit indexes its text storage in UTF-16.
static NSInteger utf16Offset(NSString *s, NSInteger scalars) {
    NSUInteger i = 0;
    while (i < s.length && scalars-- > 0) {
        unichar c = [s characterAtIndex:i++];
        if (CFStringIsSurrogateHighCharacter(c) && i < s.length &&
            CFStringIsSurrogateLowCharacter([s characterAtIndex:i])) i++;
    }
    return i;
}
static int scalarCount(NSString *s) {
    return (int)([s lengthOfBytesUsingEncoding:NSUTF32LittleEndianStringEncoding] / 4);
}

@interface GFTFormEditor : NSObject <UITextFieldDelegate, UITextViewDelegate, UIEditMenuInteractionDelegate>
@property(nonatomic) int64_t owner;
@property(nonatomic) NSInteger limit;
@property(nonatomic,strong) UIView *clip;
@property(nonatomic,strong) UIView<UITextInput> *input;
@property(nonatomic,strong) UIEditMenuInteraction *menu;
@property(nonatomic) BOOL updating;
@end

static GFTFormEditor *active;
@implementation GFTFormEditor
- (NSString *)text {
    if ([self.input isKindOfClass:UITextField.class]) return ((UITextField *)self.input).text ?: @"";
    return ((UITextView *)self.input).text ?: @"";
}
- (void)send:(int)action {
    if (self != active || self.updating || self.input.markedTextRange) return;
    NSString *s = self.text;
    UITextRange *r = self.input.selectedTextRange;
    NSInteger lo = r ? [self.input offsetFromPosition:self.input.beginningOfDocument toPosition:r.start] : 0;
    NSInteger hi = r ? [self.input offsetFromPosition:self.input.beginningOfDocument toPosition:r.end] : lo;
    int start = scalarCount([s substringToIndex:MIN(s.length, MAX(0,lo))]);
    int end = scalarCount([s substringToIndex:MIN(s.length, MAX(0,hi))]);
    gft_editor_event(self.owner, action, s.UTF8String, start, end);
}
- (void)changed { [self send:0]; }
- (void)textViewDidChange:(UITextView *)view { [self changed]; }
- (void)textFieldDidChangeSelection:(UITextField *)field { [self changed]; }
- (void)textViewDidChangeSelection:(UITextView *)view { [self changed]; }
- (BOOL)textFieldShouldReturn:(UITextField *)field {
    if (field.markedTextRange) [field unmarkText];
    [self send:1];
    return NO;
}
- (BOOL)textField:(UITextField *)field shouldChangeCharactersInRange:(NSRange)r replacementString:(NSString *)s {
    return !self.limit || scalarCount([field.text stringByReplacingCharactersInRange:r withString:s]) <= self.limit;
}
@end

void gft_editor_close(void) {
    GFTFormEditor *old = active;
    if (!old) return;
    if (old.input.markedTextRange) { [old.input unmarkText]; [old changed]; }
    if (active != old) return;
    active = nil;
    [old.input resignFirstResponder];
    [old.clip removeFromSuperview];
}

void gft_editor_open(void *handle, int64_t owner, bool multiline, bool editable, int keyboard, bool secret,
                     const char *text, const char *hint, int start, int end, int limit) {
    gft_editor_close();
    UIViewController *controller = (__bridge UIViewController *)handle;
    if (!controller.view.window) return;
    GFTFormEditor *e = [GFTFormEditor new];
    e.owner = owner;
    e.limit = limit;
    e.updating = YES;
    e.clip = [UIView new];
    e.clip.clipsToBounds = YES;
    e.clip.overrideUserInterfaceStyle = UIUserInterfaceStyleDark;
    if (multiline || !editable) {
        UITextView *v = [UITextView new];
        v.editable = editable;
        v.selectable = YES;
        v.text = @(text);
        v.delegate = e;
        e.input = v;
    } else {
        UITextField *f = [UITextField new];
        f.secureTextEntry = secret;
        f.placeholder = @(hint);
        f.delegate = e;
        f.returnKeyType = UIReturnKeyDone;
        f.borderStyle = UITextBorderStyleNone;
        [f addTarget:e action:@selector(changed) forControlEvents:UIControlEventEditingChanged];
        e.input = f;
    }
    e.input.accessibilityLabel = @(hint);
    e.input.backgroundColor = [UIColor colorWithRed:.09 green:.12 blue:.16 alpha:1];
    e.input.smartInsertDeleteType = UITextSmartInsertDeleteTypeNo;
    e.input.keyboardType = UIKeyboardTypeDefault;
    switch (keyboard) {
        case 2: e.input.keyboardType = UIKeyboardTypeNumberPad; break;
        case 3: e.input.keyboardType = UIKeyboardTypeDecimalPad; break;
        case 4: e.input.keyboardType = UIKeyboardTypePhonePad; break;
        case 5: e.input.keyboardType = UIKeyboardTypeEmailAddress; break;
        case 7: e.input.keyboardType = UIKeyboardTypeURL; break;
    }
    if (secret || keyboard == 6) e.input.textContentType = UITextContentTypePassword;
    if (keyboard == 6 || keyboard == 7 || secret) {
        e.input.autocorrectionType = UITextAutocorrectionTypeNo;
        e.input.autocapitalizationType = UITextAutocapitalizationTypeNone;
        e.input.smartQuotesType = UITextSmartQuotesTypeNo;
        e.input.smartDashesType = UITextSmartDashesTypeNo;
    }
    e.menu = [[UIEditMenuInteraction alloc] initWithDelegate:e];
    [e.input addInteraction:e.menu];
    [controller.view addSubview:e.clip];
    [e.clip addSubview:e.input];
    active = e;
    [e.input becomeFirstResponder];
    if ([e.input isKindOfClass:UITextField.class]) ((UITextField *)e.input).text = @(text);
    UITextPosition *a = [e.input positionFromPosition:e.input.beginningOfDocument offset:utf16Offset(e.text,start)];
    UITextPosition *b = [e.input positionFromPosition:e.input.beginningOfDocument offset:utf16Offset(e.text,end)];
    if (a && b) e.input.selectedTextRange = [e.input textRangeFromPosition:a toPosition:b];
    e.updating = NO;
}

void gft_editor_layout(const float *frame, const float *clip, float font, uint32_t color) {
    GFTFormEditor *e = active;
    if (!e) return;
    CGFloat scale = e.clip.superview.contentScaleFactor ?: 1;
    e.clip.frame = CGRectMake(clip[0]/scale, clip[1]/scale, clip[2]/scale, clip[3]/scale);
    e.input.frame = CGRectMake((frame[0]-clip[0])/scale, (frame[1]-clip[1])/scale, frame[2]/scale, frame[3]/scale);
    UIFont *face = [UIFont systemFontOfSize:MAX(1,font/scale)];
    UIColor *ink = [UIColor colorWithRed:((color>>24)&255)/255.0 green:((color>>16)&255)/255.0 blue:((color>>8)&255)/255.0 alpha:(color&255)/255.0];
    if ([e.input isKindOfClass:UITextField.class]) {
        ((UITextField *)e.input).font = face;
        ((UITextField *)e.input).textColor = ink;
    } else {
        ((UITextView *)e.input).font = face;
        ((UITextView *)e.input).textColor = ink;
    }
}

void gft_editor_value(const char *text, bool secret) {
    GFTFormEditor *e = active;
    if (!e || e.input.markedTextRange) return;
    e.updating = YES;
    NSString *s = @(text);
    if ([e.input isKindOfClass:UITextField.class]) {
        UITextField *f = (UITextField *)e.input;
        if (f.secureTextEntry != secret) f.secureTextEntry = secret;
        if (![f.text isEqualToString:s]) f.text = s;
    } else if (![e.text isEqualToString:s]) ((UITextView *)e.input).text = s;
    e.updating = NO;
}

void gft_editor_menu(void) {
    GFTFormEditor *e = active;
    if (!e) return;
    CGRect caret = [e.input caretRectForPosition:e.input.selectedTextRange.end ?: e.input.endOfDocument];
    [e.menu presentEditMenuWithConfiguration:[UIEditMenuConfiguration configurationWithIdentifier:nil
                                      sourcePoint:CGPointMake(CGRectGetMidX(caret),CGRectGetMidY(caret))]];
}
