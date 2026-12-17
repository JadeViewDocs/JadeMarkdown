package run.jade.markdown;

import android.graphics.Rect;
import android.view.ActionMode;
import android.view.Menu;
import android.view.MenuItem;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewParent;

/** Android chrome only. Touch handles use caret points for the last presented frame. */
final class SelectionControls {
    private static final int COPY = android.R.id.copy, SELECT_ALL = android.R.id.selectAll;
    private final JadeMarkdownView view;
    private final FramePump pump;
    private SelectionChrome.Frame frame;
    private int pointer = -1;
    private float offsetX, offsetY;
    private boolean wantMenu;
    private ActionMode menu;

    SelectionControls(JadeMarkdownView view, FramePump pump) {
        this.view = view;
        this.pump = pump;
    }

    void requestMenu() {
        endMenu();
        wantMenu = true;
    }

    void update(SelectionChrome.Frame frame) {
        this.frame = frame;
        if (frame == null) {
            if (pointer == -1 && !pump.selectionDragPending()) wantMenu = false;
            endMenu();
        } else if (pointer == -1 && wantMenu && !pump.selectionDragPending()) {
            // An older frame can finish after UP. The menu belongs to the final sample.
            wantMenu = false;
            if (menu == null && view.hasWindowFocus()) {
                menu = view.startActionMode(actions, ActionMode.TYPE_FLOATING);
            }
        }
        if (menu != null) menu.invalidateContentRect();
    }

    void reset() {
        if (pointer != -1) allowParent();
        pointer = -1;
        wantMenu = false;
        pump.cancelSelectionDrag();
        update(null);
    }

    boolean onTouch(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            int handle = hit(event.getX(), event.getY());
            if (handle < 0 || !pump.beginSelectionDrag(handle == 0)) return false;
            pointer = event.getPointerId(0);
            offsetX = event.getX() - frame.carets[handle * 2];
            // Hit the glyph just above the grab point, not the teardrop below it.
            offsetY = event.getY() - (frame.carets[handle * 2 + 1] - dp(2));
            wantMenu = false;
            endMenu();
            ViewParent parent = view.getParent();
            if (parent != null) parent.requestDisallowInterceptTouchEvent(true);
            return true;
        }
        if (pointer == -1) return false;
        int i = event.findPointerIndex(pointer);
        if (i < 0 || action == MotionEvent.ACTION_CANCEL) {
            pump.cancelSelectionDrag();
            pointer = -1;
            allowParent();
            return true;
        }
        boolean end = action == MotionEvent.ACTION_UP
                || (action == MotionEvent.ACTION_POINTER_UP && event.getActionIndex() == i);
        if (action == MotionEvent.ACTION_MOVE || end) {
            pump.moveSelection(event.getX(i) - offsetX, event.getY(i) - offsetY, end);
        }
        if (end) {
            pointer = -1;
            wantMenu = true;
            allowParent();
        }
        return true;
    }

    private int hit(float x, float y) {
        if (frame == null) return -1;
        int best = -1;
        float distance = Float.POSITIVE_INFINITY;
        int padding = dp(3);
        for (int i = 0; i < 2; i++) {
            Rect bounds = frame.handles[i];
            if (bounds == null) continue;
            if (x < bounds.left - padding || x >= bounds.right + padding
                    || y < bounds.top - padding || y >= bounds.bottom + padding) continue;
            float score = Math.abs(x - bounds.exactCenterX()) + Math.abs(y - bounds.exactCenterY());
            if (score < distance) { best = i; distance = score; }
        }
        return best;
    }

    private int dp(int n) { return Math.round(view.getResources().getDisplayMetrics().density * n); }

    private void allowParent() {
        ViewParent parent = view.getParent();
        if (parent != null) parent.requestDisallowInterceptTouchEvent(false);
    }

    private void endMenu() {
        ActionMode old = menu;
        menu = null;
        if (old != null) old.finish();
    }

    private final ActionMode.Callback2 actions = new ActionMode.Callback2() {
        @Override public boolean onCreateActionMode(ActionMode mode, Menu entries) {
            entries.add(0, COPY, 0, android.R.string.copy).setShowAsAction(MenuItem.SHOW_AS_ACTION_IF_ROOM);
            entries.add(0, SELECT_ALL, 1, android.R.string.selectAll)
                    .setShowAsAction(MenuItem.SHOW_AS_ACTION_IF_ROOM);
            return true;
        }

        @Override public boolean onPrepareActionMode(ActionMode mode, Menu entries) { return false; }

        @Override public boolean onActionItemClicked(ActionMode mode, MenuItem item) {
            if (item.getItemId() == COPY) {
                item.setEnabled(false);
                view.copySelectionFromMenu(copied -> {
                    if (menu != mode) return;
                    if (copied) mode.finish();
                    else item.setEnabled(true);
                });
                return true;
            }
            if (item.getItemId() == SELECT_ALL) {
                view.selectAll();
                return true;
            }
            return false;
        }

        @Override public void onDestroyActionMode(ActionMode mode) {
            if (menu == mode) menu = null;
        }

        @Override public void onGetContentRect(ActionMode mode, View target, Rect out) {
            boolean set = false;
            for (int i = 0; frame != null && i < 2; i++) {
                Rect bounds = frame.handles[i];
                if (bounds == null) continue;
                int x = Math.round(frame.carets[2 * i]), y = Math.round(frame.carets[2 * i + 1]);
                int left = Math.min(x - 1, bounds.left), right = Math.max(x + 1, bounds.right);
                int top = Math.max(0, y - dp(24)), bottom = Math.min(target.getHeight(), bounds.bottom);
                if (set) out.union(left, top, right, bottom);
                else out.set(left, top, right, bottom);
                set = true;
            }
            if (!set) {
                int x = target.getWidth() / 2, y = target.getHeight() / 2;
                out.set(x - 1, y - 1, x + 1, y + 1);
            }
        }
    };
}
