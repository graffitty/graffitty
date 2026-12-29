#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13", "numpy>=2", "websocket-client"]
# ///
"""Cmd+B in GPUI: the workspace moves once, smoothly, from where it was to
where it lands. Catches a transient zoom or position jump even when the first
and last frames are right, and a slide that lands in one frame.

Quiet: a private server, the workspace bench's hidden window and offscreen
GPU readback. Nothing is shown or focused. Build first (release):

    cargo build --release -p graffitty-gpui --features terminal-bench
    uv run tests/gpui/dock_toggle_probe.py --evidence <new directory>

Exit 0: every toggle moves monotonically. Exit 1: a frame jumps. Exit 2: the
run cannot be judged.

How it judges (frames from terminal_bench/workspace/dock_toggle.rs):

1. The pane prints a 10 x 5 cell magenta block at row 3, column 1. Its box in
   each PNG is what the user sees, whatever is held, stretched or reflowed.
2. Main View (hide, show), with the sidebar as a rail and unfolded: the
   block's left, top and width only move from the first frame's value toward
   the last frame's, within TOLERANCE px.
3. No single frame moves further than the docks' own 20 ms steps allow in the
   time since the last frame plus SLACK_MS (hiding doubles each step, showing
   covers a quarter of what remains), plus INSTANT_MARGIN of the travel.
4. Reversed mid-slide: the block heads toward where hiding lands, then
   straight back to where it started. The second Cmd+B waits for a recorded
   frame with the edge part-way (else invalid: fixture); the way out obeys
   rule 3's step bound toward where hiding lands, so a block that leaves
   the start in one frame too far is a jump, not an invalid run.
5. Zoomed out (hide, show): the docks slide over a fixed workspace; the block
   stays within FIXED px of where it started. A frame without the block is a
   jump (blank or wrong image on screen).
6. Cmd+wheel mid-slide (once the edge moves, and while a held image waits):
   Main View rules until the gesture. From then on the docks finish over a
   fixed workspace: only the zoom about the window's centre moves the block.
   Each PNG shows the render after its row, so the zoom is read from the
   block: its four edges fit one scale about the centre, the scale only heads
   one way, and it rests at the recorded projection scale. The notch zooms
   out, keeping the block clear of the docks; a clipped block is invalid.
   A control sends the same input at rest first: if that does not zoom, the
   synthetic input is at fault (invalid); if it does, a mid-slide gesture
   that does not zoom was dropped (fail).
7. Cmd+trackpad burst (phased pixel scroll, two events a frame) from the
   frame after Cmd+B, while a held image shows, and the same burst at rest
   as the control. Rule 6's geometry holds for both. Every event reaches the
   workspace; the rest control zooms by the burst's own total; the held one
   keeps at least one event for the held frame, lands at the control's
   zoom (the kept events apply once, in full) and catches up in no frame
   more than BURST_STEP_RATIO times the control's largest step. With no held
   frame showing (Flat 3D never holds), the same rules judge the burst on
   the live slide, labelled "live" rather than "held".
8. Early burst: the same burst and rules, its first events sent right after
   the Cmd+B frame draws, before the probe yields (gpjump11's race, made
   certain). The zoom is anchored on the state that frame left
   (`pre_gesture`). The first event must meet its pipeline's state, or the
   run is invalid: held (Flat 2D), the capture frame on screen and the
   freeze taken before the docks move or the area is requested, and the
   event kept for it; live (Flat 3D), the new area driven with its
   layout_applied still due and the edge exactly where it started.
9. nav-toggle-snap: zoomed out of Main View (as near 7% as whole notches
   allow; the bench steers it by the actual fits), Cmd+B, then on the
   slide's frame 2 the Cmd+wheel notches that land within Main View's snap
   distance of where the wheel aims. Invalid unless the start (zoomed out,
   off both Mains' held detent, as steered), the frame and the planned
   landing hold. Until the input the docks slide over a fixed
   workspace. The input's own motion is never a jump: wheel steps zoom
   about the pointer, and the detent may snap the position once. The first
   image that changes must be such a step, no larger than the wheel eases
   in that time. Any other motion heads for the landing at Main View's
   expansion pace (a quarter of what remains per 20 ms). Resting on the
   docks-shown Main View from before Cmd+B, or leaving a pose in one
   frame, is a stale-target jump. The view lands where the last row says;
   off Main View, at the zoom the wheel aimed for. nav-toggle-snap-wheel and
   nav-toggle-snap-pad start centred on Main View after Cmd+B (the gap
   within the detent's entering band, else invalid) and must snap: on the
   wheel's landing, or on the trackpad step that enters Main's zoom band
   (not before), mid-slide. They start from the area laid out for the docks
   shown, and point their input where its zoom lands centred on the Main
   View the detent snaps to (the area the snap lays out); the cyan block
   near the pane's middle measures them, and must show whole in every frame
   (else invalid). Both must end in Main View, as the app fits it at rest;
   anything else fails. nav-show-snap-wheel and nav-show-snap-pad check the
   same the other way: from Main View with the docks hidden, zoomed out
   already centred on the Main View the docks will leave, Cmd+B shows them
   and the input, about the window's centre, must snap onto it; resting on
   the docks-hidden Main View from before Cmd+B is then the stale target.
   Far out, the pane title
   (one size on screen) covers the block's top: that edge is read from the
   width and the bottom by the block's shape where it shows whole.
10. nav-toggle-pad-early and nav-toggle-wheel-early: zoomed out, a
   Cmd+trackpad zoom sent right after Cmd+B before its frame draws, or Cmd+B
   while a Cmd+wheel notch still eases. The camera holds through a navigated
   Cmd+B, so the input must zoom by all it sent, about the pointer: any
   image change that is no such zoom, or an end short of it (by more than
   EARLY_ZOOM), fails. The cyan block measures it, whole in every frame.
   Invalid if the input reached no handler, or the wheel had stopped before
   Cmd+B.
11. nav-toggle-snap-leave: nav-toggle-snap-pad's steps up to its snap; once
   that frame drew, before the server's reply to the area it laid out is
   processed, one Moved step out of Main's band, drawn at once. Invalid unless
   the snap came on the planned step, the server's area was still the old one
   (or its reply pending) at the leave, and the leave left Main View. From the
   input on, every image change is a zoom about the pointer, but for one
   detent snap; anything else (the panes laid out again) fails, as does an
   end off the leave's zoom or the last row.
12. Far edges (Main View hide and show, unfolded and rail, no gesture or
   reversal): the pane's right and bottom edges as each PNG renders them
   (a step that holds across the pane's rows, `edge_profile`: glass and
   scenery vary from row to row, an edge does not) stay between the first
   frame's value and the last frame's, within EDGE_MARGIN px, only move
   toward the last within TOLERANCE px, and no frame covers more than
   EDGE_STEP of a travel over MIN_TRAVEL px. A stationary edge's pixels
   stay as they were (EDGE_STABLE). Catches gpworld7: the
   first slide frame drew the target layout's right edge 616 device px
   inside the window, then glided back. Rows are read before their draw,
   so only pixels are judged. On the desktop the world behind the panes is
   the pane fill itself, so the app launches with `--bg=EDGE_BACKDROP`
   (`--backdrop`): the world turns that colour, the panes keep theirs.
   With the backdrop, an edge that cannot be measured (its step at rest
   under EDGE_MIN, or the rest frames not showing the recorded rect) makes
   the run invalid; with `--backdrop none` it is reported
   "not measured". `launch.json` records the world and backdrop.
13. Opt-in (`--tui`, `--tui-split`, `--tui-delay-ms`): a full-screen app
   that repaints on SIGWINCH runs in the pane (both panes when split), and
   only the Main View phases run. Its content must show without a gap,
   cover each moving tile to its edges as at rest (no bare strip), switch
   once to the new repaint, end on the last one, see one PTY size per
   toggle and stay inside the pane; staleness, held frames and repaint
   latency are reported. See dock_toggle_tui.py.
14. main-fold-hide, as a user toggles quickly: Main View with the docks
   shown and the sidebar a rail; the sidebar unfolds and Cmd+B hides the
   docks on the frame after the unfold's slide ends, its area edit possibly
   still unanswered (`fold.open` reports whether it was). Judged as a Main
   View hide (rules 2 and 3, from the unfolded rest), and: after frame 0
   the server's area takes at most one new value and ends as the last frame
   lays it out; each pane's PTY grid changes at most once and the block
   shows in every frame. An intermediate area or grid (the unfold's edit
   landing mid-slide, then the hide's) fails.
15. Opt-in (`--remote-owner`): another private client (`RemoteOwner`)
   claims Beta's Main area (REMOTE_AREA, wider than any window, so the app
   letterboxes it) before the app starts, and stays active (`main_view`
   every REMOTE_BEAT s, inside the server's 3 s hold) and connected until
   the app quits. Only the Main View phases run; rules 2, 3 and 12 judge
   them as usual. On every row and every drawn image of each toggle, the
   app's area and the server's stay the claimed one, the app stays a
   non-owner (`size_owner` "other", not `driven`) and the PTY grid stays as
   claimed. Both rests show Main View's letterbox fit (`main_fit`) within
   REMOTE_FIT_SCALE and REMOTE_FIT_PX. Every PNG shows the block where the
   projection drawn for it places it, within REMOTE_PLACE_PX: the pane as
   drawn (`drawn`) scales the block's four edges as at the phase's first
   frame, with no other free parameter. The pane title keeps one size on
   screen and covers the top rows when zoomed out (gpremote1: 12 device px
   at 0.405), so this run prints the block from REMOTE_BLOCK_ROW down. A
   frame at a stale projection (a snap) or scaled on one axis (a stretch,
   one edge of the axis off) fails.
   A frame holding the capture image is placed where the previous one was. The
   client losing the area, or seeing it or the grid change, fails. Invalid
   unless the claim was accepted and the client stayed connected.
   `remote.json` keeps what the client saw.
16. With `--remote-owner`, four inputs, each once a Cmd+B that hides the
   docks has landed (`judge_remote_inputs`; rows up to the input keep rule
   15's area and role; each phase judged on its own). Each input goes out
   after REMOTE_STILL drawn frames that repeat the one before them (else
   invalid: GPUI may draw a slide's last step on its own between bench
   frames, gpremote3 flat-2d remote-zoom frame 7); motion is measured from
   the last of them. The run turns the typing effects that move a pane off
   (REMOTE_TYPING_FX in client.toml): a key press in flat-3d otherwise
   eases the camera (gpremote3: x0.9833) and bends the wall into its typing
   saddle (gpremote4: the block 9 px right, the pane unmoved). Every row
   must report none still on (`typing_fx`) and no bend (`curvature`),
   judged apart from the geometry. remote-claim-refused: a key press (the production
   typing path; the fixture's PTY echo is off) while the owner is active
   sends a claim that is refused, and no frame moves the pane or the block
   or shows any area but the claimed one. remote-zoom: one Cmd+wheel notch;
   every drawn pane is the landed one zoomed about the pointer by one scale
   heading one way, no claim, the block placed as in rule 15. remote-pan:
   a drag pan by REMOTE_PAN leaves Main View's detent band (the bench's
   `detent` gap past its band after the drag; else invalid) and moves every
   drawn pane by exactly that, its size kept. remote-claim-accepted (last): once the owner has been quiet past
   the server's hold, the key press's claim hands this window the area
   once; every drawn area is the server's as drawn (never one it has not
   confirmed), going from the claimed area to the new one once, and the
   window ends the owner. Invalid if a claim never went out, the notch or
   pan did not move the view, or the claim was not accepted.
17. With `--typing` (alone), from Main View with the typing camera at rest
   and the typing effects on: one key press (PTY echo off), twice without
   Cmd+B and once with Cmd+B TYPING_LEAD later, for the docks hiding and
   again showing (`judge_typing`). Each drawn row records the typing camera
   relative to Main View as that frame drew it: Main View's canvas corners
   and centre at `p * zoom + offset`, in flat-3d then through the wall the
   paint recorded (`Wall::project`: the residual 3D wall, or the crisp
   canvas), in canvas device px (`typing_camera.points`, which surface in
   `typing_camera.surface`; the shader's ripple and blur are not in
   them), and when it drew from the key on the
   camera's own clock (`typing_ms`: at most 50 ms a frame, so slow frames
   do not skew it). Each phase first waits for the camera's own rest
   (`Camera::idle`). Runs are compared at the same time from the key, only
   inside the other's samples. Cmd+B may add at most TYPING_DRIFT_PX to the
   camera's own motion (the second control). Invalid when the two controls
   differ by more than that or share no time, the run is mostly outside
   the control's samples, or a drawn row sampled no point (a flat-3d paint
   that recorded no wall). With `--typing-fixed-step` every typing row adds
   exactly TYPING_STEP_MS and, while the camera runs, its draw took the one
   step the bench granted it (`typing_step.taken`; adaptive.rs
   `bench_clock` holds the camera still on the frames GPUI draws on its own,
   `typing_step.held_frames`); else invalid. At variable cadence the
   camera's motion turns where typing ends (TYPING_IDLE_MS), between two
   control samples, so a straight line across them can be off by
   |velocity change| x interval / 4 (`raw_bound_px`: 3 to 4.5 px on
   navlive2d200, navlive3d200). Where that turn is measured
   (`idle_boundary`: the weight first falls across TYPING_IDLE_MS, and the
   line through the two samples before it and the parabola through the
   three after it, on the curved decay, meet there within TYPING_DRIFT_PX),
   a run row inside it is compared with that line or parabola on its side; otherwise, as for a camera that turned a frame early
   (navlive2d198), the straight line. Both are kept (`raw`, `idle_boundary`).
18. Opt-in (`--fit-pan`, with `--remote-owner`; `judge_fit_pan`): from
   Main View zoomed out, Cmd+B on frame 1, Fit to Main View on frame 2 with
   the docks still sliding, then a drag pan by REMOTE_PAN once the fit runs
   (`fit-pan`). Another client owns the area, so every offer this window
   sends is a claim (`Follow::observe`); each row and drawn image records
   the one in flight by its request id (`offer_ticket`). Invalid if one was
   in flight before Fit to Main View (a claim from before), the pan did not
   interrupt a running fit, or the drag stayed in Main View. The pan moves
   every pane by exactly REMOTE_PAN (from the view shown as it went out),
   the next frame draws it there, and nothing moves after it; rows off the
   slide show the block where their pane places it (rule 15). No claim goes
   out after the pan. `fit-pan-return` (last) then has the owner go quiet
   past the server's hold, returns to Main View without a claim and watches
   FIT_WATCH_FRAMES frames: any claim now would be accepted, so the owner
   client seeing the area change hands, the window becoming its owner, or a
   claim in flight after the return fails. Claims the fit sent before the pan
   are reported (`claims.fit`).
19. Opt-in (`--panel-open`; `judge_panel`, `judge_panel_landing`): the
   docks hidden, Agents opened by its menu action (`Action::Agents`) shows
   them as Cmd+B does, in Main View (`panel-open-main`) and zoomed out
   (`panel-open-nav`). Each follows its control (`panel-control-*`: Agents
   docked and open, the docks hidden, Cmd+B). Agents starts closed by its
   own menu action from a dock (`panel_closed_from`), else invalid. It
   opens on that side; the docks slide (a row with the edge part-way); the
   server's area changes at most once, and no more often than the
   control's, as each pane's PTY grid. Rules 2 and 3 judge Main View, with
   the docks' shown insets as they land; zoomed out, no frame moves the
   block more than FIXED px. Both land where the control's Cmd+B does,
   within TOLERANCE px (invalid if they started apart by more than FIXED).
20. With `--typing` (`judge_fresh`, apart from rule 17's comparison):
   `typing-fresh-hide` and `-show` press the key, Cmd+B TYPING_LEAD later,
   then a fresh key once the slide has landed (`fresh_key`). The hold
   (`typing_camera.hold`, adaptive.rs `frame_hold_diagnostic`) must be on
   as the key goes out, and the frame the key draws must end it, with no
   hold again before the phase ends. Invalid if the slide landed too late
   to type into the hold, Cmd+B never went out, the key went out with
   Cmd+B or before a later row showed the slide and FRESH_QUIET rows had
   settled (`fresh_too_early`; navlive2d200), the hold was not on, or the
   key never reached the camera. `typing_holds` lists, for every typing
   phase, each drawn frame where a hold began or ended, and why. A record
   without these phases (older evidence) is not judged.
"""
import argparse
import json
import math
import os
from pathlib import Path
import select
import struct
import subprocess
import sys
import threading
import time

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import quiet_server as checks

# Device pixels a Main View frame may step back against the motion.
TOLERANCE = 2.
# Device pixels the zoomed-out workspace may drift.
FIXED = 1.5
# The block must move at least this much in Main View, or nothing was tested.
MIN_TRAVEL = 4.
# Share of the travel a frame may move beyond the docks' step model.
INSTANT_MARGIN = .1
# The docks' slide step (DockVisibilityTransition).
STEP_MS = 20.
# Time between a frame's timestamp and its draw, which may vary per frame.
SLACK_MS = 10.
# A held burst may catch up at most this many times the control's largest
# frame-to-frame zoom step (plus TOLERANCE px), as the block's edges show it.
BURST_STEP_RATIO = 1.5
# framing::scroll_zoom for a phased trackpad scroll: pixels to points, then
# exp(dy * 0.08) per event, clamped to e^±1.
TRACKPAD_POINTS = .03
TRACKPAD_ZOOM = .08
# Rule 9: the wheel and the detent (main_detent: WHEEL_ZOOM_STEP,
# WHEEL_ZOOM_TIME, WHEEL_INITIAL_DT, DETENT_ZOOM_BAND and
# DETENT_POSITION_BAND held).
WHEEL_STEP = 1.15
WHEEL_TIME_MS = 50.
WHEEL_FIRST_MS = 1000. / 60
DETENT_ZOOM = .08
DETENT_BAND = .055
# The start must be where the bench steered it, within this share.
SNAP_STEER = .005
# Main View expansion: a quarter of what remains per 20 ms step.
EXPAND_SHARE = .25
# Frame gaps above this, with a hold timeout logged, mean readback stalled the probe.
SLOW_FRAME_MS = 50.
# Row 3 keeps the full magenta block below the fixed title at 0.487x
# after six trackpad steps. Place the cyan block at
# (CENTRE_ROW, CENTRE_COL), near its middle: clear of the docks through the
# centred snap phases (nav-toggle-snap-wheel, -pad, -leave; nav-show-snap-wheel, -pad) and the
# early ones (nav-toggle-pad-early, -wheel-early), which measure it.
CENTRE_ROW, CENTRE_COL = 13, 44


def marker_command(row):
    return (rf"printf '\033[2J\033[{row};1H'; "
            r"for i in 1 2 3 4 5; do printf '\033[48;2;255;0;255m          \033[0m\n'; done; "
            rf"for r in {' '.join(str(CENTRE_ROW + i) for i in range(5))}; do "
            rf"printf '\033[%d;{CENTRE_COL}H\033[48;2;0;255;255m          \033[0m' $r; done; "
            r"printf '\033[20;1H'; sleep 600")


BLOCK = marker_command(3)
# Rule 12 (`edge_profile`): an edge is a step of at least EDGE_KEEP of its
# strength at rest (at least EDGE_MIN, the RGB sum across 2 * EDGE_SPAN px,
# median over the pane's rows), within EDGE_MARGIN px of its start..end. A
# stationary edge's pixels (EDGE_STABLE_PX each side) change at most
# EDGE_STABLE per channel on average from the first frame; one frame covers
# at most EDGE_STEP of a moving edge's travel. Measured on gpworld7,
# gpbistro6 (old: the edge is gone, change 8.5 to 13.7) and gpworld8,
# gpbistro7, gpjump28 (new: held, change at most 0.6; flat worlds step 9 at
# rest without the backdrop, scenery 39 to 82).
EDGE_SPAN = 2
EDGE_MIN = 6.
EDGE_KEEP = .5
EDGE_MARGIN = 6
EDGE_STABLE_PX = 6
EDGE_STABLE = 2.
EDGE_STEP = .8
# The world's colour for rule 12 (backdrop.rs `--bg=`): unlike the panes,
# the docks, the magenta and the cyan blocks.
EDGE_BACKDROP = "#00ff00"
# With the backdrop, a pane's right or bottom edge is a step with the world
# just outside it: at least BACKDROP_SHARE of the EDGE_SPAN px beyond it,
# across the pane's rows (columns), within BACKDROP_DIST (RGB sum) of the
# backdrop. A boundary inside the pane (a TUI's last row, its right rail)
# has the pane beyond it and is never the edge (a rail-main-show frame
# read a TUI's row end at 1541 for the pane's bottom at 1569).
BACKDROP_SHARE = .9
BACKDROP_DIST = 90
# Gestures measured by the cyan block.
CENTRED = ("snap-wheel", "snap-pad", "snap-leave", "early-pad", "early-wheel")
# Rule 10: an early input may end this share off the zoom it sent.
EARLY_ZOOM = .015


def prepare_beta(local, text=BLOCK):
    """Prints the magenta block (`text`) in Beta's only pane."""
    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        panes = client.topology["panes"]
        if len(panes) != 1:
            raise RuntimeError(f"Expected 1 Beta pane, got {len(panes)}")
        pid = panes[0]["id"]
        reply = client.action("rpc", pid, method="pane.send",
                              params=dict(target=f"t{pid}", text=text, enter=True))
        if "error" in reply:
            raise RuntimeError(f"pane.send failed for t{pid}: {reply}")
    finally:
        client.socket.close()
    time.sleep(1.)


# Rule 15 (`--remote-owner`): the Main area another client claims, wider
# than any window, so the app letterboxes it. [x, y, width, height].
REMOTE_AREA = [0, 34, 2400, 640]
# The first four phases: Main View hides and shows, sidebar as a rail and unfolded.
REMOTE_PHASES = 4
# The block from this row down: the pane title keeps one size on screen and
# covers the top rows when zoomed out (gpremote1: 12 device px of row 1 at
# 0.405), so rule 15 can judge the block's top too. Clear above CENTRE_ROW.
REMOTE_BLOCK_ROW = 5
# `stty -echo`: the remote claims' key presses reach the PTY and show nothing.
REMOTE_BLOCK = "stty -echo; " + marker_command(REMOTE_BLOCK_ROW)
# The bench writes this file when the accepted claim's phase settles: the
# owner client then stops reporting activity (dock_toggle.rs REMOTE_QUIET_FILE).
REMOTE_QUIET_FILE = "remote-quiet"
# The typing effect group, off for the remote run (dock_toggle.rs
# TYPING_FX); rule 16 checks the app reports none on and no saddle bend.
# `effects.disabled` also eases each gate weight to 0 (effects.rs
# sync_effect_context: `gate.advance(.., allowed)`), ripple and lighting too.
REMOTE_TYPING_FX = ["camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof",
                    "sheet.curvature", "sheet.ripple", "sheet.splash", "lighting", "pane_zoom"]
# Drawn frames that repeat the one before them before each remote input
# (dock_toggle.rs REMOTE_STILL), within REMOTE_STILL_PX device px.
REMOTE_STILL = 2
REMOTE_STILL_PX = .25
# Seconds between the owner's `main_view` activity reports.
REMOTE_BEAT = .5
# Device px the block may sit off where the frame's projection places it.
REMOTE_PLACE_PX = 2.5
# A rest's projection against Main View's fit: relative scale, logical px.
REMOTE_FIT_SCALE = .005
REMOTE_FIT_PX = 1.


def same_area(a, b):
    return a is not None and b is not None and len(a) == len(b) and all(abs(x - y) <= .5 for x, y in zip(a, b))


class RemoteOwner:
    """Rule 15's other private client: claims Beta's Main area before the
    app starts and keeps it, as a person active on another device does. Its
    thread is the only reader once claimed, and logs each change of its role,
    the area and the pane's grid."""

    def __init__(self, local, area, folder):
        self.area = area
        self.quiet_file = folder / REMOTE_QUIET_FILE
        self.quiet_at = None
        self.log = []
        self.closed = None
        self.stop = threading.Event()
        self.client = checks.PrivateClient(local, "Beta", timeout=30)
        try:
            topology = self.client.topology
            if len(topology["tabs"]) != 1 or len(topology["panes"]) != 1:
                raise checks.Invalid(f"remote owner: expected 1 Beta tab and pane, got {len(topology['tabs'])} "
                                     f"and {len(topology['panes'])}")
            self.tab = topology["tabs"][0]["id"]
            self.focus = f"t{topology['panes'][0]['id']}"
            reply = self.client.action("main_view", tab=self.tab, pane=self.focus, active=True)
            if reply.get("type") != "ack":
                raise checks.Invalid(f"remote owner: main_view: {reply}")
            state = self.client.action("workspace_get")["workspace_state"]
            edit = {"op": "tab", "tab": self.tab, "layout": state["layout"]["tabs"][str(self.tab)],
                    "settings": {"area": area}}
            reply = self.client.action("workspace_edit", expected_revision=state["revision"], edit=edit, claim=True)
            claimed = reply.get("workspace_state", {}).get("tabs", {}).get(str(self.tab), {}).get("area")
            if reply.get("type") != "ack" or not same_area(claimed, area):
                raise checks.Invalid(f"remote owner: the claim of {area} was not accepted: {reply}")
            self.note(self.client.until(lambda m: m.get("type") == "topology" and self.role(m) == "self"
                                        and same_area(self.area_of(m), area)))
        except BaseException:
            self.client.socket.close()
            raise
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()

    def role(self, topology):
        return next((t.get("size_owner") for t in topology.get("tabs", []) if t.get("id") == self.tab), None)

    def area_of(self, topology):
        return (topology.get("workspace_state") or {}).get("tabs", {}).get(str(self.tab), {}).get("area")

    def note(self, topology):
        pane = next(iter(topology.get("panes", [])), {})
        entry = dict(role=self.role(topology), area=self.area_of(topology),
                     grid=[pane.get("columns"), pane.get("rows")])
        if not self.log or any(self.log[-1][key] != value for key, value in entry.items()):
            self.log.append(dict(entry, wall=time.time()))

    def serve(self):
        client, beat = self.client, 0.
        try:
            while not self.stop.is_set():
                if self.quiet_at is None and self.quiet_file.exists():
                    self.quiet_at = time.time()
                if self.quiet_at is None and time.monotonic() >= beat:
                    client.sequence += 1
                    client.send(dict(type="main_view", session=-1, request=client.sequence, tab=self.tab,
                                     pane=self.focus, active=True))
                    beat = time.monotonic() + REMOTE_BEAT
                if not select.select([client.socket], [], [], .1)[0]:
                    continue
                kind, size = struct.unpack("<BI", client.read_exact(5))
                data = client.read_exact(size)
                if kind != 1:
                    continue
                message = json.loads(data)
                client.track(message)
                if message.get("type") in ("topology", "pane_update"):
                    self.note(client.topology)
                elif message.get("type") == "error":
                    self.log.append(dict(error=message, wall=time.time()))
        except (OSError, EOFError, ValueError) as error:
            self.closed = f"{type(error).__name__}: {error}"

    def close(self):
        """What the client saw, once stopped: `closed` names an early end."""
        self.stop.set()
        self.thread.join(timeout=5)
        self.client.socket.close()
        return dict(area=self.area, tab=self.tab, focus=self.focus, log=self.log, closed=self.closed,
                    stopped=not self.thread.is_alive(), quiet_at=self.quiet_at)


# The app stops itself after 25 s without progress or 225 s in all
# (terminal_bench/workspace/dock_toggle.rs) and saves why; this cap is for
# an app that cannot. `--typing` waits on the camera's clock, so slow frames
# stretch it: the app stops by TYPING_RUN_LIMIT, 641 s (frames up to 4
# camera steps).
RUN_CAP = 240
TYPING_RUN_CAP = 660


def prepare_linked_typing(local, *, tiled, ownership=False):
    """Connect two echo-free terminals. Free placement leaves room to measure wire ink."""
    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        first, = client.topology["panes"]
        if ownership:
            reply = client.action("rpc", first["id"], method="terminal.run", params={"outlive_parent": True})
            if "error" in reply:
                raise RuntimeError(reply)
        elif "created" not in client.action("create", first["id"], kind="pane"):
            raise RuntimeError("Could not create the second typing pane")
    finally:
        client.socket.close()

    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        left, right = sorted(p["id"] for p in client.topology["panes"])
        state = client.topology["workspace_state"]
        tab = first["tab"]
        layout = state["layout"]["tabs"][str(tab)]
        if tiled:
            if not layout["enabled"]:
                raise RuntimeError("Expected tiled Main View for the typing test")
        else:
            layout.update(enabled=False, physics=False)
            for window in layout["windows"]:
                parent = window["key"] == f"t{left}"
                window["rect"] = [64 if parent else 547, 20 if ownership and not parent else 65, 298, 398]
            edit = dict(op="tab", tab=tab, layout=layout, settings=dict(area=checks.AREA))
            reply = client.action("workspace_edit", left, expected_revision=state["revision"], edit=edit)
            if "error" in reply:
                raise RuntimeError(reply)

        def rpc(pid, method, params):
            reply = client.action("rpc", pid, method=method, params=params)
            if "error" in reply:
                raise RuntimeError(reply)
            return reply.get("result")

        for pid in (left, right):
            rpc(pid, "agent.event", dict(provider="codex", event="SessionStart", session_id=f"bench-t{pid}"))
            rpc(pid, "pane.send", dict(target=f"t{pid}", text=REMOTE_BLOCK, enter=True))
        if ownership:
            if not any(p["id"] == right and p.get("spawned_by") == left for p in client.topology["panes"]):
                raise RuntimeError("Missing spawned child")
        else:
            rpc(left, "graph.connect", {"from": f"t{left}", "to": f"t{right}", "from_port": "turn_completed", "to_port": "in"})
        if len(rpc(left, "graph.list", {})["edges"]) != int(not ownership):
            raise RuntimeError("Unexpected typing graph connections")
    finally:
        client.socket.close()
    time.sleep(1.)


