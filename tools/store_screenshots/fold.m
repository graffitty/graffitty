// Folds or turns the iPhone Duo simulator: `simctl spawn <udid> fold hinge 180`.
//
//   hinge <degrees>      0 is shut, 180 is flat
//   orientation <value>  portrait, pud, landscape-left or landscape-right
//
// `simctl` has no command for this. Xcode's Device Hub sends the simulator a
// private HID event, and this sends the same one. A new Xcode may change it, so
// the caller reads back which screen is on. The event was first described by
// https://github.com/artemnovichkov/hinge and https://github.com/skarol/duoctl (MIT).
#import <Foundation/Foundation.h>
#import <mach/mach_time.h>

typedef struct __IOHIDEvent *Event;
typedef struct __IOHIDEventSystemClient *Client;
extern Client IOHIDEventSystemClientCreateWithType(CFAllocatorRef, int, CFDictionaryRef);
extern void IOHIDEventSystemClientDispatchEvent(Client, Event);
extern CFDataRef IOCFSerialize(CFTypeRef, CFOptionFlags);
extern Event IOHIDEventCreateVendorDefinedEvent(CFAllocatorRef, uint64_t, uint32_t page, uint32_t usage,
    uint32_t version, const uint8_t *data, CFIndex length, uint32_t options);

int main(int count, const char **words) {
    @autoreleasepool {
        if (count != 3) return 2;
        BOOL hinge = !strcmp(words[1], "hinge");
        Client client = IOHIDEventSystemClientCreateWithType(NULL, 4, NULL);
        if (!client) return 1;
        // The provider's name differs between versions of the simulator.
        for (NSString *provider in @[ @"com.apple.Virtualization.VirtualMachines", @"com.apple.Virtualization" ]) {
            NSDictionary *payload = @{
                @"provider" : provider,
                @"source" : hinge ? @"hinge-slider-control" : @"orientation-picker-control",
                @"type" : hinge ? @"range" : @"enum",
                @"value" : hinge ? (id)@(atof(words[2])) : (id)@(words[2]),
            };
            NSData *data = CFBridgingRelease(IOCFSerialize((__bridge CFTypeRef)payload, 1));
            IOHIDEventSystemClientDispatchEvent(client, IOHIDEventCreateVendorDefinedEvent(
                NULL, mach_absolute_time(), 0xFF61, 0x5B, 0, data.bytes, data.length, 0));
        }
        usleep(200000);  // Events leave on their own time.
    }
    return 0;
}
