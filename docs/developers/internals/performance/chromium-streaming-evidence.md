# Chromium streaming implementation record

Recorded evidence; these results apply to the named runs and artifacts.

## Scope

This record describes streaming mechanisms and dated measurements. Current
capability/protocol definitions remain the shared source of truth; obsolete
pre-negotiation formats are not alternate supported contracts.

## Pause and raster policy

Offscreen or <96 physical-pixel pages report height 0, retain topology/input,
and stop frame delivery. Initially tiny panes pause immediately; displayed ones
wait 0.5 s and resume at 128 px. Paused panes consume no video budget. Capture
stops when all viewers pause, including shared local GPU viewers.

The largest viewer determines raster demand on every platform. Scale is tier/CSS
height, clamped 1/8–3 with no side over 4096 px; 0.85–1.2 stays exactly 1 and
unknown demand retains CSS resolution. Without a GPU an enlarged page is limited
to 1920 × 1200 px in total. A Retina window counts its display scale. Device
emulation changes raster/capture, not CSS layout/DPR. Retain idle surfaces for late viewers/keyframes.

A page zoomed past the window draws only its visible part, up to 12× CSS size:

- The client sends `regions` in `chromium_stream`: the part as fractions of the
  page, and the lines of pixels it covers. Old servers ignore it.
- The server uses it for a page with exactly one viewer, unless the whole page
  is about as sharp. Local GPU sharing always gets whole pages.
- Consecutive parts differ in size and shape, which tells a late frame apart.
  Each part starts a new video epoch, and its frames carry `region`.
- The client paints the part over its last whole picture. Outside the part the
  page can be out of date until the next part arrives.

A new scale of the whole page also passes through a slightly lower view, for
one frame. Chromium stretches its last frame over a new size of the same shape,
so a page at 1.8× showed at 1.8 × 1.8 for about 0.1 s. Bars around the stretched
frame now give it away, and it is dropped.

Code: `chromium_region.rs` (server), `VisiblePart` in `chromium_presentation.rs` (client).

## Encoding and recovery

Packets identify codec, epoch, sequence, keyframe, and dimensions; payloads are
complete access units with configuration in keyframes. Video profile: 8-bit 4:2:0,
no B-frames, target 60 FPS subject to source updates.
Capture/encoding runs outside input/session loops; raw capture retains newest state.
Reference packets remain ordered. Reset requests keyframes; decoder rejection
removes that codec for the connection and renegotiates independently of terminal input.
PNG is an explicit advertised preview; required-video clients fail with no common codec.

ACK window starts at four, grows toward RTT×60+2 (max16) below 25 ms queueing,
and shrinks by a quarter per RTT above 60 ms. Four fixed credits limited a 130 ms
link to ~26 FPS. Slow clients cannot force unbounded storage.

## GPU ownership and control

Copy borrowed IOSurfaces once into immutable owned storage, retain through
VideoToolbox encoding, and release Mach rights correctly after failed sends.
No PNG/JPEG/CPU conversion occurs in the hardware encoder path. This is not
end-to-end zero-copy: the recorded remote client still uploaded decoded pixels.

Private CDP sockets use event-driven GCD reads; median server→page input changed
15→5 ms from the old 20 ms tick. Image readback/compression uses a separate worker.
No public debug listener or image-capture CDP escape is opened.

## Video datagrams beside the WebSocket

Only encrypted OPAQUE logins with `video-datagram-v1` receive an offer containing
UDP port/ssrc. Local capability logins receive no unencrypted datagram path.
Hello/reply confirmation establishes the path/NAT state; three seconds without
hellos returns video to WebSocket. Switching restarts recovery state.
The WebSocket retains login, control, terminal traffic, ACKs, loss/keyframe/codec messages.
Reassembly/loss handling runs on a worker. The “WebSocket video” warning explains
missing offer, socket failure, no reply, or stopped replies.

## Presentation and recorded measurements

Pages composite beneath the workspace canvas; a pane hole and sheet shader preserve
later overlays. SM-T733 at 1440p/HEVC: canvas 30 vs beneath-canvas 37 page FPS;
frame draw 21.5→11.7 ms, world pass ~14 ms remained dominant. These are specific runs.

## Input and menus

Chrome macOS uses native finger/momentum phases, accumulated subpixel deltas, and
eventTime spacing. Alloy's windowless wheel API uses synthetic phases and stops at edges.
CEF context menus preserve IDs/state/submenus and return selection/dismissal;
remote request tokens route to the originating viewer, not the hidden host window.
Website handlers can suppress the default menu.

macOS HTML select menus redirect both `attachPopUpWithFrame:inView:` and
`performClickWithFrame:inView:` for captured windows. Redirecting only the latter
leaves an AppKit popup at the hidden host's coordinates and can prevent reopening.
Visible native browser windows retain AppKit's normal behavior.
`tests/chromium/chromium_nested_bundle_e2e.py <host.app> --select-menu` passed
cancellation, repeated reopening, selection, disabled-action rejection and checked
state on macOS. This host test does not verify the final popup's screen position in the app.

## Build and validation

Build static pinned FFmpeg with `tools/build_chromium_video.py`, then the CEF host,
server, and extension. The low-delay patch waits for asynchronous no-B-frame output.
Recorded M1 Max HEVC/H.264, desktop/emulator HEVC, physical tablet decode/scroll,
multi-client/resize/recovery/rejection/preview checks passed in their environments.
Those runs did not exercise AV1 hardware or Windows/Linux hardware backends.

Incoming tab/session Chromium streams request frames as soon as they are subscribed,
before the transition's projected geometry is readable. They stay awake through the
session flight, then return to normal offscreen/small-pane settling. Paused panes
retain their last picture with a gray overlay, without a large status label.
