#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <stdlib.h>
#include <string.h>

static NSString *iosTypeFor(const char *mime) {
    NSString *name = [NSString stringWithUTF8String:mime];
    if (!name)
        return nil;
    if ([name isEqualToString:@"text/plain"])
        return UTTypeUTF8PlainText.identifier;
    UTType *type = [UTType typeWithMIMEType:name];
    return type.identifier ?: name;
}

extern "C" bool graffitty_ios_clipboard_write(
    const char *const *mimes,
    const unsigned char *const *datas,
    const size_t *sizes,
    size_t count
) {
    @autoreleasepool {
        NSMutableDictionary<NSString *, id> *item = [NSMutableDictionary dictionaryWithCapacity:count];
        for (size_t i = 0; i < count; ++i) {
            NSString *type = iosTypeFor(mimes[i]);
            if (!type)
                continue;
            NSData *bytes = [NSData dataWithBytes:datas[i] length:sizes[i]];
            if (strcmp(mimes[i], "text/plain") == 0) {
                NSString *text = [[NSString alloc] initWithData:bytes encoding:NSUTF8StringEncoding];
                if (text) {
                    item[UTTypeUTF8PlainText.identifier] = text;
                    continue;
                }
            }
            item[type] = bytes;
        }
        if (item.count == 0)
            return false;
        [UIPasteboard generalPasteboard].items = @[ item ];
        return true;
    }
}

extern "C" unsigned char *graffitty_ios_clipboard_get(const char *mime, size_t *size) {
    @autoreleasepool {
        UIPasteboard *board = [UIPasteboard generalPasteboard];
        NSData *data = nil;
        if (strcmp(mime, ".") == 0) {
            NSMutableArray<NSString *> *names = [NSMutableArray array];
            for (NSString *uti in board.pasteboardTypes) {
                NSString *name = [UTType typeWithIdentifier:uti].preferredMIMEType;
                if (!name && [uti containsString:@"/"])
                    name = uti;
                if (name && ![names containsObject:name])
                    [names addObject:name];
            }
            if (board.hasStrings && ![names containsObject:@"text/plain"])
                [names addObject:@"text/plain"];
            if (board.hasImages && ![names containsObject:@"image/png"])
                [names addObject:@"image/png"];
            data = [[names componentsJoinedByString:@" "] dataUsingEncoding:NSUTF8StringEncoding];
        } else if (strcmp(mime, "text/plain") == 0) {
            data = [board dataForPasteboardType:UTTypeUTF8PlainText.identifier];
            if (!data && board.string)
                data = [board.string dataUsingEncoding:NSUTF8StringEncoding];
        } else if (strcmp(mime, "image/png") == 0) {
            data = [board dataForPasteboardType:UTTypePNG.identifier];
            if (!data && board.hasImages && board.image)
                data = UIImagePNGRepresentation(board.image);
        } else {
            NSString *type = iosTypeFor(mime);
            if (type)
                data = [board dataForPasteboardType:type];
        }
        if (!data || data.length > 64 * 1024 * 1024) {
            *size = 0;
            return nullptr;
        }
        *size = data.length;
        auto *result = (unsigned char *)malloc(data.length ? data.length : 1);
        if (result && data.length)
            memcpy(result, data.bytes, data.length);
        return result;
    }
}

extern "C" void graffitty_ios_clipboard_free(void *data) { free(data); }
