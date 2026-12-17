package run.jade.markdown;

import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Choreographer;
import android.widget.OverScroller;

/**
 * Main-thread mailbox. A VSYNC callback is requested only for fresh input or a finite fling.
 * Receiving more input while a frame is running updates the mailbox, not the worker queue.
 */
final class FramePump implements RenderWorker.Client, Choreographer.FrameCallback {
    private final JadeMarkdownView owner;
    private final OverScroller fling;
    private final Choreographer vsync = Choreographer.getInstance();
    private RenderWorker worker;
    private RenderWorker.Source source;
    private boolean visible, dirty, scheduled, inFlight, hitting, presented;
    private boolean dark, toolbar = true;
    private int width, height, flingY, directions;
    private float delta, zoom = 1;
    private long epoch;
    private long requests, callbacks, frames;

    FramePump(JadeMarkdownView owner) {
        this.owner = owner;
        fling = new OverScroller(owner.getContext());
    }

    void attach() {
        if (worker != null) return;
        worker = new RenderWorker(this, owner.getHolder());
        worker.invalidate(++epoch);
    }

    void detach() {
        if (worker == null) return;
        visibility(false, 0, 0);
        worker.invalidate(++epoch);
        worker.close();
        worker = null;
        hitting = inFlight = false;
    }

    void visibility(boolean show, int w, int h) {
        boolean ready = show && worker != null && w > 0 && h > 0;
        if (!ready) {
            if (!visible) return;
            visible = false;
            if (scheduled) vsync.removeFrameCallback(this);
            scheduled = false;
            cancelFling();
            delta = 0;
            presented = false;
            worker.invalidate(++epoch);
            worker.suspend();
        } else if (!visible || w != width || h != height) {
            width = w;
            height = h;
            visible = true;
            changed();
        }
    }

    void setSource(String text, String root) {
        source = new RenderWorker.Source(text, root);
        delta = 0;
        changed();
    }

    void dark(boolean value) {
        if (dark == value) return;
        dark = value;
        changed();
    }

    void toolbar(boolean value) {
        if (toolbar == value) return;
        toolbar = value;
        changed();
    }

    float zoom() { return zoom; }

    void zoom(float value) {
        if (!Float.isFinite(value)) throw new IllegalArgumentException("Invalid zoom");
        value = Math.max(0.65f, Math.min(2.5f, value));
        if (zoom == value) return;
        zoom = value;
        // Unlike a new document/Surface, a newer pinch sample does not make an
        // already-running frame unsafe to present. Cancelling it every time can
        // leave the display frozen for a whole gesture on low-power devices.
        cancelFling();
        request();
    }

    void changed() {
        cancelFling();
        presented = false;
        if (worker != null) worker.invalidate(++epoch);
        request();
    }

    void scroll(float dy) {
        if (!visible || !Float.isFinite(dy) || dy == 0) return;
        if (presented && !inFlight && delta == 0 && atEdge(dy)) return;
        delta += dy;
        request();
    }

    void cancelFling() {
        if (!fling.isFinished()) fling.forceFinished(true);
    }

    private boolean atEdge(float dy) {
        return (directions & (dy < 0 ? 1 : 2)) == 0;
    }

    void startFling(float velocity) {
        if (!visible || !presented || atEdge(velocity)) return;
        flingY = 0;
        fling.fling(0, 0, 0, Math.round(velocity), 0, 0, -height * 10, height * 10);
        request();
    }

    private void request() {
        requests++;
        dirty = true;
        schedule();
    }

    private void schedule() {
        if (visible && source != null && !scheduled && !inFlight && (dirty || !fling.isFinished())) {
            scheduled = true;
            vsync.postFrameCallback(this);
        }
    }

    @Override public void doFrame(long frameTimeNanos) {
        scheduled = false;
        if (!visible || inFlight) return;
        callbacks++;
        if (!fling.isFinished() && fling.computeScrollOffset()) {
            delta += fling.getCurrY() - flingY;
            flingY = fling.getCurrY();
        }
        if (!dirty && delta == 0) {
            schedule();
            return;
        }
        DisplayMetrics metrics = owner.getResources().getDisplayMetrics();
        float fontScale = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 15, metrics)
                / (15 * metrics.density);
        float textScale = Math.max(.25f, Math.min(6f, fontScale * zoom));
        worker.postFrame(new RenderWorker.Frame(source, width, height, metrics.density, textScale,
                delta, dark, toolbar, epoch));
        delta = 0;
        dirty = false;
        inFlight = true;
    }

    @Override public void frameFinished(RenderWorker origin, long id, int edges, String failure) {
        if (worker != origin) return;
        inFlight = false;
        if (visible && id == epoch) {
            if (failure != null) {
                presented = false;
                cancelFling();
                owner.failure(failure);
            } else if (edges >= 0) {
                frames++;
                presented = true;
                directions = edges;
                if (!fling.isFinished() && atEdge(fling.getFinalY())) cancelFling();
            }
        }
        // A hidden or replaced Surface is retried only on its next lifecycle callback.
        schedule();
    }

    void hit(float x, float y, boolean longPress) {
        if (!visible || !presented || hitting || dirty || inFlight) return;
        hitting = true;
        worker.postHit(epoch, x, y, longPress);
    }

    @Override public void hitFinished(RenderWorker origin, long id, String action, String failure) {
        if (worker != origin) return;
        hitting = false;
        if (!visible || id != epoch || dirty || inFlight) return;
        if (failure != null) owner.failure(failure);
        else if (action != null) owner.dispatchAction(action);
    }

    JadeMarkdownView.FrameStats snapshot() {
        return new JadeMarkdownView.FrameStats(requests, callbacks, worker == null ? 0 : worker.paints(),
                frames, worker == null ? 0 : worker.bitmapBytes(),
                !scheduled && !inFlight && !hitting && (!visible || source == null || !dirty) && fling.isFinished());
    }
}
