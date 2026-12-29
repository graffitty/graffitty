import time

from _touch import KEYBOARD, TEXT_SIZE, TOUCH, Finger, calm, double_tap, key, key_look, python, released

SETUP = TOUCH
# Prints every mouse report it gets, as MOUSE_<button>_<M or m>.
PROGRAM = r"""import os,tty,termios,re
old=termios.tcgetattr(0)
try:
 tty.setraw(0)
 os.write(1,b'\x1b[?1003h\x1b[?1006h\x1b[2J\x1b[HMOUSE_READY\r\n')
 data=b''
 while True:
  packet=os.read(0,4096)
  if b'\x03' in packet: break
  data+=packet
  matches=list(re.finditer(rb'\x1b\[<(\d+);\d+;\d+([mM])',data))
  for m in matches: os.write(1,b'MOUSE_'+m[1]+b'_'+m[2]+b' ')
  if matches: data=data[matches[-1].end():]
finally:
 os.write(1,b'\x1b[?1003l\x1b[?1006l')
 termios.tcsetattr(0,termios.TCSANOW,old)
"""


def play(t):
    pane = t.state()["pane"]
    python(t, PROGRAM, "MOUSE_READY")
    calm(t)
    centre = lambda: t.find(f"terminal-surface-{pane}").at(.5, .7)
    reports = lambda: t.text(pane).split("MOUSE_READY")[1].replace("\n", "").split()
    seen = 0

    def new():
        """The reports since the last call, once they stop coming."""
        nonlocal seen
        t.settle()
        fresh = reports()[seen:]
        seen += len(fresh)
        return fresh

    def later():
        time.sleep(.5)  # A finger's pause, so the next tap is not a double tap.

    t.say("Swipe, double-tap, double-tap and drag, long-press")
    at = centre()
    t.swipe(at, (at[0] + 30, at[1]))
    got = new()
    t.check("MOUSE_0_M" not in got and "MOUSE_32_M" not in got, f"A one-finger swipe sends no press or drag ({got})")
    later()
    double_tap(t, at)
    t.soon(lambda: {"MOUSE_0_M", "MOUSE_0_m"} <= set(reports()[seen:]), "A double tap arrives as click and release")
    new()
    later()
    t.tap(at)
    time.sleep(.06)
    Finger(t, at).by(35, 0).lift()
    t.soon(lambda: "MOUSE_32_M" in reports()[seen:], "A double-tap drag arrives as motion with the button held")
    new()
    later()
    t.tap(at, hold=.7)
    t.soon(lambda: "MOUSE_2_M" in reports()[seen:], "A long press arrives as a right click")
    new()

    t.say("Ctrl on the key strip, then a mouse drag")
    t.tap(KEYBOARD)
    t.wait(lambda: t.has("touch-keys"), "The key strip opens")
    t.settle()
    t.check(not t.has("touch-key-17") and t.find("touch-keys").bounds[3] <= 40, "The strip is compact, with no Cmd key")
    t.shot("strip")
    at = centre()
    t.move(at)
    ctrl, alt = key_look(t, "ctrl"), key_look(t, "alt")
    new()
    key(t, "ctrl")
    t.check(key_look(t, "ctrl") != ctrl, "Ctrl is armed before touching chrome")
    t.tap(TEXT_SIZE)
    t.check(key_look(t, "ctrl") != ctrl, "The text-size control leaves Ctrl armed")
    t.tap(TEXT_SIZE)
    t.tap(t.find(f"pane-header-{pane}").at(.3))
    t.check(key_look(t, "ctrl") != ctrl, "A pane header tap leaves the content modifier armed")
    t.move(at)
    t.press()
    t.check(key_look(t, "ctrl") == ctrl, "The content press claims Ctrl immediately")
    t.move((at[0] + 24, at[1]))
    t.release()
    t.soon(lambda: {"MOUSE_16_M", "MOUSE_48_M", "MOUSE_16_m"} <= set(reports()[seen:]), "The armed Ctrl lasts through press, drag and release")
    got = new()
    t.check(not {"MOUSE_0_M", "MOUSE_32_M", "MOUSE_0_m"} & set(got), f"No part of the drag arrives without Ctrl ({got})")
    t.check(key_look(t, "ctrl") == ctrl, "The release leaves Ctrl idle")
    t.say("Lock Alt, click twice, unlock it")
    key(t, "alt")
    key(t, "alt")
    t.move(at)
    for _ in range(2):
        t.click(at)
        later()
    t.soon(lambda: min(reports()[seen:].count("MOUSE_8_M"), reports()[seen:].count("MOUSE_8_m")) >= 2, "The locked Alt applies to both clicks")
    t.check(key_look(t, "alt") != alt, "Alt is still locked")
    key(t, "alt")
    t.check(key_look(t, "alt") == alt, "A third tap unlocks it")
    key(t, "ctrl")
    t.tap(KEYBOARD)
    t.wait(lambda: not t.has("touch-keys"), "The strip closes")
    t.settle()
    new()
    t.click(centre())
    t.soon(lambda: {"MOUSE_0_M", "MOUSE_0_m"} <= set(reports()[seen:]), "A hidden strip contributes no Ctrl")
    t.keys("ctrl+c")
    released(t, pane)
