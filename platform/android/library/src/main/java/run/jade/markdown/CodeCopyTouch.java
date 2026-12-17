package run.jade.markdown;

import android.view.MotionEvent;

/** A code Copy tap is captured against the last posted frame, not speculative layout. */
final class CodeCopyTouch {
    static final int MAX_TARGETS = 128;
    static final int FIELDS = 5;
    private static final float[] EMPTY = new float[0];
    private float[] targets = EMPTY;
    private int pointer = -1, captured = -1, pressed = -1;

    void present(float[] frame) { targets = frame == null ? EMPTY : frame; }
    void clear() { present(null); pointer = captured = pressed = -1; }
    int pressed() { return pressed; }

    boolean onTouch(MotionEvent event, FramePump pump) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            if (event.isFromSource(android.view.InputDevice.SOURCE_MOUSE)
                    && (event.getButtonState() & MotionEvent.BUTTON_PRIMARY) == 0
                    && event.getButtonState() != 0) return false;
            int hit = hit(event.getX(), event.getY());
            if (hit < 0) return false;
            pointer = event.getPointerId(0);
            captured = pressed = hit;
            pump.cancelFling();
            pump.copyVisualChanged();
            return true;
        }
        if (pointer < 0) return false;
        if (action == MotionEvent.ACTION_CANCEL || action == MotionEvent.ACTION_POINTER_DOWN) {
            captured = -1;
            if (pressed >= 0) {
                pressed = -1;
                pump.copyVisualChanged();
            }
            if (action == MotionEvent.ACTION_CANCEL) pointer = -1;
            return true;
        }
        int i = event.findPointerIndex(pointer);
        int hit = i < 0 ? -1 : hit(event.getX(i), event.getY(i));
        if (action == MotionEvent.ACTION_UP) {
            int accepted = captured >= 0 && captured == hit ? captured : -1;
            pointer = captured = pressed = -1;
            pump.copyVisualChanged();
            if (accepted >= 0) pump.copyDisplayedCode(accepted);
        } else if (action == MotionEvent.ACTION_MOVE) {
            int next = captured == hit ? captured : -1;
            if (next != pressed) {
                pressed = next;
                pump.copyVisualChanged();
            }
        }
        return true;
    }

    private int hit(float x, float y) {
        for (int i = 0; i + FIELDS <= targets.length; i += FIELDS) {
            if (x >= targets[i+1] && y >= targets[i+2] && x < targets[i+3] && y < targets[i+4]) {
                return (int)targets[i];
            }
        }
        return -1;
    }
}
