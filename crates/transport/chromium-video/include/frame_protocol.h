#pragma once
#include <mach/mach.h>
#include <stdint.h>
#include <stddef.h>
// Dimensions in this protocol are backing pixels. A 4096-point viewport on
// a 2x Retina display uses the full per-axis budget.
enum { ChromiumMaxBackingPixelsPerAxis = 8192 };

static inline int chromium_frame_size_valid(size_t width, size_t height) {
    return width > 0 && height > 0 &&
           width <= ChromiumMaxBackingPixelsPerAxis && height <= ChromiumMaxBackingPixelsPerAxis;
}

// One immutable, GPU-copied IOSurface per message. MOVE_SEND transfers its
// lifetime to the receiver; no shared buffer may be rewritten after delivery.
struct ChromiumFrameMessage {
    mach_msg_header_t header;
    mach_msg_body_t body;
    mach_msg_port_descriptor_t surface;
    uint32_t width, height, bgra;
    uint64_t sequence;
};
