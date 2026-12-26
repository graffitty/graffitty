"""Colours in the Appearance and Effects dialogs: "none", defaults that match
what is drawn, and the eyedropper.

Not covered: the system's own screen picker, which the test app replaces."""
import sys
import tomllib
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "integration"))
from _form import APPEARANCE, Form, Tty  # noqa: E402
from effects import FIELDS, Effects  # noqa: E402

NONE = """[effects]
profile = "off"
[terminal]
foreground = "#ff8800"
selection_background = "none"
selection_foreground = "none"
text_outline_color = "none"
"""
SETUP = {"client": NONE}
APPLIED = "Appearance applied to this window."


def remembered(t):
    found = list(t.home.rglob("remembered.toml"))
    return tomllib.loads(found[0].read_text()) if found else {}


def picks(t, swatch, color):
    """Open a swatch's picker and take `color` from the screen; None cancels."""
    t.ask("screen-color", color=color)
    t.click(swatch)
    t.click(t.wait(lambda: t.has("color-eyedropper") and t.find("color-eyedropper"), "The picker has an eyedropper", quiet=True))
    t.settle()
    t.shot("eyedropper" if color else "eyedropper-cancelled")
    t.keys("escape")
    t.wait(lambda: not t.has("color-picker"), "Escape closes the picker", quiet=True)


def play(t):
    t.say("Colours set to none")
    with Form(t) as form:
        t.check(form.text("selection_background") == "none", "The selection shows none")
        t.check(form.text("outline_color") == "#000000bf",
                "The outline shows the colour it is drawn in")
        t.check(form.text("cursor_color") == "#ff8800", "An unset cursor colour shows the text's")
        t.check(form.set(cursor_shape="block").apply() == APPLIED, "Apply works")
        form.set(foreground="#00ff00")
        t.check(form.apply() == APPLIED, "Apply works again")
        t.check(form.text("cursor_color") == "#00ff00", "The cursor still follows the text")

    t.say("The eyedropper")
    with Form(t) as form:
        form.text("foreground")
        swatch = lambda: form.show(f"form-color-{APPEARANCE.index('foreground')}")
        picks(t, swatch(), None)
        t.check(form.text("foreground") == "#00ff00", "Cancelling changes nothing")
        picks(t, swatch(), "#9db2d6")
        t.check(form.text("foreground") == "#9db2d6", "A pick fills the field")

    t.say("The blur colour")
    with Effects(t) as form:
        t.check(form.text("blur_color") == "#6f5fa8", "It starts as the colour that is drawn")
        picks(t, form.show(f"effect-color-{FIELDS.index('blur_color')}"), "#9db2d6")
        t.check(form.text("blur_color") == "#9db2d6", "The eyedropper picks it")
        t.check(form.apply() == "Effects applied to this window.", "Apply works")
    tint = lambda: remembered(t).get("effects", {}).get("camera", {}).get("dof_blur_tint")
    t.wait(lambda: tint() == "#9db2d6", f"It is remembered ({tint()})")
    t.relaunch()
    with Effects(t) as form:
        t.check(form.text("blur_color") == "#9db2d6", "It is still there after a restart")