def linked_ink(image, panes, *, ownership=False):
    """Measure the far cyan block and wire separately against the green backdrop."""
    (left, _, width, _), (x, y, w, h) = sorted(panes.values())
    gap = x - left - width
    if min(gap, w, h) < 16 or x + .88 * w > image.width or y + .83 * h > image.height:
        raise ValueError("Missing pane or wire sampling area")

    def channels(box):
        return np.asarray(image.crop(tuple(map(round, box))).convert("RGB"), dtype=np.int16).transpose(2, 0, 1)

    r, g, b = channels((x + .70*w, y + .72*h, x + .88*w, y + .83*h))
    cyan = (g > 155) & (b > 155) & (r < 100)
    if ownership:
        # Sample through the last stretch before the elevated child's border.
        r, g, b = channels((x - .95*gap, y, x - .02*gap, y + h))
        wire = (b > 160) & (b > g + 20) & (g > r + 15)
    else:
        r, g, b = channels((x - .75*gap, y + .35*h, x - .25*gap, y + .65*h))
        # Turn completed is light green. Exclude its dark outline and cyan pane ink.
        wire = (g > 150) & (g > b + 35) & (r > 60) & (b > 100)
    return float(cyan.mean()), float(wire.any(axis=0).mean())


def judge_linked_typing(folder, record, *, ownership=False):
    rows = [f for f in record["frames"] if f["phase"] == "typing-control-hide-1"]
    if not rows:
        return "missing linked typing frames", []
    evidence = []
    for row in rows:
        try:
            with Image.open(folder / row["image"]) as image:
                cyan, wire = linked_ink(image, row["panes"], ownership=ownership)
        except (KeyError, OSError, ValueError) as error:
            return f"linked frame {row['frame']}: {error}", evidence
        evidence.append(dict(frame=row["frame"], cyan=cyan, wire=wire))
        if min(cyan, wire) < .90:
            return f"linked typing lost ink: {evidence[-1]}", evidence
    return None, evidence


def run(binary, folder, world, backdrop=EDGE_BACKDROP, tui=None, remote=False, typing=False,
        typing_step=False, typing_nav=False, fit_pan=False, panel_open=False, *, scenery=None, linked=False, tiled=False, ownership=False):
    """`tui`: None for the normal run, else {"split": bool, "delay_ms": int, "silent": bool}
    for the opt-in TUI fixture (tests/gpui/dock_toggle_tui.py, rule 13).
    `remote`: another client owns Beta's Main area (rule 15).
    `typing`: the typing camera across Cmd+B (rule 17); `typing_step`: every
    typing frame one fixed camera step (TYPING_STEP_MS); `typing_nav`: each
    typing phase starts zoomed out of Main View. `fit_pan` (with `remote`):
    rule 18's interrupted Fit to Main View alone. `panel_open`: rule 19's
    Agents opened into the hidden docks alone."""
    folder.mkdir(parents=True, exist_ok=False)
    launch = dict(world=world, backdrop=backdrop)
    env = checks.isolated_env(folder)
    # The isolated client.toml ends in [terminal].
    with (folder / "config/graffitty/client.toml").open("a") as config:
        if scenery is None:
            config.write('cursor_blink="off"\n')
        else:
            # world_typing_probe uses the first fixed-step control for pixel checks.
            config.write(scenery)
            env["GRAFFITTY_TEST_WORLD_TYPING"] = "1"
            env["GRAFFITTY_TEST_TYPING_PIXELS"] = "1"
        if remote:
            config.write(f"[effects]\ndisabled = {json.dumps(REMOTE_TYPING_FX)}\n")
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        panes = 1
        # Claimed before the block prints, so the claim's reflow cannot move it.
        owner = RemoteOwner(local, REMOTE_AREA, folder) if remote else None
        if owner:
            launch["remote"] = dict(area=REMOTE_AREA, tab=owner.tab, focus=owner.focus, typing_fx_off=REMOTE_TYPING_FX)
            env.update(GRAFFITTY_TEST_DOCK_TOGGLE_REMOTE_OWNER="1")
        if fit_pan:
            launch["fit_pan"] = dict(pan=REMOTE_PAN, watch_frames=FIT_WATCH_FRAMES)
            env.update(GRAFFITTY_TEST_DOCK_TOGGLE_FIT_PAN="1")
        if panel_open:
            launch["panel_open"] = dict(panel="agents")
            env.update(GRAFFITTY_TEST_DOCK_TOGGLE_PANEL_OPEN="1")
        if typing:
            launch["typing"] = dict(lead_ms=TYPING_LEAD_MS, fixed_step_ms=TYPING_STEP_MS if typing_step else None,
                                    navigated=typing_nav)
            env.update(GRAFFITTY_TEST_DOCK_TOGGLE_TYPING="1")
            if typing_step:
                env.update(GRAFFITTY_TEST_DOCK_TOGGLE_TYPING_STEP="1")
            if typing_nav:
                env.update(GRAFFITTY_TEST_DOCK_TOGGLE_TYPING_NAV="1")
        if linked or tiled or ownership:
            prepare_linked_typing(local, tiled=tiled, ownership=ownership)
            panes = 2
            if linked or ownership:
                launch["ownership" if ownership else "linked"] = True
                env["GRAFFITTY_TEST_TYPING_PIXELS"] = "1"
            else:
                launch["tiled"] = True
        elif tui is None:
            # The typing run's key must not print: echo off, as the remote run's.
            prepare_beta(local, REMOTE_BLOCK if owner or typing else BLOCK)
        else:
            import dock_toggle_tui
            ids = dock_toggle_tui.prepare(local, folder, tui["split"], tui["delay_ms"], tui["silent"])
            panes = len(ids)
            launch["tui"] = dict(tui, panes=[f"t{pid}" for pid in ids],
                                 silent_panes=[f"t{pid}" for pid in ids[1:]] if tui["silent"] else [])
            env.update(GRAFFITTY_TEST_DOCK_TOGGLE_PHASES=str(dock_toggle_tui.PHASES))
        (folder / "launch.json").write_text(json.dumps(launch) + "\n")
        env.update(GRAFFITTY_TEST_DOCK_TOGGLE="1", GRAFFITTY_TEST_PANES=str(panes), GRAFFITTY_TEST_GRID_DIR=str(folder))
        try:
            with (folder / "app.log").open("w") as log:
                subprocess.run([binary, "--workspace=Beta", f"--plugin={world}", "--bench-workspace",
                                *([f"--bg={backdrop}"] if backdrop else []),
                                f"--session-connection={private.descriptor}"],
                               env=env, timeout=TYPING_RUN_CAP if typing else RUN_CAP, stdout=log, stderr=subprocess.STDOUT, check=False)
        finally:
            if owner:
                (folder / "remote.json").write_text(json.dumps(owner.close(), indent=2) + "\n")


# The block is a solid rectangle: magenta pixels fill at least this share of
# its box. A world's scenery may hold magenta specks of its own (Bistro: 86 px
# in an 11 x 10 box), apart from the block.
MARKER_FILL = .9
MARKER_PIXELS = 50


def block(folder, image, cyan=False):
    """The magenta (or cyan) block's [left, top, width, height] in device
    pixels, or None."""
    with Image.open(folder / image) as shot:
        pixels = np.asarray(shot.convert("RGB")).astype(np.int16)
    return marker_box(pixels, cyan)


def marker_box(pixels, cyan=False):
    """The block's box in an RGB image. When the magenta (or cyan) pixels do
    not fill their box (scenery specks apart from the block), the box of the
    largest solid separated piece; with none solid, every such pixel's box."""
    if cyan:
        mask = (pixels[..., 0] < 70) & (pixels[..., 1] > 200) & (pixels[..., 2] > 200)
    else:
        mask = (pixels[..., 0] > 200) & (pixels[..., 1] < 70) & (pixels[..., 2] > 200)
    count = int(mask.sum())
    if count < MARKER_PIXELS:
        return None
    ys, xs = np.nonzero(mask)
    naive = [float(xs.min()), float(ys.min()), float(xs.max() - xs.min() + 1), float(ys.max() - ys.min() + 1)]
    if count >= MARKER_FILL * naive[2] * naive[3]:
        return naive
    solid = [piece for piece in marker_pieces(mask)
             if piece[4] >= MARKER_PIXELS and piece[4] >= MARKER_FILL * piece[2] * piece[3]]
    if not solid:
        return naive
    return [float(v) for v in max(solid, key=lambda piece: piece[4])[:4]]


def marker_pieces(mask, top=0, left=0):
    """[left, top, width, height, pixels] of each piece of `mask` that empty
    rows or columns separate from the rest (recursive XY cut)."""
    def runs(flags):
        edges = np.flatnonzero(np.diff(np.concatenate(([0], flags.astype(np.int8), [0]))))
        return list(zip(edges[::2], edges[1::2]))
    rows, columns = runs(mask.any(axis=1)), runs(mask.any(axis=0))
    if len(rows) > 1:
        return [piece for a, b in rows for piece in marker_pieces(mask[a:b], top + a, left)]
    if len(columns) > 1:
        return [piece for a, b in columns for piece in marker_pieces(mask[:, a:b], top, left + a)]
    if not rows:
        return []
    (r0, r1), (c0, c1) = rows[0], columns[0]
    return [[left + c0, top + r0, c1 - c0, r1 - r0, int(mask[r0:r1, c0:c1].sum())]]


def edge_profile(pixels, axis, lo, hi, band):
    """(boundaries, strengths): for each boundary b in lo..hi between
    columns (axis 0) or rows (axis 1) b - 1 and b, the median over `band`
    (rows, or columns) of the RGB step from b - EDGE_SPAN to b + EDGE_SPAN - 1.
    A pane's edge steps the same way in every row; scenery and glass don't."""
    strip = pixels[band[0]:band[1]] if axis == 0 else pixels[:, band[0]:band[1]].transpose(1, 0, 2)
    bounds = np.arange(max(lo, EDGE_SPAN), min(hi, strip.shape[1] - EDGE_SPAN) + 1)
    if not len(bounds) or not strip.shape[0]:
        return bounds, np.zeros(0)
    steps = np.abs(strip[:, bounds + EDGE_SPAN - 1] - strip[:, bounds - EDGE_SPAN]).sum(axis=2)
    return bounds, np.median(steps, axis=0)


def backdrop_rgb(colour):
    """`#rrggbb` as an RGB array, or None."""
    if not colour or not colour.startswith("#") or len(colour) != 7:
        return None
    return np.array([int(colour[i:i + 2], 16) for i in (1, 3, 5)], np.int16)


def outside_share(image, axis, boundary, band, backdrop):
    """Share of the EDGE_SPAN px just past `boundary` (right of it, axis 0;
    below it, axis 1), across `band`, that show `backdrop`."""
    strip = image[band[0]:band[1], boundary:boundary + EDGE_SPAN] if axis == 0 \
        else image[boundary:boundary + EDGE_SPAN, band[0]:band[1]]
    if not strip.size:
        return 0.
    return float((np.abs(strip - backdrop).sum(axis=2) <= BACKDROP_DIST).mean())


def judge_edges(images, rests, hints, inside=True, sliding=None, backdrop=None):
    """Rule 12 for one phase. `images` are its RGB arrays in order, `rests`
    the recorded pane rects of its first and last frame, `hints` the rect
    each image shows as recorded (the next row's: rows are read before their
    draw). Returns (problem, metrics); problem None when it passes or cannot
    be measured. `inside` False leaves the pane's side of a stationary edge
    out of the stability check (the TUI fixture's rails sit there).
    `sliding` marks the images drawn while the docks slide: stability is
    judged there; later changes (a world that animates, gpbistro7 at
    750 ms) are reported as `settled_change`. `backdrop` (RGB): only a step
    with the world just outside it can be the pane's edge (BACKDROP_SHARE);
    the hint then picks among those."""
    sliding = sliding or [True] * len(images)
    first, last = rests
    top, bottom = max(first[1], last[1]), min(first[1] + first[3], last[1] + last[3])
    left, right = max(first[0], last[0]), min(first[0] + first[2], last[0] + last[2])
    if bottom <= top or right <= left:
        return None, dict(edges="not measured: the rest rects do not overlap")
    bands = [(int(top + (bottom - top) * .1), int(bottom - (bottom - top) * .1)),
             (int(left + (right - left) * .1), int(right - (right - left) * .1))]
    metrics = dict(edges="measured")
    for axis, label in ((0, "right"), (1, "bottom")):
        edge = lambda rect: rect[axis] + rect[axis + 2]
        start, end = round(edge(first)), round(edge(last))
        lo, high = min(start, end) - EDGE_MARGIN, max(start, end) + EDGE_MARGIN
        rest = []
        for index, at in ((0, start), (-1, end)):
            _, strengths = edge_profile(images[index], axis, at - 2, at + 2, bands[axis])
            rest.append(float(strengths.max()) if len(strengths) else 0.)
        if min(rest) < EDGE_MIN:
            return None, dict(edges=f"not measured: the {label} edge steps {min(rest):.0f} at rest")
        floor = EDGE_KEEP * min(rest)
        found = []
        for image, hint in zip(images, hints):
            bounds, strengths = edge_profile(image, axis, lo, high, bands[axis])
            peaks = (strengths >= floor) & (strengths >= np.roll(strengths, 1)) & (strengths >= np.roll(strengths, -1))
            candidates = bounds[peaks]
            if backdrop is not None:
                candidates = np.array([b for b in candidates
                                       if outside_share(image, axis, int(b), bands[axis], backdrop) >= BACKDROP_SHARE],
                                      dtype=int)
            found.append(int(candidates[np.argmin(np.abs(candidates - edge(hint)))]) if len(candidates) else None)
        metrics[label] = found
        for index, at in ((0, start), (len(found) - 1, end)):
            if found[index] is None or abs(found[index] - at) > TOLERANCE:
                return None, dict(edges=f"not measured: frame {index} shows the {label} edge at {found[index]}, "
                                        f"recorded {at}")
        if start == end:
            # Stationary: the pixels across it stay as at rest.
            across = slice(start - (EDGE_STABLE_PX if inside else 0), start + EDGE_STABLE_PX)
            pick = (lambda im: im[bands[0][0]:bands[0][1], across]) if axis == 0 else \
                (lambda im: im[across, bands[1][0]:bands[1][1]])
            changes = [float(np.abs(pick(image) - pick(images[0])).mean()) for image in images]
            metrics[f"{label}_change"] = [round(c, 2) for c in changes]
            metrics[f"{label}_settled_change"] = round(max((c for c, s in zip(changes, sliding) if not s), default=0.), 2)
            moved = next((i for i, (c, s) in enumerate(zip(changes, sliding)) if s and c > EDGE_STABLE), None)
            if moved is not None:
                return dict(frame=moved, reason=f"{label} edge pixels changed {changes[moved]:.1f} at the "
                                                f"stationary edge {start}", box=None), metrics
        toward = 1 if end >= start else -1
        travel = abs(end - start)
        for index in range(1, len(found)):
            now, before = found[index], found[index - 1]
            if now is None:
                return dict(frame=index, reason=f"{label} edge gone from {start} -> {end} (strength under "
                                                f"{floor:.0f})", box=None), metrics
            if before is None:
                continue
            if (now - before) * toward < -TOLERANCE:
                return dict(frame=index, reason=f"{label} edge {now} heading away from {end} (previous {before})",
                            box=None), metrics
            if travel >= MIN_TRAVEL and abs(now - before) > EDGE_STEP * travel + TOLERANCE:
                return dict(frame=index, reason=f"{label} edge stepped {now - before:+d} of {end - start:+d} px "
                                                f"in one frame", box=None), metrics
    return None, metrics


def check_edge_jump():
    """Regression for rule 12 on synthetic frames: gpworld7's main-show
    right edges (2546, 1930, 2049, 2221, 2399, 2522, 2546) fail; the same
    slide with the right edge held passes, on a flat fill and on noisy
    "glass"; a band that appears in one frame fails; an overshoot past the
    window fails; a pane the colour of its world is not measured.

        uv run --with 'Pillow>=12,<13' --with 'numpy>=2' --with websocket-client \\
          python -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_edge_jump()'
    """
    background, sidebar, fill = (59, 42, 31), (34, 33, 35), (41, 43, 49)
    noise = np.random.default_rng(7).integers(-12, 13, (1602, 2562, 1)).astype(np.int16)

    def frame(left, right, bottom, dock, glass=False, world=background):
        pixels = np.zeros((1602, 2562, 3), np.int16)
        pixels[:] = world
        pixels[100:bottom, left:right] = fill
        if glass:
            pixels += noise
        pixels[100:110, left + 30:left + 200] = (230, 230, 230)
        pixels[:, :dock] = sidebar
        return pixels

    lefts = [16, 16, 136, 308, 485, 608, 632]
    docks = [0, 0, 120, 292, 469, 592, 616]
    rect = lambda left, right, bottom: [float(left), 100., float(right - left), float(bottom - 100)]

    def run(rights, bottoms, glass=False, world=background):
        images = [frame(l, r, b, d, glass, world) for l, r, b, d in zip(lefts, rights, bottoms, docks)]
        hints = [rect(lefts[-1] if i else lefts[0], 2546, b) for i, b in enumerate(bottoms)]
        return judge_edges(images, [rect(lefts[0], rights[0], bottoms[0]), rect(lefts[-1], rights[-1], bottoms[-1])],
                           hints)

    glide = [1586, 1586, 1576, 1556, 1536, 1520, 1514]
    cases = [
        ("gpworld7 right edge", [2546, 1930, 2049, 2221, 2399, 2522, 2546], glide, False, "right"),
        ("right edge held", [2546] * 7, glide, False, None),
        ("right edge held on glass", [2546] * 7, glide, True, None),
        ("gpbistro6 right edge on glass", [2546, 1930, 2049, 2221, 2399, 2522, 2546], glide, True, "right"),
        ("band in one frame", [2546] * 7, [1586, 1514, 1514, 1514, 1514, 1514, 1514], False, "bottom"),
        ("overshoot past the window", [2546, 2562, 2562, 2562, 2562, 2562, 2546], glide, False, "right"),
    ]
    for name, rights, bottoms, glass, failing in cases:
        problem, metrics = run(rights, bottoms, glass)
        assert metrics.get("edges") == "measured", f"{name}: {metrics}"
        found = problem and problem["reason"].split()[0]
        assert found == failing, f"{name}: {problem}, expected {failing}"
    problem, metrics = run([2546] * 7, glide, world=fill)
    assert problem is None and metrics["edges"].startswith("not measured"), metrics
    tui = check_edge_backdrop()
    print(f"PASS edges: {len(cases) + 1 + tui} cases")


def check_edge_backdrop():
    """Rule 12 with the backdrop and a TUI (a rail-main-show run): the
    app's last row ends inside the pane, near where a late hint expects the
    edge. The world-outside rule reads the pane's edge, not that boundary;
    a pane edge that heads away still fails, an inner boundary beside the
    hint notwithstanding. Returns the cases run."""
    green, fill, paint = (0, 255, 0), (41, 43, 49), (200, 60, 60)
    backdrop = np.array(green, np.int16)

    def frame(bottom, row_end):
        pixels = np.zeros((1602, 2562, 3), np.int16)
        pixels[:] = green
        pixels[100:bottom, 16:2546] = fill
        # The TUI's full-width last row, ending inside the pane (row_end <
        # bottom): held content keeps the old one while the pane shrinks.
        pixels[row_end - 30:row_end, 40:2520] = paint
        return pixels

    rect = lambda bottom: [16., 100., 2530., float(bottom - 100)]

    def run(bottoms, row_ends, hints, with_backdrop=True):
        images = [frame(b, r) for b, r in zip(bottoms, row_ends)]
        return judge_edges(images, [rect(bottoms[0]), rect(bottoms[-1])], [rect(h) for h in hints],
                           inside=False, backdrop=backdrop if with_backdrop else None)

    # As recorded: the pane's bottom 1586 -> 1569 -> 1546 -> 1534 -> 1514, the
    # held row at 1561 then 1541, and each hint one row late.
    bottoms = [1586, 1586, 1585, 1585, 1569, 1546, 1534, 1516, 1514, 1514]
    row_ends = [1561, 1561, 1561, 1561, 1561, 1541, 1541, 1491, 1489, 1489]
    late = [1586, 1586, 1585, 1585, 1549, 1534, 1516, 1514, 1514, 1514]
    cases = [
        ("TUI row by a late hint, backdrop", bottoms, row_ends, late, True, None),
        # Without the backdrop rule the same frames read the row: a false jump.
        ("TUI row by a late hint, no backdrop rule", bottoms, row_ends, late, False, "bottom"),
        # A real jump: the pane's edge heads back down, the row beside the hint.
        ("real jump beside the TUI row", [1586, 1586, 1585, 1569, 1580, 1546, 1534, 1516, 1514, 1514],
         [1561, 1561, 1561, 1561, 1561, 1541, 1541, 1491, 1489, 1489], late, True, "bottom"),
        # A real jump in one frame across most of the travel.
        ("one-frame landing", [1586, 1586, 1514, 1514, 1514, 1514, 1514, 1514, 1514, 1514],
         [1561, 1561, 1489, 1489, 1489, 1489, 1489, 1489, 1489, 1489], [1586, 1586, 1514] + [1514] * 7, True, "bottom"),
    ]
    for name, bottoms, row_ends, hints, with_backdrop, failing in cases:
        problem, metrics = run(bottoms, row_ends, hints, with_backdrop)
        assert metrics.get("edges") == "measured", f"{name}: {metrics}"
        found = problem and problem["reason"].split()[0]
        assert found == failing, f"{name}: {problem}, expected {failing}; bottoms {metrics.get('bottom')}"
    return len(cases)


def check_marker_noise():
    """Regression: scenery magenta apart from the block (Bistro's speck) does
    not stretch the block's box. Synthetic images only.

        uv run --with 'Pillow>=12,<13' --with 'numpy>=2' --with websocket-client \\
          python -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_marker_noise()'
    """
    def image(*rects):
        pixels = np.zeros((1602, 2562, 3), np.int16)
        for x, y, w, h in rects:
            pixels[y:y + h, x:x + w] = (255, 0, 255)
        return pixels

    def with_speck(pixels):
        # Bistro's speck: 86 magenta px in an 11 x 10 box at (2319, 616).
        pixels[616:626, 2319:2330] = (255, 0, 255)
        pixels[616:620, 2319:2324] = 0
        pixels[616:617, 2324:2328] = 0
        return pixels
    assert int((with_speck(image())[..., 0] > 200).sum()) == 86
    cases = [
        ("clean block (fast path)", image((40, 176, 200, 220)), [40., 176., 200., 220.]),
        ("Main View block beside the speck", with_speck(image((40, 176, 200, 220))), [40., 176., 200., 220.]),
        ("overview block beside the speck", with_speck(image((906, 440, 120, 118))), [906., 440., 120., 118.]),
        ("block clipped by the image border", image((0, 176, 37, 220)), [0., 176., 37., 220.]),
        # With no block on screen the speck still reads as the block, as before.
        ("the speck alone", with_speck(image()), [2319., 616., 11., 10.]),
        ("too few pixels", image((2319, 616, 5, 5)), None),
    ]
    for name, pixels, expected in cases:
        found = marker_box(pixels)
        assert found == expected, f"{name}: {found}, expected {expected}"
    print(f"PASS marker: {len(cases)} cases")


def state(frame):
    keys = ("frame", "ms", "presses", "hidden", "frames_main", "slide", "holding", "freeze",
            "layout_pending", "fit_motion", "projection", "pane")
    return {key: frame.get(key) for key in keys}


def slide_steps(distance, hiding):
    """Logical px the docks move in each 20 ms step: hiding moves 1, 2, 4...;
    showing covers a quarter of what remains, then the last 3 px at once."""
    steps, left, size = [], distance, 1.
    while left > 1e-3:
        step = min(size, left) if hiding else (left if left <= 3 else max(1., math.floor(left / 4)))
        steps.append(step)
        left -= step
        size *= 2
    return steps


def step_bound(distance, hiding, gap_ms):
    """Largest share of the travel the docks can cover in `gap_ms` (plus
    SLACK_MS): positions are interpolated within each 20 ms step."""
    steps = slide_steps(distance, hiding)
    marks = [0.]
    for step in steps:
        marks.append(marks[-1] + step)

    def position(ms):
        t = min(max(ms / STEP_MS, 0.), len(steps))
        whole = min(int(t), len(steps) - 1)
        return marks[whole] + steps[whole] * (t - whole)

    window = max(gap_ms, 0.) + SLACK_MS
    span = int(len(steps) * STEP_MS)
    return max(position(t + window) - position(t) for t in range(-int(window), span + 1)) / distance


def jump(index, reason, box, frame):
    return dict(frame=index, reason=reason, box=box, state=state(frame))


def judge_instant(frames, boxes, hiding, end=None, insets=None):
    """A frame that moves further than the slide could since the last one.
    `end` is where the motion heads (the last box by default); `insets` the
    docks' shown insets that slide (the first frame's by default)."""
    moving = [v for v in (insets or frames[0].get("shown_insets") or []) if v > 0]
    if not moving:
        return None
    # The shortest side moving has the largest per-step share: the lenient bound.
    distance = min(moving)
    start, end = boxes[0], end or boxes[-1]
    for index in range(1, len(frames)):
        before, box = boxes[index - 1], boxes[index]
        # The slide's clock starts when the hold releases (its first step is
        # 1 px), so the time since the last observation bounds every step.
        gap = (frames[index]["ms"] or 0.) - (frames[index - 1]["ms"] or 0.)
        allowed = step_bound(distance, hiding, gap) + INSTANT_MARGIN
        for axis, label in ((0, "left"), (1, "top"), (2, "width"), (3, "height")):
            if axis >= len(box) or axis >= len(start) or axis >= len(end):
                continue
            travel, step = end[axis] - start[axis], box[axis] - before[axis]
            if abs(travel) >= 4 * TOLERANCE and abs(step) > 2 * TOLERANCE and abs(step) / abs(travel) > allowed:
                return jump(index, f"{label} moved {abs(step) / abs(travel):.0%} of its travel in {gap:.0f} ms "
                                   f"(the docks allow {allowed:.0%})", box, frames[index])
    return None


# Shared workspace-core::motion (`DockSlide` + `SlideClock`) constants.
SLIDE_STEP_MS = 20.0
SLIDE_MAX_FRAME_MS = 40.0
SLIDE_MAX_LAG_MS = 120.0
SLIDE_PACE_MIN_FRAMES = 4
SLIDE_PACE_FRAMES = 5
SLIDE_PACE_FLOOR_MS = 1000.0 / 60.0
SLIDE_PACE_EARLY = 0.9
SLIDE_PACE_FASTEST_MS = 1000.0 / 240.0
CURVE_TOLERANCE = 1.0
SETTLE_TOLERANCE = 1.0
AREA_TOLERANCE = 1.0
LAYOUT_TOLERANCE = 0.5


