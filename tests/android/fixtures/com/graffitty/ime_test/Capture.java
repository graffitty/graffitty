package com.graffitty.ime_test;

import com.graffitty.input.TerminalIme;
import java.util.ArrayList;
import java.util.List;

/** Records everything the editor reports, in call order. */
final class Capture implements TerminalIme.Sink {
    /** generation, committed, preview, key, modifiers, unicode, beforeSharedKey */
    static final List<Object[]> events = new ArrayList<>();
    /** generation, result */
    static final List<Object[]> images = new ArrayList<>();
    static final List<Integer> heights = new ArrayList<>();
    /** generation, session, sequence, operation, bit */
    static final List<Object[]> modifierCommands = new ArrayList<>();
    /** generation, session, sequence, code, meta, unicode, edge */
    static final List<Object[]> sharedKeys = new ArrayList<>();

    @Override public void event(int generation, String committed, String preview, int key, int modifiers,
            int unicode, boolean beforeSharedKey) {
        events.add(new Object[]{generation, committed, preview, key, modifiers, unicode, beforeSharedKey});
    }
    @Override public void image(int generation, String result) { images.add(new Object[]{generation, result}); }
    @Override public void keyboardHeight(int height) { heights.add(height); }
    @Override public void modifierCommand(int generation, String session, int sequence, String operation, int bit) {
        modifierCommands.add(new Object[]{generation, session, sequence, operation, bit});
    }
    @Override public void sharedKey(int generation, String session, int sequence, int code, int meta, int unicode,
            int edge) {
        sharedKeys.add(new Object[]{generation, session, sequence, code, meta, unicode, edge});
    }
}
