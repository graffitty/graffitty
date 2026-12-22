#import <UIKit/UIKit.h>
static unsigned edits, submits;
void gpui_form_edit(void *w, const void *s, size_t a, size_t b, size_t c, bool d) { if (d) edits++; }
void gpui_form_submit(void *w) { submits++; }
#import "../../fork/gpui-mobile/src/ios/form_field.m"
int main() {
    @autoreleasepool {
        UIView *host = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 320, 100)];
        for (NSString *name in @[ @"address", @"password", @"API key", @"SSH answer", @"text" ]) {
            NSInteger kind = [name isEqual:@"address"] ? 2 : [name isEqual:@"text"] ? 0 : 1;
            UITextField *previous = nil;
            for (int i = 0; i < 5; i++) {
                BOOL covered = i == 1 || i == 3;
                BOOL modal = i == 1;
                BOOL masked = kind == 1 && i != 1;
                gpui_form_update(host, nil, &edits, name, CGRectMake(0, 0, 300, 38), @"demo", name, 4,
                                 4, kind, masked, NO, covered, modal);
                UITextField *f = gpui_form_current(host);
                if ((previous && f != previous) || f.alpha != (covered ? 0 : 1) || (covered && f.isAccessibilityElement))
                    return 5;
                UIView *hit = [host hitTest:CGPointMake(120, 15) withEvent:nil];
                if ((hit == host) != covered) return 6;
                BOOL editable = [f.delegate textField:f shouldChangeCharactersInRange:NSMakeRange(4, 0) replacementString:@"x"];
                if (editable == modal) return 7;
                previous = f;
                if (!f || f.secureTextEntry != masked || ![f.text isEqual:@"demo"])
                    return 2;
                if (kind != 1 && [f.textContentType isEqual:UITextContentTypePassword])
                    return 4;
                if (kind == 1 && (f.autocorrectionType != UITextAutocorrectionTypeNo ||
                                  f.spellCheckingType != UITextSpellCheckingTypeNo ||
                                  f.inlinePredictionType != UITextInlinePredictionTypeNo ||
                                  ![f.textContentType isEqual:UITextContentTypePassword]))
                    return 3;
            }
            for (int modal = 0; modal <= 1; modal++) {
                gpui_form_update(host, nil, &edits, name, CGRectMake(0, 0, 300, 38), @"demo", name, 4,
                                 4, kind, kind == 1, NO, YES, modal);
                UITextField *f = gpui_form_current(host);
                edits = submits = 0;
                f.text = @"demo한";
                [f sendActionsForControlEvents:UIControlEventEditingChanged];
                [f.delegate textFieldShouldReturn:f];
                if (edits != !modal || submits != !modal) return 8;
            }
            NSLog(@"PASS %@", name);
        }
        return 0;
    }
}
