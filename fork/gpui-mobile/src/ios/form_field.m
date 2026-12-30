#import <UIKit/UIKit.h>
#import <objc/runtime.h>

extern void gpui_form_edit(void *window, const void *bytes, size_t length,
                           size_t location, size_t selected, bool changed);
extern void gpui_form_submit(void *window);
extern bool gpui_form_focus_now(bool blocked, bool first_responder);
extern uint8_t gpui_form_focus_step(bool fresh, bool blocked, bool pending);
extern bool gpui_scratch_transfers_focus(bool scratch_first_responder, bool scratch_ime_only);

@interface GPUIFormField : UITextField <UITextFieldDelegate>
@property(nonatomic) void *gpuiWindow;
@property(nonatomic, copy) NSString *lastText;
@property(nonatomic) NSRange lastSelection;
@property(nonatomic) BOOL updating;
@property(nonatomic) BOOL blockEdits;
@property(nonatomic) BOOL pendingFocus;
@end

@implementation GPUIFormField
- (void)publish {
    if (self.updating || self.blockEdits || !self.gpuiWindow) return;
    NSString *text = self.text ?: @"";
    UITextRange *range = self.selectedTextRange;
    if (!range) return;
    NSRange selection = NSMakeRange([self offsetFromPosition:self.beginningOfDocument toPosition:range.start],
                                    [self offsetFromPosition:range.start toPosition:range.end]);
    BOOL changed = ![text isEqualToString:self.lastText];
    if (!changed && NSEqualRanges(selection, self.lastSelection)) return;
    self.lastText = text;
    self.lastSelection = selection;
    NSData *utf8 = [text dataUsingEncoding:NSUTF8StringEncoding];
    gpui_form_edit(self.gpuiWindow, utf8.bytes, utf8.length, selection.location, selection.length, changed);
}
- (void)textFieldDidChangeSelection:(UITextField *)field { [self publish]; }
// Every focus request passes here: GPUI's keyboard requests, hardware-keyboard
// focus and requests queued just before a popup covered the field. Under a
// toast the hidden field still takes focus and typing, so it stays the one
// keyboard owner. A modal over it (blockEdits) keeps the focus it has but
// takes none; the request waits for the modal to close (Android
// FormField.keyboard).
- (BOOL)becomeFirstResponder {
    if (!gpui_form_focus_now(self.blockEdits, self.isFirstResponder)) {
        self.pendingFocus = YES;
        return NO;
    }
    return [super becomeFirstResponder];
}
// An empty input view hides the software keyboard while the field's input
// method still composes hardware keys.
- (void)gpuiSetImeOnly:(BOOL)hidden {
    if ((self.inputView != nil) == hidden) return;
    self.inputView = hidden ? [UIView new] : nil;
    if (self.isFirstResponder) [self performSelector:@selector(reloadInputViews) withObject:nil afterDelay:0];
}
- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    [self gpuiSetImeOnly:NO];
    [super touchesBegan:touches withEvent:event];
}
- (BOOL)textField:(UITextField *)field shouldChangeCharactersInRange:(NSRange)range replacementString:(NSString *)text {
    return !self.blockEdits;
}
- (BOOL)textFieldShouldReturn:(UITextField *)field {
    if (self.blockEdits) return NO;
    [field unmarkText];
    [self publish];
    if (self.gpuiWindow) gpui_form_submit(self.gpuiWindow);
    return NO;
}
@end

static char fieldKey;

UITextField *gpui_form_current(UIView *host) {
    return objc_getAssociatedObject(host, &fieldKey);
}

void gpui_cancel_responder_requests(UIView *target) {
    if (!target) return;
    // A newer keyboard request or dismissal supersedes a deferred focus.
    if ([target isKindOfClass:GPUIFormField.class]) ((GPUIFormField *)target).pendingFocus = NO;
    [NSObject cancelPreviousPerformRequestsWithTarget:target selector:@selector(becomeFirstResponder) object:nil];
    [NSObject cancelPreviousPerformRequestsWithTarget:target selector:@selector(resignFirstResponder) object:nil];
}

