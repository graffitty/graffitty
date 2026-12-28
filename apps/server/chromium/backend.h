#pragma once
#include <algorithm>
#include <cmath>
#include <string>
#include "include/cef_browser.h"

// One CEF distribution contains both styles. The embedding host chooses when
// creating each browser; no separate Chromium compilation is necessary.
enum class ChromiumBackend { Alloy, Chrome };
static ChromiumBackend backend = ChromiumBackend::Chrome;
static bool alloy() { return backend == ChromiumBackend::Alloy; }
static const char *backendName() { return alloy() ? "alloy" : "chrome"; }
static bool parseBackend(const std::string &name) {
    if (name == "alloy") backend = ChromiumBackend::Alloy;
    else if (name == "chrome") backend = ChromiumBackend::Chrome;
    else return false;
    return true;
}
#ifdef _WIN32
static bool softwareCapture = false;
#endif
static void configureBrowser(CefWindowInfo &info, CefBrowserSettings &settings) {
    settings.windowless_frame_rate = 60;
    // Browser panes are opaque. CEF otherwise enables transparent painting
    // for Alloy's windowless pages, including newly created tabs and popups.
    settings.background_color = CefColorSetARGB(255, 255, 255, 255);
    if (alloy()) {
        info.SetAsWindowless(0);
#ifdef _WIN32
        info.shared_texture_enabled = !softwareCapture;
#else
        info.shared_texture_enabled = true;
#endif
        info.runtime_style = CEF_RUNTIME_STYLE_ALLOY;
    } else info.runtime_style = CEF_RUNTIME_STYLE_CHROME;
}
static void zoomAlloy(CefRefPtr<CefBrowser> browser, int direction) {
    auto host = browser->GetHost();
    host->SetZoomLevel(direction ? host->GetZoomLevel() + direction : 0);
}
// While a page view changes size, Chromium can fit a frame of the old size into
// the new one, with bars around it. Its pixels are not where viewers expect.
inline bool stretchedFrame(const CefAcceleratedPaintInfo &info) {
    const cef_rect_t &content = info.extra.content_rect, &all = info.extra.visible_rect;
    return content.width > 0 && content.height > 0 &&
           (all.width - content.width > 1 || all.height - content.height > 1);
}
// One side of the rendered view. The server chooses it to match what viewers
// see: the page larger or smaller than its CSS size, or a magnified part of it.
inline int renderedSize(CefRefPtr<CefDictionaryValue> params, const char *side) {
    return std::clamp(params->GetInt(side), 64, 4096);
}
