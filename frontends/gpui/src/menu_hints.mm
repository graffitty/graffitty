#import <AppKit/AppKit.h>

// Show shortcuts in a trailing column without registering them as key
// equivalents, which AppKit would run before the workspace sees the keys.
extern "C" void graffitty_menu_hints(const char *json) {
    NSData *data = [[NSString stringWithUTF8String:json] dataUsingEncoding:NSUTF8StringEncoding];
    NSDictionary *menus = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    for (NSString *name in menus) {
        NSMenu *menu = [NSApp.mainMenu itemWithTitle:name].submenu;
        NSDictionary *hints = menus[name];
        NSFont *font = menu.font ?: [NSFont menuFontOfSize:0];
        NSDictionary *style = @{NSFontAttributeName: font};
        CGFloat width = 0, trailing = 0;
        for (NSMenuItem *item in menu.itemArray) {
            NSString *hint = hints[item.title];
            if (!hint || item.keyEquivalent.length) continue;
            width = MAX(width, [item.title sizeWithAttributes:style].width);
            trailing = MAX(trailing, [hint sizeWithAttributes:style].width);
        }
        for (NSMenuItem *item in menu.itemArray) {
            NSString *hint = hints[item.title];
            if (!hint || item.keyEquivalent.length) continue;
            NSMutableParagraphStyle *paragraph = [NSMutableParagraphStyle new];
            paragraph.tabStops = @[[[NSTextTab alloc] initWithTextAlignment:NSTextAlignmentRight
                location:ceil(width + trailing) + 24 options:@{}]];
            NSMutableAttributedString *title = [[NSMutableAttributedString alloc]
                initWithString:[NSString stringWithFormat:@"%@\t%@", item.title, hint]
                attributes:@{NSFontAttributeName: font, NSParagraphStyleAttributeName: paragraph}];
            [title addAttribute:NSForegroundColorAttributeName value:NSColor.secondaryLabelColor
                range:NSMakeRange(item.title.length + 1, hint.length)];
            item.attributedTitle = title;
        }
    }
}