def slide_keyframes(start, target):
    """Expected reservations for a toggle or fold, including both endpoints."""
    frames = [list(start)]
    hiding = sum(target) < sum(start)
    outward = 1
    while frames[-1] != list(target):
        edges = []
        for a, b in zip(frames[-1], target):
            distance = abs(b - a)
            if not math.isfinite(distance):
                return [list(target)]
            step = outward if hiding else (distance if distance <= 3 else max(1, distance // 4))
            edges.append(b if distance <= step else a + math.copysign(step, b - a))
        if edges == frames[-1]:
            return [list(target)]
        frames.append(edges)
        outward *= 2
    return frames


def slide_edges(path, clock_ms):
    i, fraction = divmod(max(0., clock_ms), SLIDE_STEP_MS)
    i = int(i)
    if i >= len(path) - 1:
        return path[-1]
    return [a + (b - a) * fraction / SLIDE_STEP_MS for a, b in zip(path[i], path[i + 1])]


def slide_clock_ms(walls):
    """Exact mirror of `workspace-core::motion::SlideClock` over wall times (ms).
    Includes the adaptive 2x median-of-5 cap after 4 frames so 120/240 Hz
    hitches stay bounded instead of jumping a fixed 40 ms."""
    clocks = []
    start = None
    last = 0.0
    dropped = 0.0
    recent = []
    for wall in walls:
        if not math.isfinite(wall):
            clocks.append(0.0 if start is None else last - start - dropped)
            continue
        if start is None:
            start = last = wall
            clocks.append(0.0)
            continue
        frame = wall - last
        if frame > 0.0:
            if len(recent) < SLIDE_PACE_MIN_FRAMES:
                cap = SLIDE_MAX_FRAME_MS
            else:
                ordered = sorted(recent)
                n = len(ordered)
                median = ordered[n // 2] if n % 2 == 1 else (ordered[n // 2 - 1] + ordered[n // 2]) * 0.5
                floor = min(2.0 * max(median, SLIDE_PACE_FASTEST_MS) / SLIDE_PACE_EARLY, SLIDE_PACE_FLOOR_MS)
                cap = min(max(2.0 * median, floor), SLIDE_MAX_FRAME_MS)
            last = wall
            dropped = min(dropped + max(frame - cap, 0.0), SLIDE_MAX_LAG_MS)
            recent.append(frame)
            if len(recent) > SLIDE_PACE_FRAMES:
                recent.pop(0)
        clocks.append(last - start - dropped)
    return clocks


def slide_clock_error(walls, clocks, tolerance_ms=1.0):
    """Worst excess (ms, frame) where `clocks` leads `walls` or lags past
    `SLIDE_MAX_LAG_MS + SLIDE_MAX_FRAME_MS`."""
    worst = (0.0, -1)
    for index, (wall, clock) in enumerate(zip(walls, clocks)):
        if wall is None or clock is None or wall < 0.0 or clock < 0.0:
            continue
        ahead = clock - wall - tolerance_ms
        behind = wall - clock - SLIDE_MAX_LAG_MS - SLIDE_MAX_FRAME_MS - tolerance_ms
        excess = max(ahead, behind)
        if excess > worst[0]:
            worst = (excess, index)
    return worst


def judge_slide_curve(frames, boxes, start_insets=None, target_insets=None):
    """Analytic `DockSlide` + `SlideClock` check for a straight Main View Cmd+B
    slide: verifies keyframe curve residual (<= 1 logical px), clock bounds,
    vertical/horizontal block scale invariance, post-slide settle drift, single
    server_area reflow, and optional frame-by-frame shown_area sync."""
    if len(frames) < 2 or len(boxes) != len(frames):
        return None
    device = float(frames[0].get("device") or 1.0)
    shown = frames[0].get("shown_insets") or frames[-1].get("shown_insets") or [0., 0., 0., 0.]
    hiding = bool(frames[-1].get("hidden"))
    if start_insets is None:
        start_insets = frames[0].get("slide_from") or (shown if hiding else [0., 0., 0., 0.])
    if target_insets is None:
        target_insets = frames[0].get("slide_to") or ([0., 0., 0., 0.] if hiding else shown)
    path = slide_keyframes(start_insets, target_insets)
    if len(path) == 1:
        return None

    has_explicit_clock = any(f.get("slide_clock_ms") is not None for f in frames)
    if has_explicit_clock:
        walls = [f.get("slide_wall_ms") if f.get("slide_wall_ms") is not None else f.get("ms") for f in frames]
        raw_clocks = [
            float(f["slide_clock_ms"]) if f.get("slide_clock_ms") is not None else -1.0
            for f in frames
        ]
        raw_walls = [w if rc >= 0.0 else -1.0 for w, rc in zip(walls, raw_clocks)]
        clocks = []
        started = False
        for f, rc in zip(frames, raw_clocks):
            if rc >= 0.0:
                started = True
                clocks.append(rc)
            elif f.get("slide") is None:
                clocks.append((len(path) - 1) * SLIDE_STEP_MS if started else 0.0)
            else:
                clocks.append(-1.0)
        excess, bad_frame = slide_clock_error(raw_walls, raw_clocks)
        if excess > 0.0:
            return jump(bad_frame, f"slide clock exceeded wall bounds by {excess:.2f} ms", boxes[bad_frame], frames[bad_frame])
    else:
        walls = [float(f.get("ms") or 0.0) for f in frames]
        clocks = slide_clock_ms(walls)

    start, end = boxes[0], boxes[-1]
    curve_tol = CURVE_TOLERANCE * device
    for index, (frame, box, clock_ms) in enumerate(zip(frames, boxes, clocks)):
        if clock_ms < 0.0:
            continue
        edges = slide_edges(path, clock_ms)
        ex = start[0] + (edges[0] - start_insets[0]) * device
        ey = start[1] + (edges[2] - start_insets[2]) * device
        err = math.hypot(box[0] - ex, box[1] - ey)
        if err > curve_tol:
            return jump(index, f"corner off DockSlide keyframe curve by {err / device:.2f} logical px "
                               f"(at {clock_ms:.1f} ms, expected ({ex:.1f}, {ey:.1f}), got ({box[0]:.1f}, {box[1]:.1f}))",
                        box, frame)
        if len(box) >= 4 and len(start) >= 4:
            for axis, label in ((2, "width"), (3, "height")):
                if abs(box[axis] - start[axis]) > curve_tol:
                    return jump(index, f"block {label} drifted {box[axis] - start[axis]:+.1f} px during 1x slide",
                                box, frame)

    settled_at = next(
        (i for i in range(1, len(frames)) if frames[i - 1].get("slide") is not None and frames[i].get("slide") is None),
        None,
    )
    if settled_at is not None:
        settle_tol = SETTLE_TOLERANCE * device
        for index in range(settled_at, len(frames)):
            drift = math.hypot(boxes[index][0] - end[0], boxes[index][1] - end[1])
            if drift > settle_tol:
                return jump(index, f"post-slide settle drift {drift / device:.2f} logical px after docks stopped",
                            boxes[index], frames[index])

    server_areas = runs([f.get("server_area") for f in frames if f.get("server_area") is not None])
    if len(server_areas) > 2:
        index = next(i for i, f in enumerate(frames) if f.get("server_area") == server_areas[2])
        return jump(index, f"server_area changed {len(server_areas) - 1} times during slide: {server_areas}",
                    boxes[index], frames[index])

    if all(f.get("shown_area") is not None for f in frames):
        def slide_visual(slide, fallback):
            if isinstance(slide, list):
                return slide
            if slide == "Shown":
                return shown
            if slide == "Collapsed":
                return [0., 0., 0., 0.]
            return fallback

        rest_area = frames[-1]["shown_area"]
        rest_visual = slide_visual(frames[-1].get("slide"), target_insets)
        hidden_flips = frames[0].get("hidden") != frames[-1].get("hidden")
        seen_slide = False
        for index, frame in enumerate(frames):
            slide = frame.get("slide")
            if isinstance(slide, list):
                seen_slide = True
            post_toggle = seen_slide or (hidden_flips and frame.get("hidden") == frames[-1].get("hidden"))
            visual = slide_visual(slide, target_insets if post_toggle else start_insets)
            if slide in ("Shown", "Collapsed"):
                seen_slide = True
            moved = [v - r for v, r in zip(visual, rest_visual)]
            want_near = (rest_area[0] + moved[0], rest_area[1] + moved[2])
            want_far = (rest_area[0] + rest_area[2] - moved[1], rest_area[1] + rest_area[3] - moved[3])
            got = frame["shown_area"]
            off = max(
                math.hypot(got[0] - want_near[0], got[1] - want_near[1]),
                math.hypot((got[0] + got[2]) - want_far[0], (got[1] + got[3]) - want_far[1]),
            )
            if off > AREA_TOLERANCE:
                return jump(index, f"shown_area off dock edges by {off:.2f} px", boxes[index], frame)
    return None


def edge_moving(row):
    """Whether the row's slide has the edge part-way, off where it started."""
    slide, shown = row.get("slide"), row.get("shown_insets") or []
    return isinstance(slide, list) and any(0 < at < size - .5 for at, size in zip(slide, shown) if size > 0)


def covered(start, frames, index):
    """Why image `index` may lack the block: where the rows after it put the
    block (its offset in the pane from the first frame) against the left
    dock's drawn edge."""
    first = frames[0].get("pane")
    for row in frames[index + 1:index + 3]:
        pane, scale0, scale = row.get("pane"), (frames[0].get("projection") or [1.])[0], (row.get("projection") or [1.])[0]
        if not first or not pane:
            continue
        left = pane[0] + (start[0] - first[0]) * scale / scale0
        slide, device = row.get("slide"), row.get("device") or 1.
        edge = (slide[0] if isinstance(slide, list) else (row.get("shown_insets") or [0.])[0] if slide else 0.) * device
        if left + start[2] * scale / scale0 <= edge:
            return (f" (frame {row['frame']} places it at x {left:.0f}, under the left dock's edge at {edge:.0f}: "
                    f"the workspace moved behind the dock)")
    return ""


def clipped_by(box, rows, center):
    """What cuts the block off in an image, if anything: the image's border or
    the left dock's drawn edge in any of `rows`: the image shows the render
    after its own row, one or two rows on."""
    if box[0] <= 0 or box[1] <= 0 or box[0] + box[2] >= 2 * center[0] or box[1] + box[3] >= 2 * center[1]:
        return "the image border"
    for row in rows:
        slide, device = row.get("slide"), row.get("device") or 1.
        left = slide[0] if isinstance(slide, list) else \
            (row.get("shown_insets") or [0.])[0] if slide is not None else (row.get("insets") or [0.])[0]
        if box[0] <= left * device + 1:
            return f"the left dock's edge at {left * device:.0f}"
    return None


def judge_gesture(frames, boxes, hidden_box, center, metrics, kind="slide", control=None):
    """A Cmd+wheel zoom mid-slide, or at rest for the control; see rule 6.
    `control` is whether the rest control zoomed (None: not run yet)."""
    turn = next((i for i, f in enumerate(frames) if f.get("gesture_at") is not None), None)
    if turn is None:
        return "invalid: the zoom gesture was not sent"
    if hidden_box is None and kind != "rest":
        return "invalid: no hide phase with this sidebar to compare the way out with"
    metrics["gesture_at"] = turn
    metrics["dispatch"] = frames[turn].get("dispatch") or frames[turn].get("burst")
    scales = [(f.get("projection") or [None])[0] for f in frames]
    if None in scales[turn:]:
        return "invalid: no projection recorded after the gesture"
    metrics["zoomed"] = not frames[-1]["frames_main"] and abs(scales[-1] / scales[turn - 1] - 1) >= .03
    if not metrics["zoomed"]:
        lost = (f"the Cmd zoom input did not take effect (scale {scales[turn - 1]:.3f} -> {scales[-1]:.3f}, "
                f"frames_main {frames[-1]['frames_main']}, dispatch {metrics['dispatch']})")
        if kind == "rest" or control is None:
            return "invalid: fixture: " + lost + (" even at rest" if kind == "rest" else "; no rest control")
        if not control:
            return "invalid: fixture: " + lost + "; the rest control did not zoom either"
        return jump(turn, lost + " mid-slide, while the same input zooms at rest", boxes[turn], frames[turn])
    # The scale the input started from: an input sent after its frame drew
    # (the early burst) starts from the state that frame left.
    base = ((frames[turn].get("pre_gesture") or frames[turn]).get("projection") or [scales[turn]])[0]
    direction = 1 if scales[-1] >= base else -1
    start = boxes[0]
    if kind == "rest":
        # No Cmd+B: nothing moves before the gesture.
        for index in range(1, turn):
            if max(abs(boxes[index][a] - start[a]) for a in (0, 1, 2)) > FIXED:
                return jump(index, f"the block moved before the gesture with no Cmd+B: {boxes[index]}", boxes[index],
                            frames[index])
    # Main View until the gesture: toward where the hide lands. The frame the
    # gesture lands on still slid until then, so it belongs to the way out.
    for index in range(1, turn if kind != "rest" else 1):
        box, previous = boxes[index], boxes[index - 1]
        for axis, label in ((0, "left"), (1, "top"), (2, "width")):
            low, high = sorted((start[axis], hidden_box[axis]))
            toward = 1 if hidden_box[axis] >= previous[axis] else -1
            if box[axis] < low - TOLERANCE or box[axis] > high + TOLERANCE \
                    or (box[axis] - previous[axis]) * toward < -TOLERANCE:
                return jump(index, f"{label} {box[axis]:.1f} outside {start[axis]:.1f} -> {hidden_box[axis]:.1f} "
                                   f"before the gesture (previous {previous[axis]:.1f})", box, frames[index])
    # From the gesture on, a fixed workspace zoomed about the window's centre.
    # The zoom starts from the view the row at the gesture records (a held
    # image may still show an older one): the block keeps its offset in the
    # pane from the first, settled frame. A PNG shows the render after its
    # row, and the rows' scales run a render or two ahead of the images, so
    # the zoom is read from the block itself: its four edges must fit one
    # scale about the centre.
    # An input sent after its frame drew (the early burst) starts from the
    # state that frame left, recorded as `pre_gesture`.
    shown = frames[turn].get("pre_gesture") or frames[turn]
    if frames[0].get("pane") is None or shown.get("pane") is None:
        return "invalid: no pane rect recorded at the start or the gesture"
    grow = base / scales[0]
    first, at = frames[0]["pane"], shown["pane"]
    anchor = [at[0] + (boxes[0][0] - first[0]) * grow, at[1] + (boxes[0][1] - first[1]) * grow,
              boxes[0][2] * grow, boxes[0][3] * grow]
    metrics["gesture_anchor"] = anchor
    edges = lambda b: (b[0], b[0] + b[2], b[1], b[1] + b[3])
    axes = (0, 0, 1, 1)
    origin = [anchor_edge - center[axis] for anchor_edge, axis in zip(edges(anchor), axes)]
    span = max(abs(o) for o in origin)
    metrics["span"] = span
    ratios = []
    for index in range(turn, len(boxes)):
        box = boxes[index]
        clipped = clipped_by(box, frames[index + 1:index + 3] or frames[index:], center)
        if clipped:
            return f"invalid: fixture: the block touches {clipped} in frame {index}, so its size is not the zoom"
        shown = [edge - center[axis] for edge, axis in zip(edges(box), axes)]
        ratio = sum(s * o for s, o in zip(shown, origin)) / sum(o * o for o in origin)
        for label, s, o in zip(("left", "right", "top", "bottom"), shown, origin):
            if abs(s - o * ratio) > TOLERANCE + 1:
                return jump(index, f"{label} edge {s + center[axes[0 if label in ('left', 'right') else 2]]:.1f} is "
                                   f"{s - o * ratio:+.1f} px off a fixed workspace zoomed {ratio:.3f}x about the "
                                   f"centre", box, frames[index])
        if ratios and (ratio - ratios[-1]) * direction * span < -TOLERANCE:
            return jump(index, f"the zoom turned back: {ratios[-1]:.4f}x -> {ratio:.4f}x", box, frames[index])
        ratios.append(ratio)
    metrics["image_zoom"] = ratios
    wanted = scales[-1] / base
    if abs(ratios[-1] - wanted) * span > TOLERANCE + 1:
        return jump(len(boxes) - 1, f"the block rests at {ratios[-1]:.4f}x, the view at {wanted:.4f}x",
                    boxes[-1], frames[-1])
    return None


def judge_six(frames, boxes, center, metrics, kind):
    """Six Cmd+trackpad steps, one per draw, at rest or halfway through a hide."""
    turn = metrics["gesture_at"]
    for i, frame in enumerate(frames):
        pane = frame.get("pane")
        if not (isinstance(pane, (list, tuple)) and len(pane) == 4
                and all(isinstance(v, (int, float)) and math.isfinite(v) for v in pane)
                and pane[2] > 0 and pane[3] > 0):
            return jump(i, "focused pane has no valid rectangle", boxes[i], frame)
    sent = [(i, event) for i, row in enumerate(frames) for event in row.get("burst") or []]
    if [(i, e["event"]) for i, e in sent] != [(turn + j, j) for j in range(6)]:
        return "invalid: expected six consecutive frames with one trackpad step each"
    if kind == "slide":
        share = sent[0][1]["before"]["slid"]
        if share is None or not .5 <= share < .8:
            return f"invalid: gesture started at slide progress {share}"
    if frames[-1]["hidden"] != (kind == "slide") or frames[-1]["slide"] is not None:
        return "the docks did not finish in the expected state"
    step = math.exp(-50 * .0024)
    base = frames[turn]["projection"][0]
    ratios = metrics["step_ratios"] = []
    previous = base
    for i, event in sent:
        projection = (frames[i].get("drawn") or {}).get("projection")
        if not projection or not event.get("scale"):
            return f"invalid: no drawn projection for step {event['event']}"
        ratio = projection[0] / previous
        immediate = event["scale"] / frames[i]["projection"][0]
        ratios.append(ratio)
        if event["propagate"] or event["deferred"] or max(abs(r / step - 1) for r in (immediate, ratio)) > .005:
            return jump(i, f"step {event['event']} zoomed {ratio:.5f}x instead of {step:.5f}x: {event}",
                        boxes[i], frames[i])
        previous = projection[0]
    if frames[-1]["projection"][0] / base > .9:
        return "six trackpad steps did not zoom out to 90% or less"
    final_scale = previous
    anchor = metrics["gesture_anchor"]
    for i in range(turn, len(frames)):
        projection = (frames[i].get("drawn") or {}).get("projection")
        if not projection:
            return f"invalid: no drawn projection in frame {i}"
        if i >= turn + 6 and not math.isclose(projection[0] / final_scale, 1., rel_tol=0., abs_tol=.005):
            return jump(i, f"zoom changed after step six: {final_scale:.5f} to {projection[0]:.5f}",
                        boxes[i], frames[i])
        ratio = projection[0] / base
        corner = [c + (a - c) * ratio for a, c in zip(anchor[:2], center)]
        if math.dist(boxes[i][:2], corner) > 2.:
            return jump(i, f"block corner drifted from {corner}", boxes[i], frames[i])
    rested = next((i for i in range(turn + 6, len(frames)) if frames[i]["slide"] is None), None)
    if rested is None or rested == len(frames) - 1:
        return "invalid: no settled frames after the gesture"
    for i in range(rested, len(frames)):
        if math.dist(boxes[i][:2], boxes[-1][:2]) > 1.:
            return jump(i, "block kept moving after the gesture and slide", boxes[i], frames[i])
    return None


def early_fixture(first, metrics):
    """Whether the early burst's first event met the state it is for, by
    pipeline. Held (Flat 2D): the capture frame is on screen (`holding`, the
    freeze taken) before the docks move or the new area is requested, and the
    event waits for it. Live (Flat 3D): the frame drove the new area, whose
    `layout_applied` is still due, and the edge has not moved at all."""
    before = first.get("before") or {}
    state = dict(before, holding=first["holding"], freeze=first["freeze"], deferred=first["deferred"])
    metrics["early"] = state
    if first["holding"] or first["freeze"]:
        metrics["early_pipeline"] = "held"
        if not (first["holding"] and first["freeze"] and first["deferred"]) or before.get("slid") not in (None, 0.):
            return f"invalid: fixture: the early burst's held frame was not on screen, unmoved, keeping it: {state}"
        return None
    metrics["early_pipeline"] = "live"
    if before.get("layout_pending") is not True or before.get("slid") != 0.:
        return f"invalid: fixture: the early burst began after the edge moved or layout_applied came: {state}"
    return None


def judge_burst(frames, boxes, metrics, kind, burst, control, world_holds):
    """Rule 7, after judge_gesture passed: the burst's events all reached the
    workspace, the held ones replayed (their zoom shows once, in full) and the
    view caught up without a jump. `control` is the burst-rest metrics."""
    sent = [event for frame in frames for event in frame.get("burst") or []]
    if [event["event"] for event in sent] != list(range(len(burst))):
        return f"invalid: sent burst events {[event['event'] for event in sent]}, expected {len(burst)}"
    if any(event["propagate"] for event in sent):
        lost = [event["event"] for event in sent if event["propagate"]]
        if kind == "rest":
            return f"invalid: fixture: burst events {lost} reached no handler even at rest"
        index = next(i for i, f in enumerate(frames) if any(e["propagate"] for e in f.get("burst") or []))
        return jump(index, f"burst events {lost} reached no handler", boxes[index], frames[index])
    if kind == "early":
        problem = early_fixture(sent[0], metrics)
        if problem:
            return problem
    held = [event["event"] for event in sent if event["deferred"]]
    metrics["held_events"] = held
    metrics["held_frames"] = [event["event"] for event in sent if event["holding"] or event["freeze"]]
    if kind == "rest" and held:
        return f"invalid: fixture: burst events {held} were kept for a held frame with no Cmd+B"
    # With no held frame (a world that never holds, or a hold that ended
    # first) the burst zooms the live slide: judged the same way.
    metrics["delivery"] = "rest" if kind == "rest" else "held" if held else "live"
    if kind != "rest" and not held and world_holds:
        metrics["note"] = "this world holds frames, but none was showing for the burst"
    ratios, span = [1.] + metrics["image_zoom"], metrics["span"]
    expected = math.prod(math.exp(max(-1., min(1., dy * TRACKPAD_POINTS * TRACKPAD_ZOOM))) for dy in
                         (event["dy"] for event in burst))
    metrics["expected_zoom"] = expected
    if kind == "rest":
        wanted, source = expected, "the burst's own total"
    elif control is None or "image_zoom" not in control:
        return "invalid: no burst-rest control to compare the held burst with"
    else:
        wanted, source = control["image_zoom"][-1], "the same burst at rest"
    if abs(ratios[-1] - wanted) * span > TOLERANCE + 1:
        return jump(len(boxes) - 1, f"the {metrics['delivery']} burst rests at {ratios[-1]:.4f}x, {source} at {wanted:.4f}x",
                    boxes[-1], frames[-1])
    steps = [abs(b - a) * span for a, b in zip(ratios, ratios[1:])]
    metrics["burst_steps"] = steps
    if kind != "rest":
        allowed = BURST_STEP_RATIO * max(control.get("burst_steps") or [0.]) + TOLERANCE
        worst = max(range(len(steps)), key=steps.__getitem__)
        if steps[worst] > allowed:
            index = metrics["gesture_at"] + worst
            return jump(index, f"the {metrics['delivery']} burst moves {steps[worst]:.1f} px in one frame; at rest the largest "
                               f"step is {max(control['burst_steps']):.1f} px (allowed {allowed:.1f})",
                        boxes[index], frames[index])
    return None


def zoom_fit(before, after, center):
    """(ratio, worst residual px) of the zoom about `center` that best takes
    `before`'s four edges to `after`'s."""
    edges = lambda b: (b[0] - center[0], b[0] + b[2] - center[0], b[1] - center[1], b[1] + b[3] - center[1])
    old, new = edges(before), edges(after)
    ratio = sum(a * b for a, b in zip(old, new)) / max(sum(a * a for a in old), 1e-9)
    return ratio, max(abs(b - a * ratio) for a, b in zip(old, new))


def block_at(frames, boxes, pane, scale):
    """Where the block shows with the pane at `pane` drawn at `scale`: it
    keeps its offset in the pane from the first frame."""
    first, grow = frames[0]["pane"], scale / frames[0]["projection"][0]
    return [pane[0] + (boxes[0][0] - first[0]) * grow, pane[1] + (boxes[0][1] - first[1]) * grow,
            boxes[0][2] * grow, boxes[0][3] * grow]


def near(a, b, limit):
    return max(abs(a[k] - b[k]) for k in (0, 1, 2)) <= limit


STALE_MAIN = "the docks-shown Main View from before Cmd+B"
# The same for the phases that start with the docks hidden (nav-show-snap-*).
STALE_MAIN_HIDDEN = "the docks-hidden Main View from before Cmd+B"


def snap_poses(frames, boxes, final):
    """Main View poses the run passed through, named, that differ from the
    landing: the one from before Cmd+B (docks shown, or hidden), and each area's."""
    poses, end = [], final
    first = frames[0]
    if first.get("main_pane") and first.get("main_fit"):
        poses.append((STALE_MAIN_HIDDEN if first.get("hidden") else STALE_MAIN,
                      block_at(frames, boxes, first["main_pane"], first["main_fit"][0])))
    for row in frames[1:]:
        if row.get("main_pane") and row.get("main_fit") and row.get("area") != frames[-1].get("area"):
            poses.append((f"Main View of the old area {row['area']} (frame {row['frame']})",
                          block_at(frames, boxes, row["main_pane"], row["main_fit"][0])))
            break
    return [(name, pose) for name, pose in poses if not near(pose, end, 4 * TOLERANCE)]


def unhide_top(boxes, metrics):
    """The pane title keeps one size on screen (pane_header::header_scale),
    so zoomed far out it covers the block's top rows. Where more than
    TOLERANCE + 1 px is covered, the top comes from the width and the bottom
    by the block's shape where it shows whole (its tallest)."""
    aspect = max(box[3] / box[2] for box in boxes)
    hidden = [box[2] * aspect - box[3] for box in boxes]
    metrics["top_hidden"] = [round(h, 1) for h in hidden]
    return [[box[0], box[1] + box[3] - box[2] * aspect, box[2], box[2] * aspect] if h > TOLERANCE + 1 else box
            for box, h in zip(boxes, hidden)]


def judge_snap(frames, boxes, center, metrics, control=None, kind="snap"):
    """Rule 9. `control` is whether the wheel's rest control zoomed; `kind`
    is "snap" (the zoom snaps only), "snap-wheel" or "snap-pad" (centred:
    the detent must snap)."""
    centred, pad = kind != "snap", kind == "snap-pad"
    if centred:
        # The cyan block sits clear of the docks and the title: every pixel
        # must show. A cut or covered block makes the run invalid, never skipped.
        aspect = sorted(box[3] / box[2] for box in boxes)[len(boxes) // 2]
        for index, box in enumerate(boxes):
            clipped = clipped_by(box, frames[index + 1:index + 3] or frames[index:], center)
            if clipped or abs(box[3] - box[2] * aspect) > TOLERANCE + 1:
                return (f"invalid: fixture: the centre block is cut in frame {index} ({box}, "
                        f"{clipped or f'height off its shape by {box[3] - box[2] * aspect:+.1f} px'})")
    else:
        boxes = unhide_top(boxes, metrics)
    turn = next((i for i, f in enumerate(frames) if f.get("snap")), None)
    if turn is None:
        return "invalid: the snap notches were not sent"
    plan, row, first = frames[turn]["snap"], frames[turn], frames[0]
    metrics.update(gesture_at=turn, snap=plan, dispatch=row.get("dispatch"))
    if None in (first.get("main_fit"), first.get("projection"), first.get("pane")):
        return "invalid: no Main View fit, projection or pane on the first frame"
    steer, zoom, main = first.get("snap_start"), first["projection"][0], first["main_fit"][0]
    metrics.update(start_zoom=zoom / main, steer=steer)
    if not steer:
        return "invalid: fixture: no steered start recorded"
    if abs(zoom / steer["start"] - 1) > SNAP_STEER or abs(main / steer["main"] - 1) > SNAP_STEER:
        return f"invalid: fixture: starts at {zoom:.4f} of Main View's {main:.4f}, steered {steer}"
    if not zoom < main or min(abs(zoom - main), abs(zoom - steer["target"])) <= DETENT_ZOOM:
        return f"invalid: fixture: the start {zoom:.4f} is not zoomed out off Main View ({main:.4f}, then {steer['target']:.4f})"
    if centred:
        # Pointed so the zoom lands centred on the detent's Main View, from
        # the pointer the docks leave free on the slide's frame 2.
        landed = plan.get("centre") or {}
        if not plan.get("pointer_on_canvas") or landed.get("gap") is None or landed["gap"] > landed.get("band", 0.):
            return (f"invalid: fixture: the input at {plan.get('pointer')} does not land centred on Main View "
                    f"({landed}, pointer on canvas {plan.get('pointer_on_canvas')})")
        if not steer.get("laid_out") and steer.get("area") != steer.get("shown_area"):
            metrics["note"] = (f"started on area {steer.get('area')}, not the one laid out for the docks shown "
                               f"{steer.get('shown_area')}, after {steer.get('reflows')} Cmd+B round trip(s)")
        # Its zoom is about the pointer, not the window's centre.
        pivot = plan.get("anchor_device")
        if not pivot:
            return "invalid: fixture: no pointer recorded for the centred input"
    else:
        pivot = center
    if row.get("frame") != 2 or row.get("presses") != 1 or not plan.get("sliding"):
        return f"invalid: fixture: the notches went out on frame {row.get('frame')}, presses {row.get('presses')}, " \
               f"sliding {plan.get('sliding')}, not on the slide's frame 2"
    if not plan.get("in_band"):
        if pad:
            return (f"invalid: fixture: the trackpad steps leave the zoom at {plan.get('zooms')}, entering Main "
                    f"View's {plan.get('target', 0):.4f} band at step {plan.get('enters')}, not the last Moved one")
        return (f"invalid: fixture: {plan.get('notches')} notch(es) from {plan.get('zoom', 0):.4f} land at "
                f"{plan.get('landing', 0):.4f}, outside {plan.get('band')} of Main View's {plan.get('target', 0):.4f}")
    sent = row.get("dispatch") or []
    if len(sent) != plan["notches"]:
        return f"invalid: sent {len(sent)} notch(es), planned {plan['notches']}"
    if any(n["propagate"] for n in sent):
        lost = f"snap notches reached no handler mid-slide: {sent}"
        if not control:
            return "invalid: fixture: " + lost + "; the wheel's rest control did not zoom either"
        return jump(turn, lost, boxes[turn], frames[turn])
    # Until the input, the docks slide over a fixed workspace (rule 5).
    for index in range(1, turn):
        if not near(boxes[index], boxes[0], FIXED):
            return jump(index, f"the workspace moved before the wheel: {boxes[index]} from {boxes[0]}",
                        boxes[index], frames[index])
    if pad:
        # The detent snaps on the step that enters Main's zoom band, mid-slide.
        snapped_on = next((i for i, step in enumerate(sent) if step["frames_main"]), None)
        metrics["pad_snapped_on"] = snapped_on
        if snapped_on is None:
            seen = sent[plan["enters"]].get("detent")
            return jump(turn, f"missed Main View's snap: no trackpad step snapped, though step {plan['enters']} "
                              f"enters its zoom band centred on it; the detent compared {seen}", boxes[turn], frames[turn])
        if snapped_on != plan["enters"]:
            return jump(turn, f"the detent snapped on trackpad step {snapped_on}, not step {plan['enters']} that "
                              f"enters Main View's zoom band ({sent})", boxes[turn], frames[turn])
        if not sent[snapped_on].get("sliding"):
            return f"invalid: fixture: the docks had stopped by the snapping step ({sent[snapped_on]})"
    final, before = boxes[-1], boxes[turn - 1]
    last = frames[-1]
    # Centred, the view must land on Main View as the app fits it at rest:
    # stale poses are named against that, not wherever the view ended.
    actual = block_at(frames, boxes, last["main_pane"], last["main_fit"][0]) \
        if centred and last.get("main_pane") and last.get("main_fit") else None
    poses = snap_poses(frames, boxes, actual or final)
    metrics["stale_poses"] = poses
    landing = plan["landing"] / plan["zoom"]
    log_landing = math.log(landing)

    def named(box):
        return next((name for name, pose in poses if near(box, pose, 2 * TOLERANCE)), None)

    def stale_jump(index, what):
        source = named(boxes[index - 1]) or named(boxes[index])
        reason = f"stale target jump: {what}, from {source}" if source else what
        return jump(index, reason, boxes[index], frames[index])

    # The next image that changes: the wheel's first steps, zoomed about the
    # pointer, no further than the ease allows in that time.
    shown = next((i for i in range(turn, min(turn + 3, len(boxes))) if not near(boxes[i], before, FIXED)), None)
    if shown is None:
        return jump(min(turn + 2, len(boxes) - 1), "the wheel showed nothing within three frames",
                    boxes[min(turn + 2, len(boxes) - 1)], frames[min(turn + 2, len(boxes) - 1)])
    ratio, residual = zoom_fit(before, boxes[shown], pivot)
    # Each notch spends its first 1/60 s at once, of all still pending
    # (WheelZoomAccumulator::add); the frames since ease the rest.
    count, kept = len(sent), math.exp(-WHEEL_FIRST_MS / WHEEL_TIME_MS)
    elapsed = ((frames[shown].get("ms") or 0.) - (row.get("ms") or 0.)) + SLACK_MS
    left = sum(kept ** k for k in range(1, count + 1)) / count * math.exp(-elapsed / WHEEL_TIME_MS)
    eased = 1 - left + INSTANT_MARGIN
    elapsed += WHEEL_FIRST_MS
    metrics["next_frame"] = dict(frame=shown, ratio=ratio, residual=residual, eased=eased)
    device = first.get("device") or 1.
    band = DETENT_BAND * min(2 * c for c in center) + TOLERANCE + device
    snapped = None
    if pad and residual > TOLERANCE + 1 and residual <= band and (ratio - 1) * log_landing > 0:
        # The trackpad lands at once: its frame may carry the detent's snap.
        snapped = shown
    elif residual > TOLERANCE + 1 or (ratio - 1) * log_landing <= 0:
        return stale_jump(shown, f"the frame after the input is no zoom about the pointer (best {ratio:.4f}x, "
                                 f"{residual:.1f} px off)")
    # A trackpad step zooms at once; only the wheel eases.
    if not pad and math.log(ratio) / log_landing > eased:
        return stale_jump(shown, f"the frame after the wheel covers {math.log(ratio) / log_landing:.0%} of its "
                                 f"zoom; the wheel eases {eased:.0%} in {elapsed:.0f} ms")
    # On to the landing: wheel steps, one detent snap, or motion toward
    # the landing at the expansion's pace.
    for index in range(shown + 1, len(boxes)):
        previous, box = boxes[index - 1], boxes[index]
        if near(box, previous, FIXED):
            # Resting on the old area's Main View until its layout applies is
            # the way in; the one from before Cmd+B is not.
            if poses and poses[0][0] in (STALE_MAIN, STALE_MAIN_HIDDEN) and near(box, poses[0][1], 2 * TOLERANCE) \
                    and index + 1 < len(boxes) and not near(boxes[index + 1], box, FIXED):
                return jump(index + 1, f"stale target jump: the view rested on {poses[0][0]} and then left it",
                            boxes[index + 1], frames[index + 1])
            continue
        ratio, residual = zoom_fit(previous, box, pivot)
        if residual <= TOLERANCE + 1 and (ratio - 1) * log_landing > 0:
            continue
        if snapped is None and residual <= band:
            snapped = index
            continue
        gap = (frames[index].get("ms") or 0.) - (frames[index - 1].get("ms") or 0.)
        allowed = 1 - (1 - EXPAND_SHARE) ** math.ceil((max(gap, 0.) + SLACK_MS) / STEP_MS) + INSTANT_MARGIN
        for axis, label in ((0, "left"), (1, "top"), (2, "width")):
            remaining, step = final[axis] - previous[axis], box[axis] - previous[axis]
            if abs(step) <= max(2 * TOLERANCE, INSTANT_MARGIN * abs(final[axis] - before[axis])):
                continue
            if step * remaining < 0:
                return stale_jump(index, f"{label} moved {step:+.1f} px away from where it lands")
            if abs(remaining) >= 4 * TOLERANCE and abs(step) / abs(remaining) > allowed:
                return stale_jump(index, f"{label} covered {abs(step) / abs(remaining):.0%} of what remained in "
                                         f"{gap:.0f} ms (Main View moves at most {allowed:.0%})")
    metrics["detent_snap_at"] = snapped
    # Lands where the app says, and at the zoom the wheel aimed for.
    metrics["landed_main"] = last["frames_main"]
    if last.get("pane") and last.get("projection"):
        said = block_at(frames, boxes, last["pane"], last["projection"][0])
        if not near(final, said, TOLERANCE + 1):
            return jump(len(boxes) - 1, f"the block rests at {final}; the last row puts it at {said}",
                        final, last)
    if centred:
        # The detent snapped: Main View, where the app fits it at rest.
        if not last["frames_main"]:
            return jump(len(boxes) - 1, f"missed Main View's snap: rests at zoom {last['projection'][0]:.4f} off Main "
                                        f"View ({plan['target']:.4f}), the input planned within {landed['gap']:.1f} "
                                        f"of its centre's {landed['band']:.1f} band", final, last)
        if actual is None:
            return "invalid: no Main View fit recorded on the last frame"
        if not near(final, actual, TOLERANCE + 1):
            where = named(final)
            return jump(len(boxes) - 1, (f"stale target: landed on {where}" if where else f"landed at {final}") +
                        f", not on Main View at {[round(v, 1) for v in actual]}", final, last)
        return None
    if not last["frames_main"]:
        metrics["note"] = "the zoom snapped onto Main View's, but its position is outside the detent"
        if abs(last["projection"][0] - plan["target"]) > .005:
            return jump(len(boxes) - 1, f"lands at zoom {last['projection'][0]:.4f}, off Main View, not at "
                                        f"{plan['target']:.4f} where the wheel aimed", final, last)
    return None


def whole_block(frames, boxes, center):
    """Invalid if the cyan block is cut or covered in any frame."""
    aspect = sorted(box[3] / box[2] for box in boxes)[len(boxes) // 2]
    for index, box in enumerate(boxes):
        clipped = clipped_by(box, frames[index + 1:index + 3] or frames[index:], center)
        if clipped or abs(box[3] - box[2] * aspect) > TOLERANCE + 1:
            return (f"invalid: fixture: the centre block is cut in frame {index} ({box}, "
                    f"{clipped or f'height off its shape by {box[3] - box[2] * aspect:+.1f} px'})")
    return None


def areas(frame):
    """The area context of a row: drawn, the server's, and who lays it out."""
    return f"area {frame.get('area')}, server {frame.get('server_area')}, driven {frame.get('driven')}"


def judge_early(frames, boxes, center, metrics, kind):
    """Rule 10."""
    cut = whole_block(frames, boxes, center)
    if cut:
        return cut
    turn = next((i for i, f in enumerate(frames) if f.get("snap")), None)
    if turn is None:
        return "invalid: the early input was not sent"
    plan, row = frames[turn]["snap"], frames[turn]
    sent = row.get("dispatch") or []
    metrics.update(gesture_at=turn, snap=plan, dispatch=sent)
    if len(sent) != plan.get("notches") or any(step["propagate"] for step in sent):
        return f"invalid: fixture: the early input reached no handler, or not all of it: {sent}"
    if kind == "early-pad":
        if row.get("frame") != 1 or plan.get("presses") != 1:
            return f"invalid: fixture: the trackpad went out on frame {row.get('frame')}, not right after Cmd+B on frame 1"
    else:
        press = next((f for f in frames if f.get("presses")), None)
        if row.get("frame") != 1 or plan.get("presses") or press is None or press.get("frame") != 2:
            return f"invalid: fixture: the notch went out on frame {row.get('frame')}, Cmd+B on " \
                   f"{press and press.get('frame')}, not 1 then 2"
        if not press.get("wheel_active"):
            return "invalid: fixture: the wheel had stopped before Cmd+B"
        if plan.get("reaims"):
            return f"invalid: fixture: the notch lands within the wheel's re-aim of Main View ({plan})"
    pivot, want = plan["anchor_device"], plan["factor"]
    for index in range(1, len(boxes)):
        previous, box = boxes[index - 1], boxes[index]
        if near(box, previous, FIXED):
            continue
        ratio, residual = zoom_fit(previous, box, pivot)
        if residual > TOLERANCE + 1 or (abs(ratio - 1) > .005 and (ratio - 1) * math.log(want) < 0):
            return jump(index, f"after Cmd+B the block moved other than by the input's zoom about the pointer "
                               f"(best {ratio:.4f}x, {residual:.1f} px off; {areas(frames[index])})", box, frames[index])
    ratio, residual = zoom_fit(boxes[0], boxes[-1], pivot)
    said = frames[-1]["projection"][0] / frames[0]["projection"][0]
    metrics.update(final_ratio=ratio, final_residual=residual, app_ratio=said, sent_ratio=want)
    if abs(ratio / want - 1) > EARLY_ZOOM or abs(said / want - 1) > EARLY_ZOOM:
        return jump(len(boxes) - 1, f"the input zoomed {ratio:.4f}x on screen ({said:.4f}x by the app) of the "
                                    f"{want:.4f}x sent: Cmd+B's rebase dropped part of it", boxes[-1], frames[-1])
    return None


def judge_snap_leave(frames, boxes, center, metrics):
    """Rule 11."""
    cut = whole_block(frames, boxes, center)
    if cut:
        return cut
    turn = next((i for i, f in enumerate(frames) if f.get("snap")), None)
    out = next((i for i, f in enumerate(frames) if f.get("leave")), None)
    if turn is None or out is None:
        return "invalid: the snap's steps or the leave were not sent"
    plan, row = frames[turn]["snap"], frames[turn]
    sent, leave = row.get("dispatch") or [], frames[out]["leave"]
    metrics.update(gesture_at=turn, snap=plan, dispatch=sent, leave=leave)
    if row.get("frame") != 2 or row.get("presses") != 1 or not plan.get("sliding") or not plan.get("in_band"):
        return f"invalid: fixture: the steps went out on frame {row.get('frame')}, sliding {plan.get('sliding')}, " \
               f"in band {plan.get('in_band')}"
    if len(sent) != plan["notches"] or any(step["propagate"] for step in sent + leave["dispatch"]):
        return f"invalid: fixture: the steps reached no handler, or not all of them: {sent}, {leave['dispatch']}"
    snapped_on = next((i for i, step in enumerate(sent) if step["frames_main"]), None)
    if snapped_on != plan.get("enters"):
        return f"invalid: fixture: the detent snapped on step {snapped_on}, not {plan.get('enters')} " \
               f"(nav-toggle-snap-pad judges that snap)"
    before = leave["before"]
    if not before.get("frames_main") or not (before.get("layout_pending") or before.get("server_area") != before.get("area")):
        return f"invalid: fixture: nothing awaited the server at the leave ({before})"
    if leave["dispatch"][-1]["frames_main"]:
        return f"invalid: fixture: the leave stayed in Main View ({leave['dispatch']})"
    pivot = plan["anchor_device"]
    device = frames[0].get("device") or 1.
    band = DETENT_BAND * min(2 * c for c in center) + TOLERANCE + device
    # Each image shows its own loop's draw: the steps' (and the snap's) on
    # `turn`, the leave's on `out`. The snap may move the block once before
    # the leave; from the leave on, only zooms about the pointer.
    snapped = None
    for index in range(turn, len(boxes)):
        previous, box = boxes[index - 1], boxes[index]
        if near(box, previous, FIXED):
            continue
        ratio, residual = zoom_fit(previous, box, pivot)
        if residual <= TOLERANCE + 1:
            continue
        if snapped is None and index < out and residual <= band:
            snapped = index
            continue
        return jump(index, f"stale target jump: after the snap the block moved {residual:.1f} px off a zoom about "
                           f"the pointer (best {ratio:.4f}x); {areas(frames[index])}, at the leave {before}",
                    box, frames[index])
    metrics["detent_snap_at"] = snapped
    last = frames[-1]
    said = block_at(frames, boxes, last["pane"], last["projection"][0])
    if not near(boxes[-1], said, TOLERANCE + 1):
        return jump(len(boxes) - 1, f"the block rests at {boxes[-1]}; the last row puts it at {said}", boxes[-1], last)
    if last["frames_main"] or abs(last["projection"][0] - plan["leave"]["zoom"]) > .005:
        return jump(len(boxes) - 1, f"rests at zoom {last['projection'][0]:.4f} (Main View {last['frames_main']}), "
                                    f"not the leave's {plan['leave']['zoom']:.4f}", boxes[-1], last)
    if last.get("layout_pending"):
        return jump(len(boxes) - 1, f"server reply did not settle layout_pending: {areas(last)}", boxes[-1], last)
    if last.get("server_area") is not None and plan.get("landing_area") is not None:
        area_err = max(abs(a - b) for a, b in zip(last["server_area"], plan["landing_area"]))
        if area_err > 1.0:
            return jump(len(boxes) - 1, f"final server_area {last['server_area']} differs from landing_area "
                                        f"{plan['landing_area']} by {area_err:.2f} px", boxes[-1], last)
    base_panes = (frames[out].get("drawn") or {}).get("panes") or {}
    if base_panes:
        pane_tol = LAYOUT_TOLERANCE * device
        for index in range(out + 1, len(frames)):
            now_panes = (frames[index].get("drawn") or {}).get("panes") or {}
            if not now_panes:
                continue
            if set(now_panes) != set(base_panes):
                return jump(index, f"pane set changed after leave: {sorted(now_panes)} vs {sorted(base_panes)}",
                            boxes[index], frames[index])
            for key, base_rect in base_panes.items():
                now_rect = now_panes[key]
                pos = math.hypot(now_rect[0] - base_rect[0], now_rect[1] - base_rect[1])
                end_d = math.hypot(
                    (now_rect[0] + now_rect[2]) - (base_rect[0] + base_rect[2]),
                    (now_rect[1] + now_rect[3]) - (base_rect[1] + base_rect[3]),
                )
                drift = max(pos, end_d)
                if drift > pane_tol:
                    return jump(index, f"pane {key} moved {drift / device:.2f} logical px after leave ({now_rect} vs {base_rect})",
                                boxes[index], frames[index])
    return None


def runs(values):
    """`values` with consecutive repeats collapsed."""
    out = []
    for value in values:
        if not out or value != out[-1]:
            out.append(value)
    return out


def judge_fold(frames, metrics):
    """Rule 14's server area and PTY grids, or None. Frame 0 is the rest
    after the unfold, before Cmd+B."""
    first = frames[0]
    if "fold" not in first:
        return "invalid: fixture: frame 0 does not record the unfold"
    metrics["fold"] = dict(first["fold"], open=bool(first.get("layout_pending"))
                           or first.get("server_area") != first.get("area"))
    areas_seen = runs([f.get("server_area") for f in frames])
    metrics["server_areas"] = areas_seen
    if len(areas_seen) > 2:
        index = next(i for i, f in enumerate(frames) if f.get("server_area") == areas_seen[2])
        return jump(index, f"the server's area took {len(areas_seen) - 1} values after the unfold: {areas_seen}",
                    None, frames[index])
    last = frames[-1]
    if last.get("server_area") is None or last.get("area") is None \
            or max(abs(a - b) for a, b in zip(last["server_area"], last["area"])) > .5:
        return jump(len(frames) - 1, f"the server's area {last.get('server_area')} is not the area laid out "
                                     f"{last.get('area')}", None, last)
    metrics["grids"] = {}
    for key in first.get("grids", {}):
        grids = runs([f.get("grids", {}).get(key) for f in frames])
        metrics["grids"][key] = grids
        if len(grids) > 2:
            index = next(i for i, f in enumerate(frames) if f.get("grids", {}).get(key) == grids[2])
            return jump(index, f"{key}'s PTY grid took {len(grids) - 1} sizes after the unfold: {grids}",
                        None, frames[index])
    return None


PANEL_GESTURES = ("panel-open", "panel-control")


def judge_panel(frames, metrics, kind):
    """Rule 19 for one phase, or None: Agents and the docks at frame 0,
    where the menu action opened Agents, the slide, the server's area and
    the PTY grids."""
    first, last = frames[0], frames[-1]
    panel = first.get("panel") or {}
    if not first.get("hidden"):
        return "invalid: fixture: the docks are shown at frame 0"
    if kind == "panel-open":
        closed_from = first.get("panel_closed_from")
        if panel.get("open"):
            return f"invalid: fixture: Agents is open at frame 0: {panel}"
        if closed_from is None:
            return "invalid: fixture: Agents was not closed from a dock by its menu action"
        opened = next((i for i, f in enumerate(frames) if (f.get("panel") or {}).get("open")), None)
        if opened is None:
            return "invalid: the menu action did not open Agents"
        side = frames[opened]["panel"].get("side")
        metrics["panel"] = dict(closed_from=closed_from, opened_at=opened, side=side)
        if side != closed_from:
            return jump(opened, f"Agents opened on side {side}, not the dock side {closed_from} it closed from",
                        None, frames[opened])
    elif panel.get("side") is None:
        return f"invalid: fixture: Agents is not docked for the control: {panel}"
    if last.get("hidden"):
        return jump(len(frames) - 1, "the docks stayed hidden", None, last)
    sliding = [f["frame"] for f in frames[1:] if edge_moving(f)]
    metrics["sliding_frames"] = sliding
    if not sliding:
        reason = "the docks showed in one frame: no row has their edge part-way"
        return f"invalid: control: {reason}" if kind == "panel-control" else jump(len(frames) - 1, reason, None, last)
    areas_seen = runs([f.get("server_area") for f in frames])
    metrics["server_areas"] = areas_seen
    if len(areas_seen) > 2:
        index = next(i for i, f in enumerate(frames) if f.get("server_area") == areas_seen[2])
        return jump(index, f"the server's area took {len(areas_seen) - 1} values: {areas_seen}", None, frames[index])
    metrics["grids"] = {}
    for key in first.get("grids", {}):
        grids = runs([f.get("grids", {}).get(key) for f in frames])
        metrics["grids"][key] = grids
        if len(grids) > 2:
            index = next(i for i, f in enumerate(frames) if f.get("grids", {}).get(key) == grids[2])
            return jump(index, f"{key}'s PTY grid took {len(grids) - 1} sizes: {grids}", None, frames[index])
    if not first.get("frames_main"):
        return None
    if last.get("server_area") is None or last.get("area") is None \
            or max(abs(a - b) for a, b in zip(last["server_area"], last["area"])) > .5:
        return jump(len(frames) - 1, f"the server's area {last.get('server_area')} is not the area laid out "
                                     f"{last.get('area')}", None, last)
    return None


def judge_panel_landing(phases):
    """(problem or None, cases): rule 19's run against its control, from
    the summary's phases (each with its start, end, server areas and
    grids)."""
    cases, problem = {}, None
    for view in ("main", "nav"):
        run_, control = phases.get(f"panel-open-{view}"), phases.get(f"panel-control-{view}")
        if not run_ or not control or "end" not in run_ or "end" not in control:
            problem = problem or f"invalid: panel-open-{view} or its control was not judged"
            continue
        start_off = max(abs(a - b) for a, b in zip(run_["start"][:3], control["start"][:3]))
        end_off = max(abs(a - b) for a, b in zip(run_["end"][:3], control["end"][:3]))
        case = cases[view] = dict(start_off_px=start_off, end_off_px=end_off,
                                  server_areas=[len(run_.get("server_areas", [])), len(control.get("server_areas", []))])
        if start_off > FIXED:
            problem = problem or (f"invalid: panel-open-{view} started {start_off:.1f} px from its control's start: "
                                  f"{run_['start']} against {control['start']}")
        elif end_off > TOLERANCE:
            problem = problem or (f"panel-open-{view} landed {end_off:.1f} px from where its control's Cmd+B "
                                  f"lands: {run_['end']} against {control['end']}")
        elif case["server_areas"][0] > case["server_areas"][1]:
            problem = problem or (f"panel-open-{view}: the server's area took {case['server_areas'][0] - 1} values, "
                                  f"its control's {case['server_areas'][1] - 1}")
        else:
            for key, grids in run_.get("grids", {}).items():
                ref = control.get("grids", {}).get(key)
                if ref is not None and len(grids) > len(ref):
                    problem = problem or (f"panel-open-{view}: {key}'s PTY grid took {len(grids) - 1} sizes, "
                                          f"its control's {len(ref) - 1}")
    return problem, cases


def judge_phase(meta, frames, boxes, hidden_box, center=None, control=None, burst=None, world_holds=False):
    """(problem or None, metrics) for one toggle. `hidden_box` is where the
    same sidebar's hide landed, for a reversal or a gesture; `center` is the
    image's centre in device px."""
    if any(box is None for box in boxes):
        index = next(i for i, box in enumerate(boxes) if box is None)
        if index in (0, len(boxes) - 1):
            return "invalid: the block is missing from the first or last frame", {}
        return jump(index, "no block on screen" + covered(boxes[0], frames, index), None, frames[index]), {}
    if frames[0]["frames_main"] == meta["zoomed"]:
        return f"invalid: frames_main {frames[0]['frames_main']} on the first frame", {}
    start, end = boxes[0], boxes[-1]
    metrics = dict(start=start, end=end, frames=len(frames), zoom=[b[2] / start[2] for b in boxes],
                   largest_step=max((max(abs(b[a] - p[a]) for a in (0, 1, 2)) for p, b in zip(boxes, boxes[1:])),
                                    default=0.))
    if meta.get("gesture") == "snap-leave":
        return judge_snap_leave(frames, boxes, center, metrics), metrics
    if meta.get("gesture") in ("early-pad", "early-wheel"):
        return judge_early(frames, boxes, center, metrics, meta["gesture"]), metrics
    if meta.get("gesture") in ("snap", "snap-wheel", "snap-pad"):
        return judge_snap(frames, boxes, center, metrics, control.get("zoomed") if control else None,
                          meta["gesture"]), metrics
    if meta.get("gesture") == "fold":
        problem = judge_fold(frames, metrics)
        if problem:
            return problem, metrics
    elif meta.get("gesture") in PANEL_GESTURES:
        # Then judged as Cmd+B showing the docks.
        problem = judge_panel(frames, metrics, meta["gesture"])
        if problem:
            return problem, metrics
    elif meta.get("gesture"):
        kind = meta["gesture"].removeprefix("burst-").removeprefix("six-")
        zoomed = control.get("zoomed") if control else None
        problem = judge_gesture(frames, boxes, hidden_box, center, metrics, kind, zoomed)
        if problem is None and meta["gesture"].startswith("burst-"):
            problem = judge_burst(frames, boxes, metrics, kind, burst, control, world_holds)
        if problem is None and meta["gesture"].startswith("six-"):
            problem = judge_six(frames, boxes, center, metrics, kind)
        return problem, metrics
    if meta["zoomed"]:
        for index, box in enumerate(boxes):
            for axis, label in ((0, "left"), (1, "top"), (2, "width"), (3, "height")):
                if axis >= len(box) or axis >= len(start):
                    continue
                if abs(box[axis] - start[axis]) > FIXED:
                    return jump(index, f"{label} moved {box[axis] - start[axis]:+.1f} px in the zoomed-out view",
                                box, frames[index]), metrics
        if not meta.get("gesture"):
            held = [f["frame"] for f in frames if f.get("holding") or f.get("freeze") is not None]
            metrics["held_frames"] = held
            if held:
                index = next(i for i, f in enumerate(frames) if f.get("holding") or f.get("freeze") is not None)
                return jump(index, "the zoomed-out toggle held or froze the workspace instead of sliding immediately",
                            boxes[index], frames[index]), metrics
            server_areas = runs([f.get("server_area") for f in frames if f.get("server_area") is not None])
            metrics["server_areas"] = server_areas
            if len(server_areas) > 1:
                index = next(i for i, f in enumerate(frames) if f.get("server_area") == server_areas[1])
                return jump(index, f"the server's area changed in the zoomed-out view: {server_areas}",
                            boxes[index], frames[index]), metrics
            for index, row in enumerate(frames):
                if row.get("offer_pending") or row.get("offer_ticket") is not None \
                        or row.get("layout_pending") or row.get("driven"):
                    return jump(index, f"the zoomed-out toggle requested or drove a layout reflow: {areas(row)}",
                                boxes[index], row), metrics
            metrics["grids"] = {}
            for key in frames[0].get("grids", {}):
                grids = runs([f.get("grids", {}).get(key) for f in frames if key in f.get("grids", {})])
                metrics["grids"][key] = grids
                if len(grids) > 1:
                    index = next(i for i, f in enumerate(frames) if f.get("grids", {}).get(key) == grids[1])
                    return jump(index, f"{key}'s PTY grid resized in the zoomed-out view: {grids}",
                                boxes[index], frames[index]), metrics
            resumed = next(
                ((i, f.get("ms")) for i, f in enumerate(frames[1:], 1)
                 if f.get("slide") is not None and not f.get("holding")),
                None,
            )
            metrics["resumed_ms"] = None if resumed is None else resumed[1]
            if resumed is None:
                return jump(len(frames) - 1, "the zoomed-out toggle never started a dock slide",
                            boxes[-1], frames[-1]), metrics
            index, resumed_ms = resumed
            if resumed_ms is None or resumed_ms < 0 or resumed_ms >= 50.:
                return jump(index, f"the zoomed-out dock slide started after {resumed_ms} ms (expected < 50 ms)",
                            boxes[index], frames[index]), metrics
        return None, metrics
    if meta["reverse"]:
        if hidden_box is None:
            return "invalid: no hide phase with this sidebar to compare the reversal with", metrics
        turn = next((i for i, f in enumerate(frames) if (f.get("presses") or 0) >= 2), None)
        if turn is None:
            return "invalid: Cmd+B was not pressed again mid-slide", metrics
        metrics["reversed_at"] = turn
        # The press comes at the end of frame `turn`'s interval: until then the
        # slide kept hiding, so that frame still belongs to the way out.
        far, legs = hidden_box, ((1, turn + 1, hidden_box), (turn + 1, len(boxes), start))
        part_way = [frames[i]["frame"] for i in range(1, turn) if edge_moving(frames[i])]
        metrics["part_way_before_reverse"] = part_way
        if not part_way:
            return (f"invalid: fixture: Cmd+B reversed on frame {turn} with no recorded frame of the edge "
                    f"part-way before it"), metrics
        if all(max(abs(boxes[i][a] - start[a]) for a in (0, 1, 2)) <= TOLERANCE for i in range(1, turn + 1)):
            return f"invalid: the block had not moved when Cmd+B reversed it (frame {turn})", metrics
        # The way out: no frame further than the slide allows toward where hiding lands.
        problem = judge_instant(frames[:turn + 1], boxes[:turn + 1], hiding=True, end=hidden_box)
        if problem:
            return problem, metrics
    else:
        far, legs = end, ((1, len(boxes), end),)
        if max(abs(end[a] - start[a]) for a in (0, 1, 2)) < MIN_TRAVEL:
            return "invalid: Main View did not move for the toggle", metrics
    for first, stop, target in legs:
        for index in range(first, stop):
            box, previous = boxes[index], boxes[index - 1]
            for axis, label in ((0, "left"), (1, "top"), (2, "width"), (3, "height")):
                if axis >= len(box) or axis >= len(start) or axis >= len(far):
                    continue
                low, high = sorted((start[axis], far[axis]))
                origin = previous[axis] if index > first else boxes[first - 1][axis]
                toward = 1 if target[axis] >= origin else -1
                if box[axis] < low - TOLERANCE or box[axis] > high + TOLERANCE \
                        or (box[axis] - previous[axis]) * toward < -TOLERANCE:
                    return jump(index, f"{label} {box[axis]:.1f} outside {start[axis]:.1f} -> {far[axis]:.1f} "
                                       f"or heading away from {target[axis]:.1f} (previous {previous[axis]:.1f})",
                                box, frames[index]), metrics
    if meta["reverse"]:
        if max(abs(end[a] - start[a]) for a in (0, 1, 2)) > TOLERANCE:
            return jump(len(boxes) - 1, f"the reversal ended at {end}, not back at {start}", end, frames[-1]), metrics
        for field in ("area", "server_area"):
            first_area, last_area = frames[0].get(field), frames[-1].get(field)
            if (first_area is not None or last_area is not None) and not same_area(first_area, last_area):
                return jump(
                    len(boxes) - 1,
                    f"the reversal ended with {field} {last_area}, not back at {first_area}",
                    end,
                    frames[-1],
                ), metrics
        return None, metrics
    # Straight Main View slide: no post-slide settle drift and at most one server_area reflow.
    settled_at = next(
        (i for i in range(1, len(frames)) if frames[i - 1].get("slide") is not None and frames[i].get("slide") is None),
        None,
    )
    if settled_at is not None:
        for index in range(settled_at, len(frames)):
            if math.hypot(boxes[index][0] - end[0], boxes[index][1] - end[1]) > TOLERANCE:
                return jump(index, f"pane drifted after docks stopped sliding ({boxes[index]} vs {end})",
                            boxes[index], frames[index]), metrics
    server_areas = runs([f.get("server_area") for f in frames if f.get("server_area") is not None])
    if len(server_areas) > 2:
        index = next(i for i, f in enumerate(frames) if f.get("server_area") == server_areas[2])
        return jump(index, f"server_area reflowed {len(server_areas) - 1} times during Main View slide: {server_areas}",
                    boxes[index], frames[index]), metrics
    # Agents opened by its menu action slides in with the docks as they land.
    insets = frames[-1].get("shown_insets") if meta.get("gesture") in PANEL_GESTURES else None
    return judge_instant(frames, boxes, hiding=not meta["hidden"], insets=insets), metrics


def remote_pane(frames, index):
    """The pane's device rect in the image of row `index`: as drawn
    (`drawn`), else as the next row reads it (rows are read before their draw)."""
    drawn = (frames[index].get("drawn") or {}).get("panes") or {}
    if drawn:
        return next(iter(drawn.values()))
    return frames[min(index + 1, len(frames) - 1)].get("pane")


def judge_remote(folder, record, launch):
    """Rules 15 and 16: (problem or None, metrics). A problem starting
    "invalid:" means the run cannot be judged; any other fails it. The Main
    View phases and each input phase are judged on their own, so a failure
    in one leaves the others' verdicts in `metrics` (`main_problem`, and
    `inputs[name]["problem"]`)."""
    problem, metrics = judge_remote_main(folder, record, launch)
    metrics["main_problem"] = problem
    path = folder / "remote.json"
    if not path.exists():
        return problem, metrics
    inputs = judge_remote_inputs(folder, record, json.loads(path.read_text()), launch["remote"]["area"], metrics)
    return problem or inputs, metrics


def judge_remote_main(folder, record, launch):
    """Rule 15 on the Main View phases."""
    path = folder / "remote.json"
    if not path.exists():
        return "invalid: rule 15 without remote.json", {}
    seen = json.loads(path.read_text())
    area = launch["remote"]["area"]
    # Until the owner went quiet for the accepted claim, which judges what follows.
    owner = [entry for entry in seen["log"] if "error" not in entry
             and (seen.get("quiet_at") is None or entry["wall"] < seen["quiet_at"])]
    metrics = dict(owner_changes=len(owner), owner_errors=[e["error"] for e in seen["log"] if "error" in e], phases={})
    if seen.get("closed") or not seen.get("stopped"):
        return f"invalid: the owner client ended early: {seen.get('closed') or 'its reader did not stop'}", metrics
    if not owner:
        return "invalid: the owner client logged nothing", metrics
    lost = next((entry for entry in owner if entry["role"] != "self"), None)
    if lost:
        return f"the owner client lost the area (role {lost['role']}) while active: {lost}", metrics
    moved = next((entry for entry in owner if not same_area(entry["area"], area)), None)
    if moved:
        return f"the owner client saw the area change from {area}: {moved}", metrics
    if any(entry["grid"] != owner[0]["grid"] for entry in owner):
        return f"the owner client saw the PTY grid change: {[entry['grid'] for entry in owner]}", metrics
    grids = None
    for meta in record["phases"][:REMOTE_PHASES]:
        name = meta["name"]
        frames = [f for f in record["frames"] if f["phase"] == name]
        if len(frames) < 2:
            return f"invalid: {name} recorded {len(frames)} frames", metrics
        grids = grids or frames[0].get("grids")
        # The area stays the claimed one, on every row and every drawn image.
        for index, row in enumerate(frames):
            for where, state in (("row", row), ("drawn", row.get("drawn"))):
                if not state:
                    continue
                if state.get("size_owner") != "other":
                    return (f"{name} frame {row['frame']} ({where}): size_owner {state.get('size_owner')}, "
                            f"not other"), metrics
                for key in ("area", "server_area"):
                    if not same_area(state.get(key), area):
                        return f"{name} frame {row['frame']} ({where}): {key} {state.get(key)}, not {area}", metrics
            if row.get("driven"):
                return f"{name} frame {row['frame']}: the app drives the area another client owns", metrics
            if row.get("grids") != grids:
                return f"{name} frame {row['frame']}: PTY grids {row.get('grids')}, not {grids}", metrics
        # Both rests show Main View's letterbox fit.
        for index in (0, len(frames) - 1):
            row = frames[index]
            projection, fit = row.get("projection"), row.get("main_fit")
            if not projection or not fit:
                return f"invalid: {name} frame {row['frame']} records no projection or Main View fit", metrics
            if abs(projection[0] - fit[0]) > REMOTE_FIT_SCALE * fit[0] \
                    or max(abs(projection[1] - fit[1]), abs(projection[2] - fit[2])) > REMOTE_FIT_PX:
                return (f"{name} frame {row['frame']} rests at projection {projection}, not Main View's "
                        f"letterbox fit {fit}"), metrics
        # Every image places the block where the projection drawn for it does:
        # its edges scale with the drawn pane from frame 0's.
        boxes = [block(folder, f["image"]) for f in frames]
        panes = [remote_pane(frames, index) for index in range(len(frames))]
        if boxes[0] is None or boxes[-1] is None or panes[0] is None or panes[-1] is None:
            return f"invalid: {name}: no block or pane at a rest", metrics
        start, origin = boxes[0], panes[0]

        def edges(box):
            return [box[0], box[1], box[0] + box[2], box[1] + box[3]]

        def placed(pane):
            kx, ky = pane[2] / origin[2], pane[3] / origin[3]
            first = edges(start)
            return [pane[0] + (first[0] - origin[0]) * kx, pane[1] + (first[1] - origin[1]) * ky,
                    pane[0] + (first[2] - origin[0]) * kx, pane[1] + (first[3] - origin[1]) * ky]

        expected, worst, held = None, (0., None), 0
        for index, (row, box, pane) in enumerate(zip(frames, boxes, panes)):
            frozen = expected is not None and row.get("holding") and row.get("freeze") is True
            if frozen:
                held += 1
            elif pane is None:
                return f"invalid: {name} frame {row['frame']} records no pane", metrics
            else:
                expected = placed(pane)
            if box is None:
                continue
            error = [b - e for b, e in zip(edges(box), expected)]
            off = max(abs(e) for e in error)
            if off > worst[0]:
                worst = (off, row["frame"])
            if off > REMOTE_PLACE_PX:
                # One edge of an axis off but not the other: that axis scaled.
                wrong = [abs(e) > REMOTE_PLACE_PX for e in error]
                what = "stretched against" if wrong[0] != wrong[2] or wrong[1] != wrong[3] else "off"
                return (f"{name} frame {row['frame']}: the block's left, top, right and bottom "
                        f"{[round(v, 1) for v in edges(box)]} are {what} where its projection places them, "
                        f"{[round(v, 1) for v in expected]} (off {[round(e, 1) for e in error]} px)"), metrics
        metrics["phases"][name] = dict(largest_off_px=round(worst[0], 2), at_frame=worst[1], held_frames=held,
                                       scale_change=panes[-1][2] / panes[0][2])
    return None, metrics


# Rule 16 (`--remote-owner`'s inputs after Cmd+B): device px a drawn pane may
# sit off a zoom about the pointer or the pan's delta, the relative scale its
# width and height may disagree by, and the least zoom a notch must make.
REMOTE_MOVE_PX = 1.
REMOTE_SAME_K = .002
REMOTE_MIN_ZOOM = .02
# terminal_bench/workspace/dock_toggle.rs REMOTE_PAN, logical px.
REMOTE_PAN = (40., 30.)


def judge_remote_inputs(folder, record, seen, area, metrics):
    """Rule 16: the four inputs after a Cmd+B that hides the docks. Each
    phase's rows up to the input keep the claimed area and role; the input's
    own rule follows. Returns the problem or None; adds `inputs` to metrics."""
    metrics["inputs"] = {}
    first = None
    for meta in record["phases"]:
        kind = meta.get("gesture") or ""
        if not kind.startswith("remote-"):
            continue
        name = meta["name"]
        problem, case = judge_remote_input(folder, name, kind, record, seen, area)
        metrics["inputs"][name] = dict(case, problem=problem)
        first = first or problem
    return first


def judge_remote_input(folder, name, kind, record, seen, area):
    """One rule 16 phase: (problem or None, case)."""
    rows = [f for f in record["frames"] if f["phase"] == name]
    start = next((i for i, row in enumerate(rows) if row.get("gesture_at") is not None), None)
    if start is None or start == 0:
        return f"invalid: {name}: the input was not sent after the slide landed", {}
    for row in rows[:start]:
        problem = remote_kept(name, row, area)
        if problem:
            return problem, {}
    problem = remote_still(name, rows, start)
    if problem:
        return problem, {}
    judge = {"remote-claim-refused": judge_claim_refused, "remote-zoom": judge_remote_zoom,
             "remote-pan": judge_remote_pan, "remote-claim-accepted": judge_claim_accepted}[kind]
    problem, case = judge(folder, name, rows[start - 1], rows[start:], seen, area)
    # Apart from the geometry: the typing effects that move a pane stayed off.
    case["typing_problem"] = remote_typing_off(name, rows)
    return problem or case["typing_problem"], case


def remote_still(name, rows, start):
    """The REMOTE_STILL drawn frames before the input each repeat the one
    before them (pane and projection): the input started from a view at rest.
    GPUI may draw the slide's last step on its own between bench frames
    (gpremote3 flat-2d remote-zoom: frame 7 drew the docks 22.5 px from their
    end, frame 8 sent the notch)."""
    if start < REMOTE_STILL + 1:
        return f"invalid: {name}: the input went out {start} frames after Cmd+B, before {REMOTE_STILL} still frames"
    for before, after in zip(rows[start - REMOTE_STILL - 1:start - 1], rows[start - REMOTE_STILL:start]):
        drawn = [(drawn_pane(row), (row.get("drawn") or {}).get("projection")) for row in (before, after)]
        if any(pane is None or projection is None for pane, projection in drawn):
            return f"invalid: {name} frame {after['frame']} records no drawn pane or projection"
        (a, pa), (b, pb) = drawn
        if max(abs(x - y) for x, y in zip(list(a) + list(pa), list(b) + list(pb))) > REMOTE_STILL_PX:
            return (f"invalid: {name}: the input went out before the view came to rest (frame {after['frame']} drew "
                    f"pane {[round(v, 1) for v in b]} at {[round(v, 3) for v in pb]} after "
                    f"{[round(v, 1) for v in a]} at {[round(v, 3) for v in pa]})")
    return None


def remote_typing_off(name, rows):
    """Every row reports no REMOTE_TYPING_FX still on (`typing_fx`) and no
    saddle bend (`curvature`): flat-3d's typing saddle warps the wall
    without moving the pane (gpremote4 flat-3d remote-claim-refused: the
    block 9 px right, as 1.5° eased in by `typing_weight`)."""
    for row in rows:
        if "typing_fx" not in row or "curvature" not in row:
            return f"invalid: {name} frame {row['frame']} does not report its typing effects (typing_fx, curvature)"
        if row["typing_fx"]:
            return f"{name} frame {row['frame']}: typing effects {row['typing_fx']} on, though client.toml disabled them"
        if row["curvature"]:
            return f"{name} frame {row['frame']}: the wall bends {row['curvature']:.5f} rad, though sheet.curvature is off"
    return None


def input_pane(rest):
    """The pane as the input found it: the last still frame's drawn pane
    (`remote_still`)."""
    return drawn_pane(rest)


def remote_kept(name, row, area):
    """The row and its drawn image keep the claimed area, letterboxed by a
    non-owner with no offer of its own; else what differs."""
    for where, state in (("row", row), ("drawn", row.get("drawn"))):
        if not state:
            continue
        if state.get("size_owner") != "other":
            return f"{name} frame {row['frame']} ({where}): size_owner {state.get('size_owner')}, not other"
        for key in ("area", "server_area"):
            if not same_area(state.get(key), area):
                return f"{name} frame {row['frame']} ({where}): {key} {state.get(key)}, not {area}"
    if row.get("driven"):
        return f"{name} frame {row['frame']}: the app drives the area another client owns"
    return None


def drawn_pane(row):
    panes = (row.get("drawn") or {}).get("panes") or {}
    return next(iter(panes.values()), None)


def offers(rows):
    return any(row.get("offer_pending") or (row.get("drawn") or {}).get("offer_pending") for row in rows)


def judge_claim_refused(folder, name, rest, rows, seen, area):
    """A key press while the owner is active: its claim goes out and is
    refused, and nothing on screen moves: every row and drawn image keeps
    the claimed area (never the one this window offered) and the pane and
    block where the landed frame drew them."""
    case = dict(offer_seen=offers(rows), frames=len(rows))
    if not case["offer_seen"]:
        return f"invalid: {name}: the key press sent no claim (no offer pending on any frame)", case
    pane, box = input_pane(rest), block(folder, rest["image"])
    if pane is None or box is None:
        return f"invalid: {name}: no pane or block as the key press went out", case
    for row in rows:
        problem = remote_kept(name, row, area)
        if problem:
            return problem, case
        now = drawn_pane(row)
        if now is None or max(abs(a - b) for a, b in zip(now, pane)) > REMOTE_MOVE_PX:
            return f"{name} frame {row['frame']}: the pane moved from {pane} to {now} for a refused claim", case
        shown = block(folder, row["image"])
        if shown is None or max(abs(a - b) for a, b in zip(shown, box)) > REMOTE_PLACE_PX:
            return f"{name} frame {row['frame']}: the block moved from {box} to {shown} for a refused claim", case
    return remote_placed(folder, name, rest, rows, case)


def judge_remote_zoom(folder, name, rest, rows, seen, area):
    """One Cmd+wheel notch at the window's centre: the area and role stay,
    no claim goes out, and every drawn pane is the landed one zoomed about
    that centre by one scale, the scale heading one way only. The block sits
    where each frame's pane places it."""
    case = dict(frames=len(rows))
    if offers(rows):
        return f"{name}: a zoom sent a claim", case
    dispatch = rows[0].get("dispatch") or {}
    if dispatch.get("propagate"):
        return f"invalid: {name}: no handler took the Cmd+wheel notch ({dispatch})", case
    pane = input_pane(rest)
    if pane is None:
        return f"invalid: {name}: no pane as the notch went out", case
    with Image.open(folder / rest["image"]) as shot:
        cx, cy = shot.width / 2, shot.height / 2
    scales = []
    for row in rows:
        problem = remote_kept(name, row, area)
        if problem:
            return problem, case
        now = drawn_pane(row)
        kx, ky = now[2] / pane[2], now[3] / pane[3]
        expected = [cx + (pane[0] - cx) * kx, cy + (pane[1] - cy) * kx]
        if abs(kx - ky) > REMOTE_SAME_K or max(abs(now[0] - expected[0]), abs(now[1] - expected[1])) > REMOTE_MOVE_PX:
            return (f"{name} frame {row['frame']}: the pane {[round(v, 1) for v in now]} is no zoom about the "
                    f"pointer ({cx:.0f}, {cy:.0f}) of {[round(v, 1) for v in pane]} (scales {kx:.4f}, {ky:.4f})"), case
        scales.append(kx)
    case["scales"] = [round(k, 4) for k in scales]
    if abs(scales[-1] - 1) < REMOTE_MIN_ZOOM:
        return f"invalid: {name}: the notch did not zoom (or the detent took it back): scales {case['scales']}", case
    toward = 1 if scales[-1] > 1 else -1
    steps = [b - a for a, b in zip([1.] + scales, scales)]
    if any(step * toward < -REMOTE_SAME_K for step in steps):
        return f"{name}: the zoom turned back: scales {case['scales']}", case
    return remote_placed(folder, name, rest, rows, case)


def judge_remote_pan(folder, name, rest, rows, seen, area):
    """A drag pan by REMOTE_PAN: the area and role stay, no claim goes out,
    and every drawn pane is the landed one moved by exactly the pan, its size
    unchanged. The block sits where each frame's pane places it."""
    case = dict(frames=len(rows))
    if offers(rows):
        return f"{name}: a pan sent a claim", case
    pane = input_pane(rest)
    if pane is None:
        return f"invalid: {name}: no pane as the pan went out", case
    dispatch = rows[0].get("dispatch") or {}
    detent = dispatch.get("detent") or {}
    if "gap" not in detent or "band" not in detent:
        return f"invalid: {name}: the bench recorded no detent after the drag ({dispatch})", case
    case["detent"] = dict(gap=detent["gap"], band=detent["band"], frames_main=dispatch.get("frames_main"))
    if detent["gap"] <= detent["band"] or dispatch.get("frames_main"):
        return (f"invalid: {name}: the drag stayed in Main View's detent band (gap {detent['gap']:.1f} <= "
                f"{detent['band']:.1f} px, frames_main {dispatch.get('frames_main')})"), case
    device = rest.get("device") or 1.
    delta = (REMOTE_PAN[0] * device, REMOTE_PAN[1] * device)
    for row in rows:
        problem = remote_kept(name, row, area)
        if problem:
            return problem, case
        now = drawn_pane(row)
        if all(abs(a - b) <= REMOTE_MOVE_PX for a, b in zip(now, pane)):
            return f"invalid: {name} frame {row['frame']}: the pane did not move (the detent kept Main View)", case
        moved = [now[0] - pane[0], now[1] - pane[1]]
        if max(abs(moved[0] - delta[0]), abs(moved[1] - delta[1]), abs(now[2] - pane[2]), abs(now[3] - pane[3])) \
                > REMOTE_MOVE_PX:
            return (f"{name} frame {row['frame']}: the pane moved by {[round(v, 1) for v in moved]} and sized "
                    f"{[round(now[2], 1), round(now[3], 1)]}, not by the pan's {list(delta)} at "
                    f"{[round(pane[2], 1), round(pane[3], 1)]}"), case
    return remote_placed(folder, name, rest, rows, case)


def remote_placed(folder, name, rest, rows, case):
    """Rule 15's placement from the landed frame: the block's edges scale
    with each drawn pane."""
    start, origin = block(folder, rest["image"]), drawn_pane(rest)
    if start is None or origin is None:
        return f"invalid: {name}: no block or pane on the landed frame", case
    first = [start[0], start[1], start[0] + start[2], start[1] + start[3]]
    for row in rows:
        box, pane = block(folder, row["image"]), drawn_pane(row)
        if box is None:
            return f"{name} frame {row['frame']}: no block on screen", case
        kx, ky = pane[2] / origin[2], pane[3] / origin[3]
        expected = [pane[0] + (first[0] - origin[0]) * kx, pane[1] + (first[1] - origin[1]) * ky,
                    pane[0] + (first[2] - origin[0]) * kx, pane[1] + (first[3] - origin[1]) * ky]
        edges = [box[0], box[1], box[0] + box[2], box[1] + box[3]]
        error = [a - b for a, b in zip(edges, expected)]
        if max(abs(e) for e in error) > REMOTE_PLACE_PX:
            return (f"{name} frame {row['frame']}: the block's edges {edges} are off where its pane places them, "
                    f"{[round(v, 1) for v in expected]} (off {[round(e, 1) for e in error]} px)"), case
    return None, case


def judge_claim_accepted(folder, name, rest, rows, seen, area):
    """A key press once the owner is quiet: the claim goes out, the server
    hands this window the area once, and no frame shows an area the server
    has not confirmed (every drawn area is the server's as drawn). The area
    goes from the claimed one to this window's once and stays; the window
    ends the owner; the owner client sees the handover once."""
    case = dict(offer_seen=offers(rows), frames=len(rows))
    if seen.get("quiet_at") is None:
        return f"invalid: {name}: the owner client never went quiet", case
    if not case["offer_seen"]:
        return f"invalid: {name}: the key press sent no claim (no offer pending on any frame)", case
    after = [entry for entry in seen["log"] if "error" not in entry and entry["wall"] >= seen["quiet_at"]]
    roles = [entry["role"] for entry in after]
    case["owner_after_quiet"] = after
    if "other" not in roles:
        return f"invalid: {name}: the claim was not accepted (the owner client stayed owner: {roles})", case
    if roles[roles.index("other"):].count("self") or roles[:roles.index("other")].count("other"):
        return f"{name}: the area changed hands more than once: {roles}", case
    taken = [entry["area"] for entry in after if entry["role"] == "other"]
    new = taken[0]
    if same_area(new, area) or any(not same_area(a, new) for a in taken):
        return f"{name}: the owner client saw the area become {taken}, not one new area", case
    shown = []
    for row in [rest] + rows:
        state = row.get("drawn") or row
        if not same_area(state.get("area"), state.get("server_area")):
            return (f"{name} frame {row['frame']}: drawn at area {state.get('area')}, which the server has not "
                    f"confirmed ({state.get('server_area')})"), case
        if not shown or not same_area(shown[-1], state.get("area")):
            shown.append(state.get("area"))
    case["areas"] = shown
    if not same_area(shown[0], area) or not same_area(shown[-1], new) or len(shown) > 2:
        return f"{name}: the drawn area went {shown}, not once from {area} to {new}", case
    last = rows[-1]
    if last.get("size_owner") != "self":
        return f"{name}: the window ends with size_owner {last.get('size_owner')}, not self", case
    if block(folder, last["image"]) is None:
        return f"{name}: no block on screen at the end", case
    return None, case



def check_rule15():
    """Rule 15 on synthetic frames of a letterboxed Main View that grows as
    the docks hide, the block below the pane title: a clean toggle passes,
    as does one frame holding the capture image; a frame drawn at the old projection (snap), a block
    scaled on one axis (stretch: the width, the bottom or the top alone),
    a block under the title (its top read off the title), a rest off Main View's fit, an area or
    role change on a row, and the owner client losing the area fail; an
    owner client that ended early makes the run invalid.

        uv run --with 'Pillow>=12,<13' --with 'numpy>=2' --with websocket-client \\
          python -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_rule15()'
    """
    import copy
    import tempfile
    scales = [.5, .5, .56, .62, .68, .7, .7]
    # The pane in the area and the block in the pane, scaled with it, below
    # the title, which keeps one size on screen (`covered`: the fixture's
    # first rows, under it).
    sheet, title = (40., 20., 1200., 600.), 40.

    def pane_at(scale):
        return [300. - 400. * (scale - .5) + sheet[0] * scale, 200. + sheet[1] * scale,
                sheet[2] * scale, sheet[3] * scale]

    def block_at(pane, covered=False):
        top, bottom = (pane[1] + .05 * pane[3], pane[1] + .2 * pane[3]) if covered else \
            (pane[1] + .2 * pane[3], pane[1] + .35 * pane[3])
        top = max(top, pane[1] + title)
        return [pane[0] + 8. * pane[2] / sheet[2], top, .1 * pane[2], bottom - top]

    def image(box):
        pixels = np.zeros((900, 1600, 3), np.uint8)
        x, y, w, h = (round(v) for v in box)
        pixels[y:y + h, x:x + w] = (255, 0, 255)
        return Image.fromarray(pixels)

    def record(folder, boxes=None, rows=None):
        frames = []
        for index, scale in enumerate(scales):
            pane = pane_at(scale)
            box = (boxes or {}).get(index) or block_at(pane)
            name = f"rail-main-hide-{index:03}.png"
            image(box).save(folder / name)
            projection = [scale, 10., 20.]
            frames.append(dict(phase="rail-main-hide", frame=index, image=name, size_owner="other",
                               area=REMOTE_AREA, server_area=REMOTE_AREA, driven=False, grids={"t1": [260, 30]},
                               projection=projection, main_fit=projection, holding=False, freeze=None,
                               drawn=dict(panes={"t1": pane}, size_owner="other", area=REMOTE_AREA,
                                          server_area=REMOTE_AREA)))
        for index, change in (rows or {}).items():
            frames[index].update(change)
        return dict(phases=[dict(name="rail-main-hide")], frames=frames)

    owner = dict(area=REMOTE_AREA, closed=None, stopped=True,
                 log=[dict(role="self", area=REMOTE_AREA, grid=[260, 30], wall=0.)])
    lost = copy.deepcopy(owner)
    lost["log"].append(dict(role="other", area=REMOTE_AREA, grid=[260, 30], wall=1.))
    early = dict(owner, closed="EOFError: private connection closed")
    stale = block_at(pane_at(.5))
    wide = block_at(pane_at(.62))
    wide[2] *= 1.2
    tall = block_at(pane_at(.62))
    tall[3] += 8.
    # The top alone moves: up 6 px, the bottom where it was.
    raised = block_at(pane_at(.62))
    raised[1] -= 6.
    raised[3] += 6.
    under_title = {index: block_at(pane_at(scale), covered=True) for index, scale in enumerate(scales)}
    capture = block_at(pane_at(.56))
    cases = [
        ("clean", {}, owner, None),
        ("capture held", dict(boxes={3: capture}, rows={3: dict(holding=True, freeze=True)}), owner, None),
        ("snap", dict(boxes={3: stale}), owner, "off where"),
        ("stretch", dict(boxes={3: wide}), owner, "stretched"),
        ("vertical stretch", dict(boxes={3: tall}), owner, "stretched"),
        ("top-only movement", dict(boxes={3: raised}), owner, "stretched"),
        ("block under the title", dict(boxes=under_title), owner, "stretched"),
        ("rest off the fit", dict(rows={6: dict(main_fit=[.69, 10., 20.])}), owner, "letterbox fit"),
        ("area change", dict(rows={4: dict(area=[0, 34, 1280, 720])}), owner, "area [0, 34, 1280, 720]"),
        ("role change", dict(rows={2: dict(size_owner="self")}), owner, "size_owner self"),
        ("owner lost", {}, lost, "lost the area"),
        ("owner ended", {}, early, "invalid: the owner client ended early"),
    ]
    with tempfile.TemporaryDirectory(prefix="rule15-") as tmp:
        for name, shape, seen, expected in cases:
            folder = Path(tmp) / name.replace(" ", "-")
            folder.mkdir()
            (folder / "remote.json").write_text(json.dumps(seen))
            problem, _ = judge_remote(folder, record(folder, **shape), dict(remote=dict(area=REMOTE_AREA)))
            if expected is None:
                assert problem is None, f"{name}: {problem}"
            else:
                assert problem and expected in problem, f"{name}: {problem!r}, expected {expected!r}"
    print(f"PASS rule 15: {len(cases)} cases")


# Rule 17 (`--typing`): device px Cmd+B may add to the typing camera's own
# motion, and
# dock_toggle.rs TYPING_LEAD.
TYPING_DRIFT_PX = 1.
TYPING_LEAD_MS = 120
# `--typing-fixed-step`: the camera's clamped frame step (dock_toggle.rs
# CAMERA_STEP_MS); every typing row must add exactly it.
TYPING_STEP_MS = 50.
# Two camera times are the same step when this close (f64 sums of 50 ms).
TYPING_SAME_MS = 1e-6
# Where typing ends on the camera's clock: client.toml's default
# `idle_after` (1.5 s; the isolated config sets none). The camera's motion
# turns there (adaptive.rs `typing_portions` splits the frame that crosses
# it), so interpolating a control across it is off by up to
# |velocity change| x interval / 4 (`idle_boundary`).
TYPING_IDLE_MS = 1500.


def typing_series(record, name):
    """[(ms from the key, the five points, row)] for each drawn image of
    `name` after its key."""
    series = []
    for row in record["frames"]:
        drawn = row.get("drawn") or {}
        camera = drawn.get("typing_camera") or {}
        if row["phase"] == name and drawn.get("typing_ms") is not None and camera.get("points"):
            series.append((drawn["typing_ms"], camera["points"], row))
    return series


def clock_problem(series, name):
    """Why `series`' times cannot be compared, or None: every row names its
    clock (`typing_clock`: the camera's, or the bench's once the camera
    rests) and no row is earlier than the one before it."""
    previous = None
    for ms, _, row in series:
        clock = row["drawn"].get("typing_clock")
        if clock not in ("camera", "idle"):
            return f"invalid: {name} frame {row['frame']}: no typing_clock, so its rest is not in time order"
        if previous is not None and ms < previous:
            return f"invalid: {name} frame {row['frame']}: typing_ms goes back ({previous:.1} -> {ms:.1} ms)"
        previous = ms
    return None


def step_problem(series, name, step_ms):
    """Why `series` is not one fixed camera step a frame, or None. While the
    camera runs, each row's draw took the step the bench granted it
    (`typing_step.taken`; GPUI's own draws between hold the camera still,
    adaptive.rs `bench_clock`)."""
    for _, _, row in series:
        drawn = row["drawn"]
        step = drawn.get("typing_step_ms")
        if step is None or abs(step - step_ms) > TYPING_SAME_MS:
            return f"invalid: {name} frame {row['frame']}: the camera stepped {step} ms, not the fixed {step_ms:g} ms"
        if drawn.get("typing_clock") == "camera" and not (drawn.get("typing_step") or {}).get("taken"):
            return f"invalid: {name} frame {row['frame']}: the draw did not take its camera step ({drawn.get('typing_step')})"
    return None


def held_frames(series):
    """GPUI's own draws the bench clock held still in `series`, or None."""
    held = [(row["drawn"].get("typing_step") or {}).get("held_frames") for _, _, row in series]
    held = [h for h in held if h is not None]
    return max(held) if held else None


def started_navigated(series, name):
    """Why `series` did not start out of Main View, or None."""
    first = series[0][2] if series else None
    if first is not None and first.get("frames_main") is not False:
        return f"invalid: {name}: the key went out in Main View, not the navigated view"
    return None


def typing_weight_rise(series):
    """How far `series`' measured typing weight (`typing_camera.weight`, the
    lens's typing ease) rises above its first row: above 0 when the key
    started the typing camera, whether or not it moved the sheet."""
    weights = [(row["drawn"].get("typing_camera") or {}).get("weight") for _, _, row in series]
    weights = [w for w in weights if w is not None]
    return max(weights) - weights[0] if weights else 0.


def unsampled(series):
    """The first frame in `series` whose points are all missing, or None."""
    return next((row["frame"] for _, points, row in series if all(p is None for p in points)), None)


def straight(series, i, j, ms):
    """The points on the line through `series[i]` and `series[j]` at `ms`."""
    (a_ms, a, _), (b_ms, b, _) = series[i], series[j]
    t = (ms - a_ms) / max(b_ms - a_ms, 1e-6)
    return [None if p is None or q is None else [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
            for p, q in zip(a, b)]


def bent(series, idx, ms):
    """The points on the parabola through the three samples `idx` of
    `series` at `ms` (Lagrange): the curved decay after typing ends."""
    times = [series[i][0] for i in idx]
    weights = [math.prod((ms - times[m]) / (times[j] - times[m]) for m in range(3) if m != j) for j in range(3)]
    out = []
    for k in range(len(series[idx[0]][1])):
        points = [series[i][1][k] for i in idx]
        out.append(None if None in points else
                   [sum(w * point[d] for w, point in zip(weights, points)) for d in (0, 1)])
    return out


def points_off(a, b):
    """The farthest apart two point lists are, px (missing points skipped)."""
    return max((math.dist(p, q) for p, q in zip(a, b) if p is not None and q is not None), default=0.)


def idle_boundary(series):
    """Where typing ends in a variable-cadence control, or None if its
    typing weight never falls. The motion turns at TYPING_IDLE_MS, between
    two samples, so a straight line across them is not the camera's path.
    Valid (`valid`) when it is measured: the weight first falls across that
    interval and TYPING_IDLE_MS lies inside it, a sample before and after
    it are on the camera's clock with the weight steady or rising before
    and falling after, and the lines through the two samples on each side
    meet at the boundary within TYPING_DRIFT_PX (`continuity_px`: a jump
    there is not smoothed over). After the boundary the camera decays on a
    curve, so that side's continuity uses the parabola through the three
    samples after it (`bent`; navlive2d204's straight line through two was
    1.075 px off at the boundary, the parabola 0.116 px); the straight
    line's is kept (`continuity_linear_px`). `raw_bound_px` is the most a
    straight line across it can be off a camera that follows its clock
    exactly."""
    weights = [(row["drawn"].get("typing_camera") or {}).get("weight") for _, _, row in series]
    fall = next((i for i in range(len(series) - 1) if None not in weights[i:i + 2] and weights[i + 1] < weights[i]), None)
    if fall is None:
        return None
    at, (a_ms, b_ms) = TYPING_IDLE_MS, (series[fall][0], series[fall + 1][0])
    found = dict(index=fall, at=at, interval=[a_ms, b_ms], valid=False)
    if not a_ms <= at <= b_ms:
        return dict(found, why=f"the weight first falls between {a_ms:.1f} and {b_ms:.1f} ms, not across {at:g} ms")
    if fall < 1 or fall + 3 >= len(series):
        return dict(found, why="no second sample before, or third after, the boundary")
    side = series[fall - 1:fall + 4]
    if any(row["drawn"].get("typing_clock") != "camera" for _, _, row in side):
        return dict(found, why="a sample next to the boundary is not on the camera's clock")
    if any(b - a <= TYPING_SAME_MS for (a, _, _), (b, _, _) in zip(side, side[1:])):
        return dict(found, why="two samples next to the boundary share a time")
    near = weights[fall - 1:fall + 4]
    if None in near or near[0] > near[1] or not near[2] > near[3] > near[4]:
        return dict(found, why=f"the weight does not hold then keep falling either side: {near}")
    left = straight(series, fall - 1, fall, at)
    continuity = points_off(left, bent(series, (fall + 1, fall + 2, fall + 3), at))
    found["continuity_linear_px"] = points_off(left, straight(series, fall + 1, fall + 2, at))
    turn = 0.
    for k in range(len(series[fall][1])):
        p0, p1, q0, q1 = (series[i][1][k] for i in (fall - 1, fall, fall + 1, fall + 2))
        if None in (p0, p1, q0, q1):
            continue
        before = [(p1[d] - p0[d]) / max(series[fall][0] - series[fall - 1][0], 1e-6) for d in (0, 1)]
        after = [(q1[d] - q0[d]) / max(series[fall + 2][0] - series[fall + 1][0], 1e-6) for d in (0, 1)]
        turn = max(turn, math.dist(before, after) * 1000.)
    found.update(continuity_px=continuity, turn_px_per_s=turn, raw_bound_px=turn * (b_ms - a_ms) / 4000.)
    if continuity > TYPING_DRIFT_PX:
        return dict(found, why=f"the camera jumps {continuity:.3f} px at the boundary")
    return dict(found, valid=True)


def series_at(series, ms):
    """The points `series` shows at `ms`, linear between its two nearest
    samples; None outside its first and last (never extrapolated)."""
    if not series or ms < series[0][0] or ms > series[-1][0]:
        return None
    for (a_ms, a, _), (b_ms, b, _) in zip(series, series[1:]):
        if a_ms <= ms <= b_ms:
            t = (ms - a_ms) / max(b_ms - a_ms, 1e-6)
            return [None if p is None or q is None else [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
                    for p, q in zip(a, b)]
    return series[-1][1]


def typing_gap(control, run, exact=False, boundary=None):
    """How far `run` strays from `control` at the same time from the key:
    dict(px, ms, frame, compared, outside, unpaired, piecewise). `exact`
    (fixed steps): each run row is compared with the control row at its own
    camera time, never between two; a run row inside the control with none
    is unpaired. A valid `boundary` (`idle_boundary` of `control`): a run row
    inside its interval is compared with the control's own side of the
    boundary, the curve its continuity was measured on: before it the line
    through the two samples there, after it the parabola through the three
    (`piecewise` counts them)."""
    worst = dict(px=0., ms=None, frame=None, compared=0, outside=0, unpaired=0, piecewise=0)
    for ms, points, row in run:
        expected = series_at(control, ms)
        if expected is None:
            worst["outside"] += 1
            continue
        if not exact and boundary and boundary.get("valid") and boundary["interval"][0] < ms < boundary["interval"][1]:
            i = boundary["index"]
            expected = straight(control, i - 1, i, ms) if ms <= boundary["at"] else bent(control, (i + 1, i + 2, i + 3), ms)
            worst["piecewise"] += 1
        if exact:
            expected = next((p for c_ms, p, _ in control if abs(c_ms - ms) <= TYPING_SAME_MS), None)
            if expected is None:
                worst["unpaired"] += 1
                continue
        worst["compared"] += 1
        px = max((math.dist(p, q) for p, q in zip(points, expected) if p is not None and q is not None), default=0.)
        if px > worst["px"]:
            worst.update(px=px, ms=ms, frame=row["frame"])
    return worst


def typing_motion(series):
    """The farthest a series' points move from its first sample, px."""
    if not series:
        return 0.
    first = series[0][1]
    return max((math.dist(p, q) for _, points, _ in series for p, q in zip(points, first)
                if p is not None and q is not None), default=0.)


def judge_typing(record, typing=None):
    """Rule 17: (problem or None, cases by direction). `typing` is
    launch.json's: with `fixed_step_ms` the runs are paired on identical
    camera steps; with `navigated` every phase starts out of Main View."""
    typing = typing or {}
    step_ms = typing.get("fixed_step_ms")
    cases, first = {}, None
    for direction in ("hide", "show"):
        controls = [typing_series(record, f"typing-control-{direction}-{n}") for n in (1, 2)]
        name = f"typing-main-{direction}"
        run = typing_series(record, name)
        case = dict(frames=[len(c) for c in controls] + [len(run)], motion_px=round(typing_motion(controls[1]), 3))
        problem = None
        if not all(controls) or not run:
            problem = f"invalid: {name}: a typing phase drew no frame after its key ({case['frames']})"
        else:
            exact = step_ms is not None
            # Variable cadence: each control's turn where typing ends,
            # measured; the raw straight-line comparison is kept beside it.
            bounds = [None if exact else idle_boundary(control) for control in controls]
            raw = dict(repeat=typing_gap(controls[0], controls[1], exact=exact),
                       gap=typing_gap(controls[1], run, exact=exact))
            repeat = typing_gap(controls[0], controls[1], exact=exact, boundary=bounds[0])
            gap = typing_gap(controls[1], run, exact=exact, boundary=bounds[1])
            case.update(repeat=repeat, gap=gap, raw=raw, idle_boundary=bounds)
            press = next((row for _, _, row in run if row.get("presses")), None)
            if press is not None:
                case["press"] = dict(frame=press["frame"], ms=(press.get("drawn") or {}).get("typing_ms"))
            worst = next((row for _, _, row in run if row["frame"] == gap["frame"]), None)
            if worst is not None:
                case["worst_row"] = {key: worst.get(key) for key in ("insets", "shown_insets", "area", "server_area",
                                                                     "slide", "layout_pending")}
            names = (f"typing-control-{direction}-1", f"typing-control-{direction}-2", name)
            clock = next((p for p in (clock_problem(series, series_name)
                                      for series_name, series in zip(names, controls + [run])) if p), None)
            blank = next(((series_name, frame) for series_name, series in zip(names, controls + [run])
                          if (frame := unsampled(series)) is not None), None)
            # Still points are a result only if the typing camera ran.
            rises = [typing_weight_rise(series) for series in controls + [run]]
            case["weight_rise"] = [round(rise, 3) for rise in rises]
            if step_ms is not None:
                case["held_frames"] = [held_frames(series) for series in controls + [run]]
            idle = next((series_name for series_name, rise in zip(names, rises) if rise <= 0), None)
            press_ms = press and (press.get("drawn") or {}).get("typing_ms")
            stepped = step_ms is not None and next(
                (p for p in (step_problem(series, series_name, step_ms)
                             for series_name, series in zip(names, controls + [run])) if p), None)
            navigated = typing.get("navigated") and next(
                (p for p in (started_navigated(series, series_name)
                             for series_name, series in zip(names, controls + [run])) if p), None)
            unpaired = next((f"invalid: {label}: {g['unpaired']} frames have no control frame at their camera step"
                             for label, g in ((f"typing-control-{direction}-2", repeat), (name, gap))
                             if g["unpaired"]), None)
            if clock is not None:
                problem = clock
            elif stepped:
                problem = stepped
            elif unpaired:
                problem = unpaired
            elif navigated:
                problem = navigated
            elif idle is not None:
                problem = f"invalid: {idle}: the typing weight never rose, so the key never started the typing camera"
            elif press_ms is not None and press_ms < TYPING_LEAD_MS:
                problem = (f"invalid: {name}: Cmd+B drew at {press_ms:.1f} ms on the typing clock, "
                           f"before its {TYPING_LEAD_MS} ms lead")
            elif blank is not None:
                problem = f"invalid: {blank[0]} frame {blank[1]}: the paint recorded no wall to sample"
            elif repeat["compared"] == 0:
                problem = f"invalid: {direction}: the two typing controls share no time from the key"
            elif repeat["px"] > TYPING_DRIFT_PX:
                problem = (f"invalid: {direction}: the typing camera does not repeat within {TYPING_DRIFT_PX} px "
                           f"without Cmd+B ({repeat['px']:.3f} px at {repeat['ms']:.0f} ms)")
            elif press is None:
                problem = f"invalid: {name}: Cmd+B never went out"
            elif gap["compared"] < len(run) / 2:
                problem = f"invalid: {name}: {gap['outside']} of {len(run)} frames fall outside the control's samples"
            elif gap["px"] > TYPING_DRIFT_PX:
                problem = (f"{name} frame {gap['frame']}: Cmd+B adds {gap['px']:.3f} px to the typing camera's own "
                           f"motion at {gap['ms']:.0f} ms from the key (limit {TYPING_DRIFT_PX}, repeat "
                           f"{repeat['px']:.3f} px)")
        case["problem"] = problem
        cases[direction] = case
        first = first or problem
    return first, cases


FRESH_PHASES = ("typing-fresh-hide", "typing-fresh-show")
HOLD_FIELDS = ("key", "pane", "tab", "sheet", "navigation")


def drawn_hold(row):
    """The frame hold as the row's own draw decided it, or None."""
    return ((row.get("drawn") or {}).get("typing_camera") or {}).get("hold")


def hold_events(rows):
    """Each drawn row where the typing frame hold began or ended, and why:
    a slide or a dock change began it; another key, pane, tab, sheet or
    navigation than the held frame's, a hidden cursor, or else the end of
    typing ended it (`hold_typing_frame`)."""
    events, previous = [], None
    for row in rows:
        hold = drawn_hold(row)
        if hold is None:
            continue
        if previous is not None and bool(hold.get("holding")) != bool(previous.get("holding")):
            if hold.get("holding"):
                why = "slide" if row.get("slide") is not None else "docks changed"
            else:
                held, now = previous.get("held") or {}, hold.get("context")
                changed = [field for field in HOLD_FIELDS if now is not None and now.get(field) != held.get(field)]
                why = ("no typing frame" if now is None else "+".join(changed) if changed
                       else "cursor hidden" if hold.get("cursor_hidden") else "typing ended")
            events.append(dict(frame=row["frame"], began=bool(hold.get("holding")), why=why))
        previous = hold
    return events


# dock_toggle.rs FRESH_QUIET: rows settled after the slide before the fresh key.
FRESH_QUIET = 2


def fresh_too_early(rows, fresh):
    """Why the fresh key at `rows[fresh]` did not follow a landed slide, or
    None: a row after Cmd+B's must show the slide, and the last FRESH_QUIET
    rows up to the key's none (no slide, freeze or pending layout)."""
    press = next(i for i, row in enumerate(rows) if row.get("presses"))
    if fresh <= press:
        return "the fresh key went out with Cmd+B, before any slide"
    if not any(row.get("slide") is not None for row in rows[press + 1:fresh + 1]):
        return "no row after Cmd+B shows the slide before the fresh key"
    settled = rows[max(fresh + 1 - FRESH_QUIET, press + 1):fresh + 1]
    if len(settled) < FRESH_QUIET or any(row.get("slide") is not None or row.get("freeze") is not None
                                         or row.get("layout_pending") for row in settled):
        return f"the slide had not settled for {FRESH_QUIET} rows before the fresh key"
    return None


def judge_fresh(record):
    """(problem or None, cases): rule 20 for each fresh phase. None and no
    cases when the record has none."""
    names = [meta["name"] for meta in record["phases"] if meta["name"] in FRESH_PHASES]
    cases, first = {}, None
    for name in names:
        rows = [row for row in record["frames"] if row["phase"] == name]
        fresh = next((i for i, row in enumerate(rows) if row.get("fresh_key")), None)
        case = dict(holds=hold_events(rows))
        problem = None
        if fresh is None:
            problem = f"invalid: {name}: no fresh key went out"
        elif not rows[fresh]["fresh_key"].get("sent"):
            problem = (f"invalid: {name}: the slide had not landed {rows[fresh]['fresh_key'].get('typing_ms')} ms "
                       f"from the key, too late to type into the hold")
        elif not any(row.get("presses") for row in rows[:fresh + 1]):
            problem = f"invalid: {name}: Cmd+B never went out"
        elif (early := fresh_too_early(rows, fresh)) is not None:
            problem = f"invalid: {name} frame {rows[fresh]['frame']}: {early}"
        else:
            row = rows[fresh]
            before = (row.get("typing_camera") or {}).get("hold") or {}
            after = drawn_hold(row) or {}
            case.update(frame=row["frame"], typing_ms=row["fresh_key"].get("typing_ms"),
                        before=dict(holding=before.get("holding"), key=(before.get("held") or {}).get("key")),
                        after=dict(holding=after.get("holding"), key=(after.get("context") or {}).get("key")))
            again = next((r["frame"] for r in rows[fresh + 1:] if (drawn_hold(r) or {}).get("holding")), None)
            if not before.get("holding"):
                ended = [e for e in case["holds"] if e["frame"] < row["frame"]]
                problem = (f"invalid: {name}: the hold was not on as the fresh key went out "
                           f"(frame {row['frame']}; before it: {ended or 'no hold began'})")
            elif not after.get("context"):
                problem = f"invalid: {name} frame {row['frame']}: the fresh key's draw recorded no hold decision"
            elif after["context"].get("key") == (before.get("held") or {}).get("key"):
                problem = f"invalid: {name} frame {row['frame']}: the fresh key never reached the camera (same key)"
            elif after.get("holding"):
                problem = f"{name} frame {row['frame']}: the fresh key's frame still holds the frame from before Cmd+B"
            elif again is not None:
                problem = f"{name} frame {again}: a hold began again after the fresh key, with no Cmd+B"
        case["problem"] = problem
        cases[name] = case
        first = first or problem
    return first, cases


def check_rule20():
    """Rule 20 on synthetic rows: a fresh key that ends the hold passes; a
    frame still held after it, or held again later, fails; no fresh key, one
    too late, no Cmd+B, no hold on at the key and a key that never reached
    the camera are invalid. A record without fresh phases is not judged.
    `hold_events` names why each hold began or ended.

        python3 -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_rule20()'
    """
    import copy

    def context(key, nav=1.):
        return dict(key=key, pane=1, tab=1, sheet=[800., 500.], navigation=[nav, 0., 0.])

    def hold(holding, key, held_key=None, hidden=False):
        return dict(holding=holding, cursor_hidden=hidden, context=context(key),
                    held=context(held_key) if holding else None, last=None if holding else context(key))

    def phase(name="typing-fresh-hide"):
        # Key 1 on frame 1, Cmd+B on 3 (slide 3..5), the fresh key (2) on 7.
        rows, shown = [], None
        for i in range(12):
            key = 2 if i >= 7 else 1
            holding = 3 <= i < 7
            drawn = dict(typing_camera=dict(hold=hold(holding, key, 1)))
            rows.append(dict(phase=name, frame=i, presses=int(i >= 3), slide=[1., 0., 0., 0.] if 3 <= i < 6 else None,
                             typing_camera=dict(hold=shown or hold(False, 1)), drawn=drawn))
            shown = drawn["typing_camera"]["hold"]
        rows[7]["fresh_key"] = dict(sent=True, typing_ms=700.)
        return rows

    def record(rows, names=FRESH_PHASES[:1]):
        return dict(phases=[dict(name=n) for n in ("typing-main-show", *names)], frames=rows)

    clean = phase()
    problem, cases = judge_fresh(record(clean))
    assert problem is None, problem
    assert [(e["frame"], e["began"], e["why"]) for e in cases["typing-fresh-hide"]["holds"]] == \
        [(3, True, "slide"), (7, False, "key")], cases
    count = 1

    def edited(edit):
        rows = copy.deepcopy(clean)
        edit(rows)
        return judge_fresh(record(rows))[0]

    def still_held(rows):
        rows[7]["drawn"]["typing_camera"]["hold"] = hold(True, 2, 1)

    def held_again(rows):
        rows[9]["drawn"]["typing_camera"]["hold"] = hold(True, 2, 2)

    def no_fresh(rows):
        del rows[7]["fresh_key"]

    def late(rows):
        rows[7]["fresh_key"] = dict(sent=False, typing_ms=1350.)

    def no_press(rows):
        for row in rows:
            row["presses"] = 0

    def not_held(rows):
        for row in rows:
            for hold_ in (row["typing_camera"]["hold"], row["drawn"]["typing_camera"]["hold"]):
                hold_.update(holding=False, held=None)

    def same_key(rows):
        rows[7]["drawn"]["typing_camera"]["hold"] = hold(False, 1)

    def with_press(rows):
        """navlive2d200: the fresh key on Cmd+B's own row, the slide only next."""
        for row in rows:
            row["presses"] = int(row["frame"] >= 7)
            row["slide"] = [1., 0., 0., 0.] if 8 <= row["frame"] < 10 else None

    def unsettled(rows):
        rows[6]["slide"] = [1., 0., 0., 0.]

    for name, edit, want in (("key with Cmd+B", with_press, "invalid"), ("key before the slide settled", unsettled, "invalid"),
                             ("still held", still_held, "fail"), ("held again", held_again, "fail"),
                             ("no fresh key", no_fresh, "invalid"), ("too late", late, "invalid"),
                             ("no Cmd+B", no_press, "invalid"), ("hold not on", not_held, "invalid"),
                             ("key never reached", same_key, "invalid")):
        problem = edited(edit)
        assert problem and problem.startswith("invalid:") == (want == "invalid"), (name, problem)
        count += 1
    assert judge_fresh(record(clean, names=())) == (None, {})
    count += 1
    # Why a hold ended: navigation, a hidden cursor, the end of typing.
    for why, after in (("navigation", dict(holding=False, cursor_hidden=False, context=context(1, nav=.5))),
                       ("cursor hidden", dict(holding=False, cursor_hidden=True, context=context(1))),
                       ("typing ended", dict(holding=False, cursor_hidden=False, context=context(1)))):
        rows = [dict(frame=0, drawn=dict(typing_camera=dict(hold=hold(True, 1, 1)))),
                dict(frame=1, drawn=dict(typing_camera=dict(hold=after)))]
        assert hold_events(rows) == [dict(frame=1, began=False, why=why)], (why, hold_events(rows))
        count += 1
    print(f"PASS rule 20 ({count} cases)")


def check_rule17():
    """Rule 17 on synthetic series: equal runs pass, a run that strays by
    more than TYPING_DRIFT_PX fails, controls that do not repeat or share no
    time, a run outside the control, with no Cmd+B or Cmd+B before its lead, a
    row that sampled no point, a clock that goes back or is missing, and a
    typing weight that never rose are invalid. Still points pass when the
    weight rose.

        python3 -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_rule17()'
    """
    panes = {"left": [0, 0, 100, 100], "right": [160, 0, 100, 100]}
    image = Image.new("RGB", (260, 100), "#00ff00")
    image.paste("#7bd88f", (100, 49, 160, 51))
    image.paste("#00ffff", (165, 70, 255, 85))
    assert linked_ink(image, panes) == (1., 1.)
    assert linked_ink(image, panes, ownership=True) == (1., 0.)
    image.paste("#8ecaff", (100, 49, 160, 51))
    assert linked_ink(image, panes, ownership=True) == (1., 1.)
    image.paste("#00ff00", (145, 0, 160, 100))
    assert linked_ink(image, panes, ownership=True)[1] < .90
    image.paste("#7bd88f", (100, 49, 160, 51))
    image.paste("#00ff00", (210, 0, 260, 100))
    assert linked_ink(image, panes) == (0., 1.)
    for colour in ("#00ff00", "#00ffff", "#253d34"):
        image.paste(colour, (100, 0, 160, 100))
        assert linked_ink(image, panes) == (0., 0.)

    def rows(name, times, shift=0., presses_at=None, scale=1., idle_from=None):
        out = []
        for frame, ms in enumerate(times, 1):
            step = ms - (times[frame - 2] if frame > 1 else 0.)
            k = 1 + .02 * min(ms, 400.) / 400. * scale
            points = [[x * k + shift, y * k] for x, y in ((0, 0), (2560, 0), (0, 1500), (2560, 1500), (1280, 750))]
            clock = "idle" if idle_from is not None and ms >= idle_from else "camera"
            weight = min(frame / 48., 1.)
            out.append(dict(phase=name, frame=frame, presses=int(presses_at is not None and ms >= presses_at),
                            frames_main=True,
                            drawn=dict(typing_ms=ms, typing_clock=clock, typing_step_ms=step,
                                       typing_step=dict(taken=clock == "camera", held_frames=frame // 3),
                                       typing_camera=dict(points=points, weight=weight))))
        return out

    times = [float(t) for t in range(8, 1640, 17)]

    def unrecorded(rec):
        for row in rec["frames"]:
            if row["phase"] == "typing-main-hide" and row["frame"] == 3:
                row["drawn"]["typing_camera"]["points"] = [None] * 5
        return rec

    def record(run_shift=0., c2_shift=0., run_times=times, press=120., c2_times=times, idle_from=None,
               first_times=times):
        frames = []
        for d in ("hide", "show"):
            frames += rows(f"typing-control-{d}-1", first_times, idle_from=idle_from)
            frames += rows(f"typing-control-{d}-2", c2_times, c2_shift, idle_from=idle_from)
            frames += rows(f"typing-main-{d}", run_times, run_shift, press, idle_from=idle_from)
        return dict(frames=frames)

    def camera_reset(rec):
        """The camera's own clock read 0 again once it rested, as gptype148's
        bench recorded it."""
        for row in rec["frames"]:
            if row["drawn"]["typing_clock"] == "idle":
                row["drawn"]["typing_ms"] = 0.
        return rec

    def navigated(rec):
        for row in rec["frames"]:
            row["frames_main"] = False
        return rec

    def still(rec):
        """A flat-2d camera that does not move the sheet."""
        for row in rec["frames"]:
            row["drawn"]["typing_camera"]["points"] = [[0, 0], [2560, 0], [0, 1500], [2560, 1500], [1280, 750]]
        return rec

    def unweighted(rec):
        for row in rec["frames"]:
            row["drawn"]["typing_camera"]["weight"] = 0.
        return rec

    def missed_step(rec):
        """GPUI's own draw took the step the bench granted, so the bench's
        draw (frame 4) drew none, its time still 50 ms on from frame 3."""
        for row in rec["frames"]:
            if row["phase"] == "typing-control-show-2" and row["frame"] == 4:
                row["drawn"]["typing_step"]["taken"] = False
        return rec

    def unclocked(rec):
        for row in rec["frames"]:
            del row["drawn"]["typing_clock"]
        return rec

    cases = [
        ("clean", record(), None),
        ("Cmd+B strays", record(run_shift=1.5), "Cmd+B adds 1.500 px"),
        ("within the limit", record(run_shift=.9), None),
        ("controls differ", record(c2_shift=1.2), "invalid: hide: the typing camera does not repeat"),
        ("controls share no time", record(c2_times=[t + 5000 for t in times]), "invalid: hide: the two typing controls share no time"),
        ("run outside the control", record(run_times=[t + 3000 for t in times]), "fall outside the control's samples"),
        ("no Cmd+B", record(press=None), "invalid: typing-main-hide: Cmd+B never went out"),
        ("no frames", dict(frames=[]), "invalid: typing-main-hide: a typing phase drew no frame"),
        ("unrecorded wall", unrecorded(record()), "invalid: typing-main-hide frame 3: the paint recorded no wall"),
        ("landing after the camera rests", record(idle_from=1200.), None),
        ("camera clock reset at rest", camera_reset(record(idle_from=1200.)),
         "invalid: typing-control-hide-1 frame 72: typing_ms goes back"),
        ("no clock", unclocked(record()), "invalid: typing-control-hide-1 frame 1: no typing_clock"),
        ("still and typing", still(record()), None),
        ("still and never typing", unweighted(still(record())),
         "invalid: typing-control-hide-1: the typing weight never rose"),
        ("Cmd+B before its lead", record(press=60.), "invalid: typing-main-hide: Cmd+B drew at 76.0 ms"),
    ]
    fixed = dict(fixed_step_ms=TYPING_STEP_MS)
    steps = [TYPING_STEP_MS * k for k in range(1, 34)]
    cases += [
        ("fixed steps", record(run_times=steps, c2_times=steps, first_times=steps), None, fixed),
        ("fixed steps stray", record(run_shift=1.5, run_times=steps, c2_times=steps, first_times=steps),
         "Cmd+B adds 1.500 px", fixed),
        ("a short step", record(run_times=steps[:5] + [s - 20. for s in steps[5:]], c2_times=steps,
                                first_times=steps), "invalid: typing-main-hide frame 6: the camera stepped 30.0 ms", fixed),
        ("off the control's steps", record(run_times=[s + 25. for s in steps], c2_times=steps, first_times=steps),
         "invalid: typing-main-hide frame 1: the camera stepped 75.0 ms", fixed),
        ("fixed steps with automatic redraws held", record(run_times=steps, c2_times=steps, first_times=steps,
                                                           idle_from=1200.), None, fixed),
        ("a draw without its step", missed_step(record(run_times=steps, c2_times=steps, first_times=steps)),
         "invalid: typing-control-show-2 frame 4: the draw did not take its camera step", fixed),
        ("navigated", navigated(record()), None, dict(navigated=True)),
        ("navigated in Main View", record(), "invalid: typing-control-hide-1: the key went out in Main View",
         dict(navigated=True)),
    ]
    for name, rec, expected, *launch in cases:
        problem, _ = judge_typing(rec, *launch)
        if expected is None:
            assert problem is None, f"{name}: {problem}"
        else:
            assert problem and expected in problem, f"{name}: {problem!r}, expected {expected!r}"
    # The landing is judged: every frame of the run, its rest included.
    _, judged = judge_typing(record(idle_from=1200.))
    for direction in ("hide", "show"):
        gap = judged[direction]["gap"]
        assert gap["compared"] == len(times) and gap["outside"] == 0, f"landing {direction}: {gap}"
    # Off by a fraction of a step but stepping 50 ms: unpaired, not interpolated.
    shifted = record(run_times=[s + 10. for s in steps], c2_times=steps, first_times=steps)
    for row in shifted["frames"]:
        if row["phase"] == "typing-main-hide":
            row["drawn"]["typing_step_ms"] = TYPING_STEP_MS
    problem, _ = judge_typing(shifted, fixed)
    assert problem and "frames have no control frame at their camera step" in problem, problem
    # Where typing ends the motion turns (TYPING_IDLE_MS): a camera on its
    # clock, sampled at three cadences, is off a straight line across the
    # turn, not off the lines either side (`idle_boundary`).
    def turning(rec, kink=lambda name, ms: TYPING_IDLE_MS, shift=lambda name, ms: 0., fall_at=TYPING_IDLE_MS,
                decay=None):
        """`decay` (share, ms): after the turn the camera eases out on a
        curve, share x (1 - e^(-t / ms)), as the lens does; else straight."""
        by_phase = {}
        for row in rec["frames"]:
            by_phase.setdefault(row["phase"], []).append(row)
        for name, phase_rows in by_phase.items():
            for row in phase_rows:
                ms, at = row["drawn"]["typing_ms"], kink(name, [r["drawn"]["typing_ms"] for r in phase_rows])
                after = max(ms - at, 0.)
                k = 1 + .1 * min(ms, at) / at - (decay[0] * (1 - math.exp(-after / decay[1])) if decay
                                                  else .4 * after / 1000.)
                d = shift(name, ms)
                row["drawn"]["typing_camera"]["points"] = [[x * k + d, y * k] for x, y in
                                                           ((0, 0), (2560, 0), (0, 1500), (2560, 1500), (1280, 750))]
                row["drawn"]["typing_camera"]["weight"] = min(ms / 800., 1.) if ms <= fall_at else 1. - (ms - fall_at) / 2500.
        return rec

    cadences = dict(first_times=[float(t) for t in range(8, 1640, 17)],
                    c2_times=[float(t) for t in range(17, 1640, 17)], run_times=[float(t) for t in range(13, 1640, 17)])
    problem, judged = judge_typing(turning(record(**cadences)))
    assert problem is None, f"turn on the clock: {problem}"
    for direction in ("hide", "show"):
        case = judged[direction]
        assert case["raw"]["gap"]["px"] > TYPING_DRIFT_PX and case["gap"]["piecewise"] == 1, case
        assert all(b["valid"] and b["raw_bound_px"] >= case["raw"]["gap"]["px"] for b in case["idle_boundary"]), case
    count = len(cases) + 3

    def discrete(name, times):
        """The turn at the last sample before the boundary: a whole late frame (navlive2d198)."""
        return max(t for t in times if t <= TYPING_IDLE_MS)

    def run_only(by):
        return lambda name, ms: by if name.startswith("typing-main-") and ms >= TYPING_IDLE_MS - 5. else 0.

    for name, rec, expected in (
            ("a jump at the turn", turning(record(**cadences), shift=run_only(1.5)), "Cmd+B adds"),
            ("turning a frame early", turning(record(**cadences), kink=discrete),
             "invalid: hide: the typing camera does not repeat"),
            ("weight falls elsewhere", turning(record(**cadences), fall_at=1300.),
             "invalid: hide: the typing camera does not repeat")):
        problem, judged = judge_typing(rec)
        assert problem and expected in problem, f"{name}: {problem!r}, expected {expected!r}"
        if name != "a jump at the turn":
            assert not any(b and b["valid"] for b in judged["hide"]["idle_boundary"]), (name, judged["hide"]["idle_boundary"])
        count += 1
    # The curved decay after the turn (navlive2d204): a straight line through
    # control 2's two samples after it misses the boundary by over
    # TYPING_DRIFT_PX, the parabola through three does not.
    problem, judged = judge_typing(turning(record(**cadences), decay=(.1, 200.)))
    assert problem is None, f"curved decay: {problem}"
    for direction in ("hide", "show"):
        case = judged[direction]
        late = case["idle_boundary"][1]
        assert late["valid"] and late["continuity_linear_px"] > TYPING_DRIFT_PX > late["continuity_px"], case
        assert case["raw"]["gap"]["px"] > TYPING_DRIFT_PX >= case["gap"]["px"], case
    # A real jump at the turn stays red on the curve: from the turn on, and
    # only on the one run row inside control 2's crossing interval (1509 ms,
    # judged on the parabola).
    for name, shift in (("a jump at the curved turn", run_only(1.5)),
                        ("a jump inside the crossing", lambda name, ms: 1.5 if name.startswith("typing-main-")
                         and TYPING_IDLE_MS < ms < 1510. else 0.)):
        problem, judged = judge_typing(turning(record(**cadences), decay=(.1, 200.), shift=shift))
        assert problem and "Cmd+B adds 1.5" in problem, f"{name}: {problem}"
        assert judged["hide"]["idle_boundary"][1]["valid"] and judged["hide"]["gap"]["piecewise"] == 1, judged["hide"]
        count += 1
    count += 1
    # A control that jumps at the turn on the curve still invalidates its model.
    jumped = turning(record(**cadences), decay=(.1, 200.),
                     shift=lambda name, ms: 1.5 if name.endswith("-2") and ms >= TYPING_IDLE_MS else 0.)
    problem, judged = judge_typing(jumped)
    assert problem and "invalid: hide: the typing camera does not repeat" in problem, problem
    assert not judged["hide"]["idle_boundary"][1]["valid"], judged["hide"]["idle_boundary"]
    count += 1
    # Fixed steps pair exact camera times: no boundary model.
    steps_turn = turning(record(run_times=steps, c2_times=steps, first_times=steps))
    problem, judged = judge_typing(steps_turn, fixed)
    assert problem is None and judged["hide"]["idle_boundary"] == [None, None], (problem, judged["hide"])
    count += 1
    print(f"PASS rule 17: {count} cases")


# Rule 18 (`--fit-pan`): dock_toggle.rs FIT_WATCH_FRAMES, the server's quiet
# hold (typing_guard::QUIET) the owner waits out before the return, and each
# phase with whether it returns to Main View.
FIT_WATCH_FRAMES = 60
FIT_QUIET_S = 3.
FIT_PHASES = {"fit-pan": False, "fit-pan-return": True}
# A row's samples of the offer in flight, in time order: read before its
# inputs, either side of the pan, after its draw.
FIT_ORDER = {"row": 0, "pan-before": 1, "pan-after": 2, "drawn": 3}


def fit_claims(rows, request, pan, back):
    """This window's offers by request id (`offer_ticket`), each where it
    was first seen: "before" Fit to Main View's row (a claim from before),
    "fit" up to the pan, "navigated" from the pan until the return's row
    was read, "back" after the return drew. A request in flight across
    samples is one offer."""
    samples = []
    for i, row in enumerate(rows):
        samples.append((i, "row", row.get("offer_ticket")))
        dispatch = row.get("dispatch") or {}
        if "shown" in dispatch:
            samples.append((i, "pan-before", ((dispatch.get("before") or {}).get("shown") or {}).get("offer_ticket")))
            samples.append((i, "pan-after", dispatch["shown"].get("offer_ticket")))
        if row.get("drawn"):
            samples.append((i, "drawn", row["drawn"].get("offer_ticket")))
    claims, seen = dict(before=[], fit=[], navigated=[], back=[]), set()
    for i, key, ticket in samples:
        if ticket is None or ticket in seen:
            continue
        seen.add(ticket)
        at = (i, FIT_ORDER[key])
        stage = "before" if at <= (request, 0) else "fit" if at <= (pan, 1) else \
            "navigated" if back is None or at <= (back, 0) else "back"
        claims[stage].append(dict(ticket=ticket, frame=rows[i]["frame"], seen=key))
    return claims


def judge_fit_pan(folder, record, launch):
    """Rule 18: (problem or None, cases by phase). Each phase is judged on
    its own; a problem starting "invalid:" means it cannot be judged."""
    path = folder / "remote.json"
    if not path.exists():
        return "invalid: rule 18 without remote.json", {}
    seen = json.loads(path.read_text())
    if seen.get("closed") or not seen.get("stopped"):
        return f"invalid: the owner client ended early: {seen.get('closed') or 'its reader did not stop'}", {}
    area = launch["remote"]["area"]
    cases, first = {}, None
    for name, returns in FIT_PHASES.items():
        rows = [f for f in record["frames"] if f["phase"] == name]
        problem, case = judge_fit_phase(folder, name, rows, seen, area, returns)
        cases[name] = dict(case, problem=problem)
        first = first or problem
    return first, cases


def fit_pane_off(a, b):
    return max(abs(x - y) for x, y in zip(a, b))


def judge_fit_phase(folder, name, rows, seen, area, returns):
    """One rule 18 phase: (problem or None, case)."""
    case = dict(frames=len(rows))
    request = next((i for i, row in enumerate(rows) if "fit_request" in row), None)
    pan = next((i for i, row in enumerate(rows) if "shown" in (row.get("dispatch") or {})), None)
    if request is None:
        return f"invalid: {name}: Fit to Main View never went out", case
    if pan is None or pan <= request:
        return f"invalid: {name}: no drag pan after Fit to Main View", case
    quiet = next((i for i, row in enumerate(rows) if "fit_quiet" in row), None) if returns else None
    back = next((i for i, row in enumerate(rows) if "fit_return" in row), None) if returns else None
    claims = fit_claims(rows, request, pan, back)
    case["claims"] = claims
    case["claim_before_landing"] = bool(claims["fit"])
    if claims["before"] or rows[request]["fit_request"].get("offer_ticket") is not None:
        return (f"invalid: {name}: an offer was in flight before Fit to Main View "
                f"({claims['before'] or rows[request]['fit_request']}), so its claims cannot be told apart"), case
    dispatch = rows[pan]["dispatch"]
    before, after = (dispatch.get("before") or {}).get("shown") or {}, dispatch["shown"]
    case["fit_at_pan"] = before.get("fit")
    if not before.get("fit") or before["fit"].get("held"):
        return f"invalid: {name}: the pan did not interrupt a running fit (fit {before.get('fit')})", case
    if after.get("frames_main") or dispatch.get("frames_main"):
        return f"invalid: {name}: the drag stayed in Main View (the detent kept it)", case
    if returns:
        quiet_at = seen.get("quiet_at")
        if quiet is None or back is None or not pan < quiet < back:
            return (f"invalid: {name}: no quiet owner after the pan and then a return to Main View "
                    f"(quiet row {quiet}, return row {back})"), case
        if quiet_at is None:
            return f"invalid: {name}: the owner client never went quiet", case
        if rows[quiet]["fit_quiet"].get("offer_ticket") is not None:
            return f"invalid: {name}: an offer was in flight as the owner went quiet", case
        if rows[back]["wall"] - quiet_at < FIT_QUIET_S:
            return (f"invalid: {name}: the view returned {rows[back]['wall'] - quiet_at:.2f} s after the owner went "
                    f"quiet, inside the server's {FIT_QUIET_S:g} s hold"), case
        if rows[back].get("frames_main") is not True:
            return f"invalid: {name}: the return did not reach Main View", case
        if len(rows) - 1 - back < FIT_WATCH_FRAMES:
            return f"invalid: {name}: {len(rows) - 1 - back} frames watched after the return, not {FIT_WATCH_FRAMES}", case
    # The server's side: any claim it accepted hands the owner client's area over.
    owner = [entry for entry in seen["log"] if "error" not in entry and entry["wall"] >= rows[0]["wall"]
             and (returns or entry["wall"] <= rows[-1]["wall"])]
    changed = next((entry for entry in owner if entry["role"] != "self" or not same_area(entry["area"], area)), None)
    if changed and returns and changed["wall"] >= seen["quiet_at"]:
        return (f"{name}: the server handed this window the area after the interrupted fit ({changed}): a claim "
                f"was accepted with no input asking for one"), case
    if changed:
        return f"{name}: the owner client lost the area while active ({changed})", case
    for row in rows:
        problem = remote_kept(name, row, area)
        if problem:
            return problem, case
    if claims["navigated"]:
        claim = claims["navigated"][0]
        return (f"{name} frame {claim['frame']}: a claim (request {claim['ticket']}) went out after the pan "
                f"interrupted the fit"), case
    if claims["back"]:
        claim = claims["back"][0]
        return (f"{name} frame {claim['frame']}: the return to Main View sent a claim (request {claim['ticket']}) "
                f"though no input asked for one"), case
    # The pan, from the view shown as it went out.
    device = rows[pan].get("device") or 1.
    delta = (REMOTE_PAN[0] * device, REMOTE_PAN[1] * device)
    shown, panned = before.get("panes") or {}, after.get("panes") or {}
    if not shown or set(shown) != set(panned):
        return f"invalid: {name}: the bench recorded no panes either side of the pan", case
    for key, was in shown.items():
        now = panned[key]
        moved = [now[0] - was[0], now[1] - was[1]]
        if max(abs(moved[0] - delta[0]), abs(moved[1] - delta[1]), abs(now[2] - was[2]), abs(now[3] - was[3])) \
                > REMOTE_MOVE_PX:
            return (f"{name} frame {rows[pan]['frame']}: the pan moved {key} by {[round(v, 1) for v in moved]} and "
                    f"sized it {[round(now[2], 1), round(now[3], 1)]}, not by the pan's {list(delta)} at "
                    f"{[round(was[2], 1), round(was[3], 1)]}: the interrupt jumped"), case
    previous = drawn_pane(rows[pan - 1])
    first = next(iter(shown.values()))
    case["unseen_px"] = None if previous is None else round(fit_pane_off(previous, first), 3)
    landed = (rows[pan].get("drawn") or {}).get("panes") or {}
    for key, now in panned.items():
        drawn = landed.get(key)
        if drawn is None or fit_pane_off(drawn, now) > REMOTE_MOVE_PX:
            return f"{name} frame {rows[pan]['frame']}: drew {key} at {drawn}, not where the pan left it, {now}", case
    end = back if back is not None else len(rows)
    for row in rows[pan + 1:end]:
        drawn = (row.get("drawn") or {}).get("panes") or {}
        for key, still in landed.items():
            if drawn.get(key) is None or fit_pane_off(drawn[key], still) > REMOTE_MOVE_PX:
                return (f"{name} frame {row['frame']}: {key} moved to {drawn.get(key)} after the interrupt, "
                        f"from {still}"), case
    # Rule 15's placement on the frames off the docks' slide.
    placed = [row for row in rows[pan:end] if row.get("slide") is None and not row.get("holding") and row.get("image")]
    case["placed_frames"] = len(placed)
    if placed:
        return remote_placed(folder, name, placed[0], placed[1:], case)
    return None, case


def check_rule18():
    """Rule 18 on synthetic phases (blocks read off a table, not PNGs): a
    clean run passes, with the fit's claim before the pan, still in flight
    after it (one request); a claim in flight before Fit to Main View, a pan
    that interrupted no running fit or a held one, a drag kept in Main View,
    a return inside the server's hold, too few frames watched and an owner
    that never went quiet are invalid; an interrupt that jumps, a frame
    drawn off the pan, motion after it, a claim after the pan or after the
    return, an accepted claim (the owner losing the area, before or after
    going quiet), the window owning the area and a block off its pane fail.

        python3 -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_rule18()'
    """
    import tempfile
    device, size = 2., [800., 500.]
    delta = [REMOTE_PAN[0] * device, REMOTE_PAN[1] * device]
    request, pan = 2, 5

    def phase(name, start, returns):
        quiet, back = (8, 9) if returns else (None, None)
        count = back + 1 + FIT_WATCH_FRAMES if returns else 20
        rows, wall = [], start
        for i in range(count):
            wall += 3.6 if i == back else .02
            # The fit eases until the pan; then the pan holds; the return goes back.
            pane = [100. + 10. * min(i, pan - 1), 200., *size]
            if i >= pan:
                pane = [pane[0] + delta[0], pane[1] + delta[1], *size]
            if back is not None and i >= back:
                pane = [60., 160., *size]
            state = dict(panes={"t1": pane}, size_owner="other", area=REMOTE_AREA, server_area=REMOTE_AREA,
                         offer_ticket=None)
            row = dict(phase=name, frame=i, image=f"{name}-{i:03}.png", device=device, wall=wall, slide=None,
                       holding=False, presses=int(i >= 1), driven=False, frames_main=i < 1 or (back is not None and i >= back),
                       drawn=state, **{k: v for k, v in state.items() if k != "panes"})
            if i == request:
                row["fit_request"] = dict(offer_ticket=None, frames_main=True)
                row["drawn"] = dict(state, offer_ticket=41)
            if i == pan:
                was = [100. + 10. * (pan - 1), 200., *size]
                row["gesture_at"] = i
                row["dispatch"] = dict(pan=list(REMOTE_PAN), frames_main=False,
                                       before=dict(shown=dict(panes={"t1": was}, fit=dict(held=False, seconds=.16),
                                                              offer_ticket=None)),
                                       shown=dict(panes={"t1": pane}, fit=None, offer_ticket=None, frames_main=False))
            if i == quiet:
                row["fit_quiet"] = dict(offer_ticket=None, frames_main=False)
            if i == back:
                row["fit_return"] = dict(offer_ticket=None, quiet_ms=3600.)
            rows.append(row)
        return rows

    def record():
        frames = phase("fit-pan", 10., False) + phase("fit-pan-return", 20., True)
        return dict(phases=[dict(name=n) for n in FIT_PHASES], frames=frames)

    def owner(rec):
        quiet_at = next(r["wall"] for r in rec["frames"] if "fit_quiet" in r)
        return dict(area=REMOTE_AREA, closed=None, stopped=True, quiet_at=quiet_at,
                    log=[dict(role="self", area=REMOTE_AREA, grid=[260, 30], wall=0.)])

    def row(rec, name, frame):
        return next(r for r in rec["frames"] if r["phase"] == name and r["frame"] == frame)

    def edit(change):
        rec = record()
        seen = owner(rec)
        change(rec, seen)
        return rec, seen

    def shift_drawn(name, frame, dx):
        def change(rec, seen):
            pane = row(rec, name, frame)["drawn"]["panes"]["t1"]
            row(rec, name, frame)["drawn"]["panes"]["t1"] = [pane[0] + dx, *pane[1:]]
        return change

    def set_path(name, frame, keys, value):
        def change(rec, seen):
            target = row(rec, name, frame)
            for key in keys[:-1]:
                target = target[key]
            target[keys[-1]] = value
        return change

    def handed(at):
        def change(rec, seen):
            wall = row(rec, *at)["wall"] + .01
            seen["log"].append(dict(role="other", area=[0, 34, 1600, 900], grid=[200, 40], wall=wall))
        return change

    def both(*changes):
        def change(rec, seen):
            for c in changes:
                c(rec, seen)
        return change

    def bad_block(rec, seen):
        offsets[("fit-pan-return", 7)] = 6.

    def never_quiet(rec, seen):
        seen["quiet_at"] = None

    jumped = [100. + 10. * (pan - 1) + delta[0] + 5., 200. + delta[1], *size]
    cases = [
        ("clean", lambda rec, seen: None, None),
        ("the fit's claim still in flight after the pan",
         both(set_path("fit-pan", pan, ["offer_ticket"], 41), set_path("fit-pan", pan + 1, ["drawn", "offer_ticket"], 41)),
         None),
        ("a claim from before", set_path("fit-pan", 1, ["drawn", "offer_ticket"], 7),
         "invalid: fit-pan: an offer was in flight before Fit to Main View"),
        ("no running fit", set_path("fit-pan", pan, ["dispatch", "before", "shown", "fit"], None),
         "invalid: fit-pan: the pan did not interrupt a running fit"),
        ("a held fit", set_path("fit-pan", pan, ["dispatch", "before", "shown", "fit"], dict(held=True, seconds=0.)),
         "invalid: fit-pan: the pan did not interrupt a running fit"),
        ("kept in Main View", set_path("fit-pan", pan, ["dispatch", "frames_main"], True),
         "invalid: fit-pan: the drag stayed in Main View"),
        ("returned inside the hold", set_path("fit-pan-return", 9, ["wall"], 0.),
         "invalid: fit-pan-return: the view returned"),
        ("too few frames watched", lambda rec, seen: rec["frames"].pop(),
         "invalid: fit-pan-return: 59 frames watched after the return"),
        ("owner never quiet", never_quiet, "invalid: fit-pan-return: the owner client never went quiet"),
        ("the interrupt jumps", both(set_path("fit-pan", pan, ["dispatch", "shown", "panes", "t1"], jumped),
                                     set_path("fit-pan", pan, ["drawn", "panes", "t1"], jumped)),
         "fit-pan frame 5: the pan moved t1 by [85.0, 60.0]"),
        ("drawn off the pan", shift_drawn("fit-pan", pan, 3.), "fit-pan frame 5: drew t1 at"),
        ("moves after the pan", shift_drawn("fit-pan", 7, 3.), "fit-pan frame 7: t1 moved to"),
        ("a claim after the pan", set_path("fit-pan", 6, ["drawn", "offer_ticket"], 42),
         "fit-pan frame 6: a claim (request 42) went out after the pan"),
        ("a claim after the return", set_path("fit-pan-return", 10, ["drawn", "offer_ticket"], 43),
         "fit-pan-return frame 10: the return to Main View sent a claim (request 43)"),
        ("accepted after the quiet", handed(("fit-pan-return", 12)),
         "fit-pan-return: the server handed this window the area after the interrupted fit"),
        ("accepted while active", handed(("fit-pan", 3)), "fit-pan: the owner client lost the area while active"),
        ("the window owns the area", set_path("fit-pan-return", 11, ["size_owner"], "self"),
         "fit-pan-return frame 11 (row): size_owner self, not other"),
        ("a block off its pane", bad_block, "fit-pan-return frame 7: the block's edges"),
    ]
    global block
    real_block = block
    offsets = {}

    def table_block(folder, image):
        name, frame = image[:-len("-000.png")], int(image[-7:-4])
        rec = table_block.record
        pane = row(rec, name, frame)["drawn"]["panes"]["t1"]
        return [pane[0] + 20. + offsets.get((name, frame), 0.), pane[1] + 60., 80., 40.]

    block = table_block
    try:
        for name, change, expected in cases:
            offsets.clear()
            rec, seen = edit(change)
            table_block.record = rec
            with tempfile.TemporaryDirectory(prefix="rule18-") as tmp:
                folder = Path(tmp)
                (folder / "remote.json").write_text(json.dumps(seen))
                problem, cases_out = judge_fit_pan(folder, rec, dict(remote=dict(area=REMOTE_AREA)))
            if expected is None:
                assert problem is None, f"{name}: {problem}"
            else:
                assert problem and expected in problem, f"{name}: {problem!r}, expected {expected!r}"
        assert cases_out is not None
        # The clean run's claims: the fit's one request, before the pan.
        rec, seen = edit(lambda rec, seen: None)
        table_block.record = rec
        with tempfile.TemporaryDirectory(prefix="rule18-") as tmp:
            (Path(tmp) / "remote.json").write_text(json.dumps(seen))
            _, judged = judge_fit_pan(Path(tmp), rec, dict(remote=dict(area=REMOTE_AREA)))
        for name in FIT_PHASES:
            claims = judged[name]["claims"]
            assert [c["ticket"] for c in claims["fit"]] == [41] and not claims["navigated"] and not claims["back"], claims
            assert judged[name]["claim_before_landing"] and judged[name]["unseen_px"] == 0., judged[name]
    finally:
        block = real_block
    print(f"PASS rule 18: {len(cases) + 1} cases")


def check_rule5():
    """Rule 5 on synthetic zoomed-out toggles (no gesture): the block stays put,
    no capture/hold runs, no server area reflow, layout offer or PTY grid
    resize happens, and the dock slide starts immediately (0 <= resumed_ms < 50).

        python3 -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_rule5()'
    """
    dock, gap = 200., 1000. / 60
    area = [dock, 0., 800., 800.]
    box = [420., 180., 40., 20.]

    def run_case(**edit_row):
        meta = dict(name="overview-hide", wide=True, zoomed=True, reverse=False, hidden=False)
        frames = [
            dict(
                frame=i, ms=i * gap if i else None, presses=int(i > 0), hidden=i > 0,
                frames_main=False, slide=[max(0., dock - i * 40.), 0., 0., 0.] if 0 < i < 5 else None,
                shown_insets=[dock, 0., 0., 0.], holding=False, freeze=None,
                server_area=list(area), area=list(area), driven=False,
                offer_pending=False, offer_ticket=None, layout_pending=False,
                grids={"t1": [100, 40]},
            )
            for i in range(7)
        ]
        boxes = [list(box) for _ in frames]
        for idx, patch in edit_row.items():
            frames[int(idx)].update(patch)
        return judge_phase(meta, frames, boxes, None, (1000., 600.))

    problem, metrics = run_case()
    assert problem is None and metrics["held_frames"] == [] and metrics["server_areas"] == [area], (problem, metrics)
    assert metrics["resumed_ms"] == gap, metrics

    cases = [
        ("holding", {"1": dict(holding=True)}),
        ("freeze", {"1": dict(freeze=True)}),
        ("server_area changed", {"3": dict(server_area=[0., 0., 1000., 800.])}),
        ("offer_pending", {"2": dict(offer_pending=True)}),
        ("offer_ticket", {"2": dict(offer_ticket=7)}),
        ("layout_pending", {"2": dict(layout_pending=True)}),
        ("driven", {"2": dict(driven=True)}),
        ("grid resized", {"3": dict(grids={"t1": [125, 40]})}),
        ("no slide started", {str(i): dict(slide=None) for i in range(1, 5)}),
        ("slide delayed", {"1": dict(slide=None), "2": dict(slide=None), "3": dict(ms=50.)}),
        ("slide negative ms", {"1": dict(ms=-1.)}),
        ("slide missing ms", {"1": dict(ms=None)}),
    ]
    for name, patch in cases:
        problem, _ = run_case(**patch)
        assert isinstance(problem, dict) and problem.get("reason"), (name, problem)
    print(f"PASS rule 5: {len(cases) + 1} cases")


def check_rule19():
    """Rule 19 on synthetic phases (blocks given, not read off PNGs): a clean
    run and its controls pass, in Main View and zoomed out. Agents open at
    frame 0, not closed from a dock, the docks shown at frame 0 and a
    control without Agents docked are invalid, as a run that started apart
    from its control or lacks one. Agents opening on another side, the docks
    staying hidden or showing in one frame, a second server area or PTY
    grid, Main View off the server's area, a zoomed-out block that moves, a
    landing off the control's and more reflows than the control fail.

        python3 -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_rule19()'
    """
    dock, travel, gap = 200., 80., 1000. / 60
    steps = slide_steps(dock, False)
    marks = [0.]
    for step in steps:
        marks.append(marks[-1] + step)

    def share(ms):
        t = min(max(ms / STEP_MS, 0.), len(steps))
        whole = min(int(t), len(steps) - 1)
        return (marks[whole] + steps[whole] * (t - whole)) / dock

    def phase(kind, view, **change):
        zoomed = view == "nav"
        meta = dict(name=f"{kind}-{view}", wide=True, zoomed=zoomed, reverse=False, hidden=True, gesture=kind)
        count = int(len(steps) * STEP_MS / gap) + 6
        before, after = [0., 0., 1000., 800.], [dock, 0., 800., 800.]
        frames, boxes = [], []
        for i in range(count):
            ms = max(i - 1, 0) * gap
            at = share(ms) if i else 0.
            moving = 0 < at < 1
            box = [400. + (0. if zoomed else travel * at), 100., 40., 20.]
            frames.append(dict(
                frame=i, ms=ms if i else None, presses=int(i > 0), hidden=i == 0, frames_main=not zoomed,
                slide=[at * dock, 0., 0., 0.] if moving else None, shown_insets=[dock, 0., 0., 0.],
                server_area=before if i < 3 else after, area=before if i < 3 else after,
                grids={"t1": [100, 40] if i < 3 else [80, 40]},
                panel=dict(open=kind == "panel-control" or i > 0, side=0 if kind == "panel-control" or i > 0 else None,
                           hidden=i == 0),
                pane=[box[0] - 10., 90., 600., 400.], projection=[1., 0., 0.]))
            boxes.append(box)
        if kind == "panel-open":
            frames[0]["panel_closed_from"] = 0
        for key, edit in change.items():
            edit(frames, boxes)
        return meta, frames, boxes

    def judged(kind, view, **change):
        meta, frames, boxes = phase(kind, view, **change)
        return judge_phase(meta, frames, boxes, None, (1000., 600.))

    def landing(**change):
        phases = {}
        for view in ("main", "nav"):
            for kind in PANEL_GESTURES:
                problem, metrics = judged(kind, view)
                assert problem is None, (kind, view, problem)
                phases[f"{kind}-{view}"] = dict(problem=problem, **metrics)
        for name, edit in change.items():
            edit(phases)
        return judge_panel_landing(phases)

    def set_row(index, key, value):
        def edit(frames, boxes):
            frames[index][key] = value
        return edit

    def each_row(key, value):
        def edit(frames, boxes):
            for row in frames:
                row[key] = value(row) if callable(value) else value
        return edit

    def no_slide(frames, boxes):
        for i, row in enumerate(frames):
            row["slide"] = None
            if i:
                boxes[i] = list(boxes[-1])

    def third_area(frames, boxes):
        frames[5]["server_area"] = [dock, 0., 790., 800.]

    def third_grid(frames, boxes):
        frames[5]["grids"] = {"t1": [79, 40]}

    def drift(frames, boxes):
        boxes[4] = [boxes[4][0] + 3., *boxes[4][1:]]

    cases = 0
    for view in ("main", "nav"):
        for kind in PANEL_GESTURES:
            problem, _ = judged(kind, view)
            assert problem is None, (kind, view, problem)
            cases += 1
        invalid = {
            "open at frame 0": judged("panel-open", view, a=set_row(0, "panel", dict(open=True, side=0, hidden=True))),
            "not closed from a dock": judged("panel-open", view, a=set_row(0, "panel_closed_from", None)),
            "docks shown at frame 0": judged("panel-open", view, a=set_row(0, "hidden", False)),
            "control undocked": judged("panel-control", view, a=set_row(0, "panel", dict(open=True, side=None, hidden=True))),
        }
        for name, (problem, _) in invalid.items():
            assert isinstance(problem, str) and problem.startswith("invalid:"), (view, name, problem)
            cases += 1
        failing = {
            "another side": judged("panel-open", view, a=each_row("panel", lambda row: dict(row["panel"], side=1) if row["frame"] else row["panel"])),
            "stayed hidden": judged("panel-open", view, a=set_row(-1, "hidden", True)),
            "one frame": judged("panel-open", view, a=no_slide),
            "second server area": judged("panel-open", view, a=third_area),
            "second grid": judged("panel-open", view, a=third_grid),
        }
        if view == "main":
            failing["Main View off the server's area"] = judged("panel-open", view, a=set_row(-1, "area", [dock, 0., 790., 800.]))
        else:
            failing["navigated block moves"] = judged("panel-open", view, a=drift)
        for name, (problem, _) in failing.items():
            assert isinstance(problem, dict), (view, name, problem)
            cases += 1
    assert landing() == (None, landing()[1]) and landing()[0] is None
    cases += 1

    def shift(name, key, by):
        def edit(phases):
            phases[name][key] = [phases[name][key][0] + by, *phases[name][key][1:]]
        return edit

    def fewer_areas(phases):
        phases["panel-control-main"]["server_areas"] = phases["panel-control-main"]["server_areas"][:1]

    def drop(phases):
        del phases["panel-control-nav"]

    for name, change, want in (
            ("landed off the control", dict(a=shift("panel-open-main", "end", 5.)), "fail"),
            ("nav landed off the control", dict(a=shift("panel-open-nav", "end", 5.)), "fail"),
            ("more reflows than the control", dict(a=fewer_areas), "fail"),
            ("started apart", dict(a=shift("panel-open-nav", "start", 3.)), "invalid"),
            ("no control", dict(a=drop), "invalid")):
        problem, _ = landing(**change)
        assert problem and problem.startswith("invalid:") == (want == "invalid"), (name, problem)
        cases += 1
    print(f"PASS rule 19 ({cases} cases)")


def check_rule16():
    """Rule 16 on synthetic frames: each remote input's clean run passes; a
    refused claim that shows the offered area, sends no claim, or moves the
    pane; a zoom off its pointer, turning back, or with the block left
    behind; a pan by the wrong delta; an accepted claim drawn at an area the
    server has not confirmed, flipping back, or changing hands twice fail;
    a notch, pan or claim with no effect is invalid, as is an input sent
    before REMOTE_STILL still frames or a pan the detent kept; a typing
    effect left on fails apart from the geometry.

        uv run --with 'Pillow>=12,<13' --with 'numpy>=2' --with websocket-client \\
          python -c 'import sys; sys.path.insert(0, "tests/gpui"); import dock_toggle_probe as p; p.check_rule16()'
    """
    import copy
    import tempfile
    centre, device = (800., 450.), 2.
    landed = [300., 200., 1000., 300.]
    own = [0, 34, 1280, 700]

    def block_at(pane):
        return [pane[0] + .02 * pane[2], pane[1] + .3 * pane[3], .1 * pane[2], .15 * pane[3]]

    def zoomed(k):
        return [centre[0] + (landed[0] - centre[0]) * k, centre[1] + (landed[1] - centre[1]) * k,
                landed[2] * k, landed[3] * k]

    def image(box):
        pixels = np.zeros((900, 1600, 3), np.uint8)
        x, y, w, h = (round(v) for v in box)
        pixels[y:y + h, x:x + w] = (255, 0, 255)
        return Image.fromarray(pixels)

    def record(folder, kind, panes, areas=None, offer=(1,), owners=None, boxes=None, propagate=False,
               before=None, typing=None, detent=(60., 25., False), bent=None):
        """`panes`: the landed frame's, then one per input row; `areas`:
        (drawn, server) per row; `offer`: rows with a pending offer.
        REMOTE_STILL rows at the landed pane come first, or `before`'s;
        `typing`: {row: typing_fx}; `detent`: the pan's (gap, band, frames_main)."""
        lead = before or [panes[0]] * REMOTE_STILL
        rows = []
        for index, pane in enumerate(lead + panes):
            at = max(index - len(lead), 0)
            drawn_area, server = (areas[at] if areas else (REMOTE_AREA, REMOTE_AREA))
            owner = (owners[at] if owners else "other")
            name = f"{kind}-{index:03}.png"
            image((boxes or {}).get(at) if index >= len(lead) and (boxes or {}).get(at) else block_at(pane)) \
                .save(folder / name)
            state = dict(panes={"t1": pane}, area=drawn_area, server_area=server, size_owner=owner,
                         offer_pending=index >= len(lead) and at in offer, projection=[pane[2] / 1000., pane[0], pane[1]])
            rows.append(dict(phase=kind, frame=index + 1, image=name,
                             gesture_at=None if index <= len(lead) else len(lead) + 2,
                             size_owner=owner, area=drawn_area, server_area=server, driven=owner == "self",
                             offer_pending=False, device=device, drawn=state,
                             typing_fx=(typing or {}).get(index, []), curvature=(bent or {}).get(index, 0.)))
        gap, band, main = detent
        rows[len(lead) + 1]["dispatch"] = dict(propagate=propagate, detent=dict(gap=gap, band=band), frames_main=main)
        return dict(phases=[dict(name=kind, gesture=kind)], frames=rows)

    def seen(roles=("self",), areas=None, quiet=True):
        log = [dict(role="self", area=REMOTE_AREA, grid=[236, 26], wall=0.)]
        log += [dict(role=role, area=(areas or {}).get(i, REMOTE_AREA if role == "self" else own), grid=[236, 26],
                     wall=10. + i) for i, role in enumerate(roles)]
        return dict(area=REMOTE_AREA, closed=None, stopped=True, log=log, quiet_at=5. if quiet else None)

    still = [landed] * 4
    pan = [landed] + [[landed[0] + 80., landed[1] + 60., landed[2], landed[3]]] * 3
    claim, mine = (REMOTE_AREA, REMOTE_AREA), (own, own)
    jumped = zoomed(.93)
    jumped[0] += 30.
    cases = [
        ("refused clean", "remote-claim-refused", dict(panes=still), seen(), None),
        ("refused, the offered area shown", "remote-claim-refused",
         dict(panes=still, areas=[claim, (own, REMOTE_AREA), claim, claim]), seen(), "area [0, 34, 1280, 700]"),
        ("refused, no claim sent", "remote-claim-refused", dict(panes=still, offer=()), seen(),
         "invalid: remote-claim-refused: the key press sent no claim"),
        ("refused, the pane moves", "remote-claim-refused", dict(panes=[landed, landed, zoomed(.9), landed]), seen(),
         "the pane moved"),
        ("zoom clean", "remote-zoom", dict(panes=[landed, zoomed(.95), zoomed(.9), zoomed(.87)], offer=()), seen(), None),
        ("zoom off its pointer", "remote-zoom", dict(panes=[landed, jumped, zoomed(.9), zoomed(.87)], offer=()), seen(),
         "no zoom about the pointer"),
        ("zoom turning back", "remote-zoom", dict(panes=[landed, zoomed(.9), zoomed(.95), zoomed(.87)], offer=()),
         seen(), "turned back"),
        ("zoom, the block left behind", "remote-zoom",
         dict(panes=[landed, zoomed(.95), zoomed(.9), zoomed(.87)], offer=(), boxes={2: block_at(zoomed(.95))}),
         seen(), "off where its pane places them"),
        ("zoom, none", "remote-zoom", dict(panes=still, offer=()), seen(), "invalid: remote-zoom: the notch did not zoom"),
        ("zoom, not taken", "remote-zoom", dict(panes=[landed, zoomed(.95), zoomed(.9), zoomed(.87)], offer=(),
                                                propagate=True), seen(), "invalid: remote-zoom: no handler"),
        ("pan clean", "remote-pan", dict(panes=pan, offer=()), seen(), None),
        ("pan by the wrong delta", "remote-pan",
         dict(panes=[landed] + [[landed[0] + 40., landed[1] + 30., landed[2], landed[3]]] * 3, offer=()), seen(),
         "not by the pan's"),
        ("pan, none", "remote-pan", dict(panes=still, offer=()), seen(), "invalid: remote-pan frame 4: the pane did not move"),
        ("pan, kept by the detent", "remote-pan", dict(panes=still, offer=(), detent=(10., 25., True)), seen(),
         "invalid: remote-pan: the drag stayed in Main View's detent band"),
        ("zoom, sent mid-slide", "remote-zoom", dict(panes=[landed, zoomed(.95), zoomed(.9), zoomed(.87)], offer=(),
                                                    before=[zoomed(1.05), landed]), seen(),
         "invalid: remote-zoom: the input went out before the view came to rest"),
        ("zoom, sent one frame after Cmd+B", "remote-zoom",
         dict(panes=[landed, zoomed(.95), zoomed(.9), zoomed(.87)], offer=(), before=[landed][:REMOTE_STILL - 1]),
         seen(), "before 2 still frames"),
        ("refused, typing effects on", "remote-claim-refused", dict(panes=still, typing={4: ["camera.zoom"]}), seen(),
         "typing effects ['camera.zoom'] on"),
        ("refused, the wall bent", "remote-claim-refused", dict(panes=still, bent={5: .0262}), seen(),
         "the wall bends 0.02620 rad"),
        ("accepted clean", "remote-claim-accepted",
         dict(panes=still, areas=[claim, claim, mine, mine], owners=["other", "other", "other", "self"]),
         seen(roles=("other",)), None),
        ("accepted, drawn before the server confirmed", "remote-claim-accepted",
         dict(panes=still, areas=[claim, (own, REMOTE_AREA), mine, mine], owners=["other", "other", "other", "self"]),
         seen(roles=("other",)), "has not confirmed"),
        ("accepted, flipping back", "remote-claim-accepted",
         dict(panes=still, areas=[claim, mine, claim, mine], owners=["other", "other", "other", "self"]),
         seen(roles=("other",)), "the drawn area went"),
        ("accepted, handed back", "remote-claim-accepted",
         dict(panes=still, areas=[claim, claim, mine, mine], owners=["other", "other", "other", "self"]),
         seen(roles=("other", "self")), "changed hands more than once"),
        ("accepted, refused", "remote-claim-accepted", dict(panes=still), seen(roles=("self",)),
         "invalid: remote-claim-accepted: the claim was not accepted"),
    ]
    with tempfile.TemporaryDirectory(prefix="rule16-") as tmp:
        for name, kind, shape, owner, expected in cases:
            folder = Path(tmp) / name.replace(" ", "-").replace(",", "")
            folder.mkdir()
            metrics = {}
            problem = judge_remote_inputs(folder, record(folder, kind, **shape), copy.deepcopy(owner), REMOTE_AREA,
                                          metrics)
            if expected is None:
                assert problem is None, f"{name}: {problem}"
            else:
                assert problem and expected in problem, f"{name}: {problem!r}, expected {expected!r}"
    print(f"PASS rule 16: {len(cases)} cases")

def verify(folder, renderer=None, *, require_linked=False, require_tiled=False, require_ownership=False):
    record = json.loads((folder / "dock-toggle.json").read_text())
    log = (folder / "app.log").read_text(errors="replace") if (folder / "app.log").exists() else ""
    # Only the layout reply can hold the slide.
    timeouts = log.count("Dock slide: no layout_applied within ")
    launch = json.loads((folder / "launch.json").read_text()) if (folder / "launch.json").exists() else {}
    if ((require_tiled and not launch.get("tiled")) or (require_linked and not launch.get("linked"))
            or (require_ownership and not launch.get("ownership"))):
        print("INVALID typing layout does not match the requested capture")
        return 2
    layouts = [launch.get(key) for key in ("linked", "tiled", "ownership")]
    if any(layouts):
        typing = launch.get("typing") or {}
        if (sum(bool(value) for value in layouts) != 1 or launch.get("world") != "flat-3d"
                or launch.get("backdrop") != EDGE_BACKDROP or typing.get("navigated") is not True
                or typing.get("fixed_step_ms") != TYPING_STEP_MS):
            print("INVALID expected a linked Flat 3D fixed-step typing capture")
            return 2
    summary = dict(renderer=record.get("renderer"), hold_timeouts=timeouts, launch=launch, phases={})
    status = "pass"
    if renderer and record.get("renderer") != renderer:
        status = f"invalid: built for {record.get('renderer')}, expected {renderer}"
    elif record.get("error"):
        status = f"invalid: the probe stopped: {record['error']}"
    hidden_boxes = {}
    # Each rest control's metrics, by input: "wheel" or "burst".
    controls = {}
    world_holds = any(frame.get("holding") for frame in record["frames"])
    for meta in record["phases"]:
        name = meta["name"]
        # Rule 15 judges the remote inputs (`judge_remote`).
        if (meta.get("gesture") or "").startswith(("remote-", "typing-", "fit-")):
            continue
        frames = [f for f in record["frames"] if f["phase"] == name]
        if not frames:
            if status == "pass":
                status = f"invalid: {name} recorded no frames"
            continue
        boxes = [block(folder, f["image"], cyan=meta.get("gesture") in CENTRED) for f in frames]
        if not meta["hidden"] and not meta["reverse"] and not meta["zoomed"] and not meta.get("gesture") \
                and boxes[-1] is not None:
            hidden_boxes[meta["wide"]] = boxes[-1]
        with Image.open(folder / frames[0]["image"]) as shot:
            center = (shot.width / 2, shot.height / 2)
        family = next((key for key in ("burst", "six") if (meta.get("gesture") or "").startswith(key + "-")), "wheel")
        problem, metrics = judge_phase(meta, frames, boxes, hidden_boxes.get(meta["wide"]), center,
                                       controls.get(family), record.get("burst"), world_holds)
        if not meta["zoomed"] and not meta["reverse"] and not meta.get("gesture") \
                and frames[0].get("pane") and frames[-1].get("pane"):
            images = []
            for frame in frames:
                with Image.open(folder / frame["image"]) as shot:
                    images.append(np.asarray(shot.convert("RGB")).astype(np.int16))
            # Each image shows the next row's state (rows are read before their draw).
            hints = [(frames[i + 1] if i + 1 < len(frames) else frames[i])["pane"] for i in range(len(frames))]
            sliding = [any(f.get("slide") is not None for f in frames[i:i + 2]) for i in range(len(frames))]
            edge_problem, edge_metrics = judge_edges(images, [frames[0]["pane"], frames[-1]["pane"]], hints,
                                                     inside=not launch.get("tui"), sliding=sliding,
                                                     backdrop=backdrop_rgb(launch.get("backdrop")))
            metrics.update(edge_metrics)
            if launch.get("backdrop") and edge_metrics["edges"] != "measured" and problem is None:
                problem = f"invalid: rule 12 with the {launch['backdrop']} backdrop: {edge_metrics['edges']}"
            if problem is None and edge_problem:
                problem = jump(edge_problem["frame"], edge_problem["reason"], edge_problem["box"],
                               frames[edge_problem["frame"]])
        if (meta.get("gesture") or "").endswith("rest"):
            # What the same input did at rest, whatever else the control found.
            controls[family] = metrics
        gaps = [b["ms"] - a["ms"] for a, b in zip(frames[1:], frames[2:]) if a["ms"] is not None]
        metrics["slowest_frame_ms"] = max(gaps, default=0.)
        summary["phases"][name] = dict(problem=problem, **metrics)
        if status != "pass":
            continue
        if isinstance(problem, str):
            status = f"invalid: {name}: {problem}"
        elif problem:
            status = "fail"
    if launch.get("tui"):
        import dock_toggle_tui
        tui_problem, summary["tui"] = dock_toggle_tui.judge(folder, record, launch)
        summary["tui_problem"] = tui_problem
        if status == "pass" and tui_problem:
            status = tui_problem if isinstance(tui_problem, str) and tui_problem.startswith("invalid:") else "fail"
    if launch.get("typing"):
        typing_problem, summary["typing"] = judge_typing(record, launch.get("typing"))
        if launch.get("linked") or launch.get("ownership"):
            lost, summary["linked_ink"] = judge_linked_typing(folder, record, ownership=launch.get("ownership", False))
            typing_problem = lost or typing_problem
        summary["typing_problem"] = typing_problem
        if status == "pass" and typing_problem:
            status = typing_problem if typing_problem.startswith("invalid:") else "fail"
    if launch.get("typing"):
        summary["typing_holds"] = {meta["name"]: hold_events([f for f in record["frames"] if f["phase"] == meta["name"]])
                                   for meta in record["phases"] if meta["name"].startswith("typing-")}
        fresh_problem, summary["typing_fresh"] = judge_fresh(record)
        summary["typing_fresh_problem"] = fresh_problem
        if status == "pass" and fresh_problem:
            status = fresh_problem if fresh_problem.startswith("invalid:") else "fail"
    if launch.get("panel_open"):
        panel_problem, summary["panel_open"] = judge_panel_landing(summary["phases"])
        summary["panel_open_problem"] = panel_problem
        if status == "pass" and panel_problem:
            status = panel_problem if panel_problem.startswith("invalid:") else "fail"
    if launch.get("fit_pan"):
        fit_problem, summary["fit_pan"] = judge_fit_pan(folder, record, launch)
        summary["fit_pan_problem"] = fit_problem
        if status == "pass" and fit_problem:
            status = fit_problem if fit_problem.startswith("invalid:") else "fail"
    elif launch.get("remote"):
        remote_problem, summary["remote"] = judge_remote(folder, record, launch)
        summary["remote_problem"] = remote_problem
        if status == "pass" and remote_problem:
            status = remote_problem if remote_problem.startswith("invalid:") else "fail"
    slow = max((p.get("slowest_frame_ms", 0.) for p in summary["phases"].values()), default=0.)
    if status == "fail" and timeouts and slow > SLOW_FRAME_MS:
        status = f"invalid: {timeouts} hold timeout(s) with {slow:.0f} ms frames; readback may have caused them"
    summary["status"] = status
    (folder / "dock-toggle-result.json").write_text(json.dumps(summary, indent=2) + "\n")
    for name, phase in summary["phases"].items():
        problem = phase["problem"]
        line = "ok" if problem is None else problem if isinstance(problem, str) else \
            f"frame {problem['frame']}: {problem['reason']}; state {json.dumps(problem['state'])}"
        edges = f"; edges {phase['edges']}" if "edges" in phase else ""
        print(f"{name}: {line} (largest step {phase.get('largest_step', 0.):.1f} px{edges})")
    print(f"hold timeouts: {timeouts}")
    for name, case in summary.get("tui", {}).items():
        print(f"tui {name}: colours {case['gens']}, repaints {case['repaints']}, stale while moving "
              f"{case['stale_moving']}, held frames {len(case['held'])}, bare (frame, right, bottom) "
              f"{case['bare_px']} px against rest {case['bare_rest_px']}, repaint to screen {case['repaint_ms']} ms")
    if "tui_problem" in summary:
        print(f"tui (rule 13): {summary['tui_problem'] or 'ok'}")
    for name, case in summary.get("remote", {}).get("phases", {}).items():
        print(f"remote {name}: block off its projection by at most {case['largest_off_px']} px "
              f"(frame {case['at_frame']}), held frames {case['held_frames']}, scale x{case['scale_change']:.3f}")
    for name, case in summary.get("remote", {}).get("inputs", {}).items():
        print(f"remote {name}: {json.dumps(case)[:240]}")
    if "remote_problem" in summary:
        print(f"remote owner (rules 15, 16): {summary['remote_problem'] or 'ok'}")
    for name, case in summary.get("typing", {}).items():
        print(f"typing {name}: {json.dumps(case)[:400]}")
        if "raw" in case:
            bounds = [{k: b.get(k) for k in ("valid", "interval", "continuity_px", "continuity_linear_px", "raw_bound_px", "why")
                       if k in b}
                      if b else None for b in case.get("idle_boundary", [])]
            print(f"typing {name} across the idle boundary: raw repeat {case['raw']['repeat']['px']:.3f} px, "
                  f"gap {case['raw']['gap']['px']:.3f} px; validated repeat {case['repeat']['px']:.3f} px, "
                  f"gap {case['gap']['px']:.3f} px (piecewise rows {case['repeat']['piecewise']}, "
                  f"{case['gap']['piecewise']}); boundaries {json.dumps(bounds)}")
    for name, case in summary.get("fit_pan", {}).items():
        print(f"fit {name}: {json.dumps(case)[:400]}")
    if "fit_pan_problem" in summary:
        print(f"interrupted Fit to Main View (rule 18): {summary['fit_pan_problem'] or 'ok'}")
    for name, case in summary.get("panel_open", {}).items():
        print(f"panel {name}: {json.dumps(case)}")
    if "panel_open_problem" in summary:
        print(f"Agents opened into hidden docks (rule 19): {summary['panel_open_problem'] or 'ok'}")
    if "typing_problem" in summary:
        print(f"typing camera across Cmd+B (rule 17): {summary['typing_problem'] or 'ok'}")
    for name, events in summary.get("typing_holds", {}).items():
        print(f"typing hold {name}: {json.dumps(events)[:300]}")
    for name, case in summary.get("typing_fresh", {}).items():
        print(f"typing fresh {name}: {json.dumps({k: v for k, v in case.items() if k != 'holds'})[:300]}")
    if summary.get("typing_fresh"):
        print(f"fresh key after Cmd+B ends the hold (rule 20): {summary['typing_fresh_problem'] or 'ok'}")
    if status == "pass":
        print("PASS every Cmd+B frame moves toward where it lands")
        return 0
    if status == "fail":
        print("FAIL a Cmd+B frame jumps; see dock-toggle-result.json and the named PNG")
        return 1
    print(f"INVALID {status}")
    return 2


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--world", choices=("flat-2d", "flat-3d"), default="flat-2d")
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--renderer", choices=("wgpu", "metal"), help="renderer the binary must report")
    parser.add_argument("--verify-only", action="store_true", help="re-check an existing evidence directory")
    parser.add_argument("--backdrop", default=EDGE_BACKDROP,
                        help="the world's colour for rule 12 (`--bg=`), or none for the world's own")
    parser.add_argument("--tui", action="store_true",
                        help="opt-in: a SIGWINCH-repainting TUI in the pane, Main View phases only (rule 13)")
    parser.add_argument("--tui-split", action="store_true", help="with --tui: two panes side by side in Main View")
    parser.add_argument("--tui-delay-ms", type=int, default=0,
                        help="with --tui: wait this long between the clear and the drawing (a slow app; rule 13 "
                             "must then report the gap)")
    parser.add_argument("--tui-silent", action="store_true",
                        help="with --tui: split, the second pane a silent shell program (`cat`, primary screen) "
                             "that never repaints: no slide may wait for it")
    parser.add_argument("--typing", action="store_true",
                        help="opt-in: a key press in Main View, then Cmd+B, against the typing camera's own "
                             "motion without it (rule 17); its phases only")
    parser.add_argument("--typing-fixed-step", action="store_true",
                        help="with --typing: every typing frame advances the camera by exactly one 50 ms step, "
                             "and runs are compared step for step")
    parser.add_argument("--typing-navigated", action="store_true",
                        help="with --typing: each phase starts zoomed out of Main View by Cmd+wheel notches")
    parser.add_argument("--fit-pan", action="store_true",
                        help="with --remote-owner: Fit to Main View after a zoomed-out Cmd+B, interrupted by a "
                             "drag pan, then a return to Main View with the owner quiet (rule 18); its phases only")
    parser.add_argument("--panel-open", action="store_true",
                        help="opt-in: with the docks hidden, Agents' menu action opens it, against Cmd+B; in Main "
                             "View and zoomed out (rule 19); its phases only")
    parser.add_argument("--remote-owner", action="store_true",
                        help="opt-in: another private client owns Beta's Main area, so the app letterboxes it; "
                             "Main View phases only (rule 15)")
    layout = parser.add_mutually_exclusive_group()
    layout.add_argument("--typing-tiled", action="store_true",
                        help="check typing and dock timing with two wired Main View tiles")
    layout.add_argument("--typing-linked", action="store_true",
                        help="check a visible wire and the right pane through a navigated Flat 3D key press")
    layout.add_argument("--typing-ownership", action="store_true",
                        help="check the blue spawn link without any graph edges during Flat 3D typing")
    args = parser.parse_args()
    if args.typing_linked or args.typing_tiled or args.typing_ownership:
        if args.world != "flat-3d" or args.backdrop != EDGE_BACKDROP:
            parser.error("Wired typing needs --world flat-3d and the default green backdrop")
        args.typing = args.typing_fixed_step = args.typing_navigated = True
    if sum((args.remote_owner, args.tui, args.typing, args.panel_open)) > 1:
        parser.error("--remote-owner, --tui, --typing and --panel-open are separate runs")
    if (args.typing_fixed_step or args.typing_navigated) and not args.typing:
        parser.error("--typing-fixed-step and --typing-navigated need --typing")
    if args.fit_pan and not args.remote_owner:
        parser.error("--fit-pan needs --remote-owner")
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft"))
    if not args.verify_only:
        backdrop = None if args.backdrop.lower() == "none" else args.backdrop
        tui = dict(split=args.tui_split or args.tui_silent, delay_ms=args.tui_delay_ms,
                   silent=args.tui_silent) if args.tui else None
        try:
            run(args.gpui.resolve(), args.evidence.resolve(), args.world, backdrop, tui, args.remote_owner, args.typing,
                args.typing_fixed_step, args.typing_navigated, args.fit_pan, args.panel_open, linked=args.typing_linked,
                tiled=args.typing_tiled, ownership=args.typing_ownership)
        except checks.Invalid as problem:
            print(f"INVALID {problem}")
            raise SystemExit(2)
    raise SystemExit(verify(args.evidence.resolve(), args.renderer, require_linked=args.typing_linked,
                            require_tiled=args.typing_tiled, require_ownership=args.typing_ownership))


if __name__ == "__main__":
    main()
