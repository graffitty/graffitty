# Program notifications and the visual bell

A helper made by the case receives the desktop notifications, so nothing appears or sounds
on this computer. Never use the person's clipboard or keyboard. The case runs on macOS;
Windows is not covered.

## Inspect notifications and activate the owning pane

Look at the Terminal Bell controls in `bell-dialog`: visual bell duration/color and audible preference must be readable and fit without overlapping text. State-only visibility is insufficient.

Require exact OSC99 capability, alive, activation and close replies through the real raw PTY. The capability reply must precede DA1 when both probes occur in the same application write. Activating a notification after another tab gains focus must select the original live pane without replacing its PID. Replacement, expiry, consumed keys and closed-owner keys must reject stale activation. Headless delivery must not launch OS helpers.

## Inspect visual bell lifetime

Compare `bell-before` and `bell-after` with the video between them. The actual terminal pixels must tint at the peak, diminish at the middle and return to baseline after the configured duration. The terminal contents, title and camera framing must remain readable and stable. A BEL terminating OSC9 must not trigger the bell callback. Enabling audible preference must request a sound; the case does not play it.

The system's permission prompts, its sound and its focus changes are not covered.