BOOL gpui_form_remove(UIView *host) {
    GPUIFormField *field = (GPUIFormField *)gpui_form_current(host);
    if (!field) return NO;
    BOOL hadFocus = field.isFirstResponder;
    gpui_cancel_responder_requests(field);
    field.gpuiWindow = NULL;
    field.delegate = nil;
    if (hadFocus) [field resignFirstResponder];
    [field removeFromSuperview];
    objc_setAssociatedObject(host, &fieldKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    return hadFocus;
}

// Returns YES when a deferred focus request may resume: the modal over the
// field has just closed. Rust then repeats whichever request still stands.
BOOL gpui_form_update(UIView *host, UIView *scratch, void *window, NSString *identity,
                      CGRect frame, NSString *text, NSString *hint, NSUInteger start, NSUInteger end,
                      NSInteger kind, BOOL masked, BOOL requested, BOOL covered, BOOL blockEdits) {
    GPUIFormField *field = (GPUIFormField *)gpui_form_current(host);
    BOOL fresh = ![field.accessibilityIdentifier isEqualToString:identity];
    // A replacement inherits focus, or a focus its blocked predecessor deferred.
    BOOL scratchKeyboard = gpui_scratch_transfers_focus(scratch.isFirstResponder, scratch.inputView != nil);
    BOOL transfer = scratchKeyboard || (fresh && (field.isFirstResponder || field.pendingFocus));
    if (fresh) {
        // The software keyboard stays down if it was down on the previous field.
        BOOL imeOnly = field.inputView != nil && !scratchKeyboard && !requested;
        gpui_form_remove(host);
        field = [[GPUIFormField alloc] initWithFrame:frame];
        field.accessibilityIdentifier = identity;
        [field gpuiSetImeOnly:imeOnly];
        field.gpuiWindow = window;
        field.delegate = field;
        field.textColor = UIColor.whiteColor;
        field.backgroundColor = [UIColor colorWithWhite:0.11 alpha:1];
        field.borderStyle = UITextBorderStyleNone;
        field.font = [UIFont systemFontOfSize:16];
        [field addTarget:field action:@selector(publish) forControlEvents:UIControlEventEditingChanged];
        [host addSubview:field];
        objc_setAssociatedObject(host, &fieldKey, field, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    field.updating = YES;
    // UIKit skips transparent views during hit testing, so touches reach the
    // GPUI popup or toast. Keep the field attached so it keeps its focus.
    // A modal ignored native edits, so its close restores GPUI's selection.
    BOOL unblocked = field.blockEdits && !blockEdits;
    field.blockEdits = blockEdits;
    field.alpha = covered ? 0 : 1;
    field.isAccessibilityElement = !covered;
    field.accessibilityElementsHidden = covered;
    field.frame = frame;
    field.placeholder = hint;
    if (fresh) {
        field.keyboardType = kind == 2 ? UIKeyboardTypeURL : kind == 3 ? UIKeyboardTypeNumberPad : UIKeyboardTypeDefault;
        if (kind != 0) {
            field.autocapitalizationType = UITextAutocapitalizationTypeNone;
            field.autocorrectionType = UITextAutocorrectionTypeNo;
            field.spellCheckingType = UITextSpellCheckingTypeNo;
            field.smartQuotesType = UITextSmartQuotesTypeNo;
            field.smartDashesType = UITextSmartDashesTypeNo;
            if (@available(iOS 17.0, *)) field.inlinePredictionType = UITextInlinePredictionTypeNo;
        }
        if (kind == 1) field.textContentType = UITextContentTypePassword;
        if (kind == 3) field.textContentType = UITextContentTypeOneTimeCode;
    }
    BOOL secureChanged = field.secureTextEntry != masked;
    if (secureChanged) field.secureTextEntry = masked;
    if (secureChanged || ![field.text isEqualToString:text]) field.text = text;
    start = MIN(start, text.length);
    end = MAX(start, MIN(end, text.length));
    NSRange selected = NSMakeRange(start, end - start);
    // A toast alone never moves the caret: that would end the keyboard's
    // open syllable while typing goes on under it.
    if (!field.markedTextRange && (secureChanged || fresh || unblocked || !NSEqualRanges(field.lastSelection, selected))) {
        UITextPosition *a = [field positionFromPosition:field.beginningOfDocument offset:start];
        UITextPosition *b = [field positionFromPosition:field.beginningOfDocument offset:end];
        if (a && b) field.selectedTextRange = [field textRangeFromPosition:a toPosition:b];
    }
    field.lastText = text;
    field.lastSelection = selected;
    field.updating = NO;
    if (fresh) field.pendingFocus = requested || transfer;
    // Rust `FormFocusStep`: 0 stay, 1 resume through Rust, 2 focus now.
    uint8_t step = gpui_form_focus_step(fresh, blockEdits, field.pendingFocus);
    if (step == 0) return NO;
    field.pendingFocus = NO;
    // Unblocked later: a keyboard dismissed meanwhile must stay down, and
    // hardware-keyboard focus needs its grace stamp, so Rust decides.
    if (step == 1) return YES;
    gpui_cancel_responder_requests(scratch);
    gpui_cancel_responder_requests(host);
    [field performSelector:@selector(becomeFirstResponder) withObject:nil afterDelay:0];
    return NO;
}
