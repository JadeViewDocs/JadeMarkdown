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
    private FontProfile fontProfile = FontProfile.DEFAULT;
    private boolean visible, dirty, scheduled, inFlight, hitting, presented, copying;
    private boolean dark, toolbar = true;
    private int width, height, flingY, directions;
    private float delta, zoom = 1;
    private long epoch;
    private final SemanticDemand semanticDemand = new SemanticDemand();
    private long readingSemantics;
    private long pendingSemanticScroll;
    private long requests, callbacks, frames;
    private long dragSerial, dragTime;
    private boolean dragging, dragStart;
    private RenderWorker.Drag drag;

    FramePump(JadeMarkdownView owner) {
        this.owner = owner;
        fling = new OverScroller(owner.getContext());
    }

    void attach() {
        if (worker != null) return;
        worker = new RenderWorker(this, owner.getHolder(), owner.selectionChrome(), semanticDemand);
        worker.setSource(source);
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
            owner.clearCodeCopy();
            if (scheduled) vsync.removeFrameCallback(this);
            scheduled = false;
            cancelFling();
            cancelSelectionDrag();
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
        cancelSelectionDrag();
        source = new RenderWorker.Source(text, root);
        if (worker != null) worker.setSource(source);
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

    void fonts(FontProfile profile) {
        if (fontProfile == profile) return;
        fontProfile = profile;
        changed();
    }

    @Override public void fontsFinished(RenderWorker origin, FontProfile profile, String error) {
        if (worker == origin && fontProfile == profile) owner.fontResult(error);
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
        owner.clearCodeCopy();
        cancelFling();
        pendingSemanticScroll = 0;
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

    boolean beginSelectionDrag(boolean start) {
        if (!visible || !presented) return false;
        cancelFling();
        dragStart = start;
        dragging = true;
        dragSerial++;
        dragTime = 0;
        drag = null;
        return true;
    }

    void moveSelection(float x, float y, boolean end) {
        if (!dragging || !Float.isFinite(x) || !Float.isFinite(y)) return;
        drag = new RenderWorker.Drag(dragSerial, dragStart, x, y);
        if (end) dragging = false;
        request();
    }

    void cancelSelectionDrag() {
        dragging = false;
        drag = null;
        dragTime = 0;
    }

    boolean selectionDragPending() { return dragging || drag != null; }

    private float edgeScroll() {
        if (!dragging || drag == null || !presented) return 0;
        float density = owner.getResources().getDisplayMetrics().density;
        float band = Math.min(height * .2f, 32 * density);
        if (band <= 0) return 0;
        float fraction = drag.y < band ? (drag.y - band) / band
                : drag.y > height - band ? (drag.y - height + band) / band : 0;
        if (fraction == 0 || atEdge(fraction)) return 0;
        return Math.max(-1, Math.min(1, fraction)) * 480 * density;
    }

    private void request() {
        requests++;
        dirty = true;
        schedule();
    }

    private void schedule() {
        if (visible && source != null && !scheduled && !inFlight
                && (dirty || !fling.isFinished() || edgeScroll() != 0)) {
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
        float speed = edgeScroll();
        if (speed != 0) {
            float seconds = dragTime == 0 ? .016f :
                    Math.min(.05f, (frameTimeNanos - dragTime) * 1.0e-9f);
            delta += speed * seconds;
            dragTime = frameTimeNanos;
        } else {
            dragTime = 0;
        }
        if (!dirty && delta == 0) {
            schedule();
            return;
        }
        DisplayMetrics metrics = owner.getResources().getDisplayMetrics();
        float fontScale = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 15, metrics)
                / (15 * metrics.density);
        float textScale = Math.max(.25f, Math.min(6f, fontScale * zoom));
        long semantics = owner.semanticClient() ? semanticDemand.current() : 0;
        boolean reportScroll = semantics != 0 && pendingSemanticScroll == semantics;
        pendingSemanticScroll = 0;
        worker.postFrame(new RenderWorker.Frame(source, width, height, metrics.density, textScale,
                delta, dark, toolbar, epoch, drag, fontProfile, semantics, reportScroll, owner.pressedCodeCopy()));
        if (!dragging) drag = null; // Include the final UP sample once.
        delta = 0;
        dirty = false;
        inFlight = true;
    }

    @Override public void frameFinished(RenderWorker origin, long id, int edges,
                                        SelectionChrome.Frame handles, String semantics, int scrollDelta,
                                        float[] copy, String failure) {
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
                owner.selectionFrame(handles);
                owner.presentCodeCopy(copy);
                if (semantics != null) {
                    owner.semanticFrame(semantics, edges);
                    if (scrollDelta != 0) owner.semanticScrolled(scrollDelta);
                } else if (owner.semanticClient()) {
                    // TalkBack can subscribe while this frame is already in flight.
                    // It has no semantic snapshot; read the presented layout without repainting.
                    requestSemanticFrame();
                }
                if (!fling.isFinished() && atEdge(fling.getFinalY())) cancelFling();
            }
        }
        // A hidden or replaced Surface is retried only on its next lifecycle callback.
        schedule();
    }

    void subscribeSemanticDemand() { semanticDemand.subscribe(); }

    void releaseSemanticDemand() { semanticDemand.unsubscribe(); }

    void requestSemanticFrame() {
        final long client = semanticDemand.current();
        if (client == 0 || !visible || readingSemantics == client || inFlight || dirty || !presented) return;
        final RenderWorker origin = worker;
        final long requestEpoch = epoch, frame = frames;
        readingSemantics = client;
        origin.postSemanticRead(requestEpoch, client, (changed, result, error) -> {
            if (readingSemantics == client) readingSemantics = 0;
            if (semanticDemand.accepts(client) && worker == origin && visible
                    && epoch == requestEpoch && frames == frame && !inFlight) {
                owner.semanticFrame(result, directions);
            }
        });
    }

    boolean semanticScroll(boolean forward) {
        long client = semanticDemand.current();
        if (client == 0 || !visible || !presented || atEdge(forward ? 1 : -1)) return false;
        cancelFling();
        pendingSemanticScroll = client;
        scroll((forward ? 1 : -1) * height * .85f);
        return true;
    }

    boolean semanticReveal(long block, long part, long fragment, boolean forward, java.util.function.Consumer<String> done) {
        if (!visible || !presented || inFlight || dirty) return false;
        final RenderWorker origin = worker;
        final long frameEpoch = epoch;
        cancelFling();
        origin.postSemanticReveal(frameEpoch, semanticDemand.current(), block, part, fragment, forward, (changed, target, failure) -> {
            if (worker != origin || epoch != frameEpoch || !visible) { done.accept(null); return; }
            if (failure != null) owner.failure(failure);
            done.accept(target);
            if (changed) request();
        });
        return true;
    }

    boolean semanticSelection(long block, long part, long fragment, int start, int end, java.util.function.Consumer<Boolean> done) {
        if (!visible || !presented || inFlight) return false;
        final RenderWorker origin = worker;
        final long frameEpoch = epoch;
        origin.postSemanticSelection(frameEpoch, semanticDemand.current(), block, part, fragment, start, end, (changed, result, failure) -> {
            if (worker != origin || epoch != frameEpoch || !visible) { done.accept(false); return; }
            if (failure != null) owner.failure(failure);
            if (changed) request();
            done.accept(result != null && failure == null);
        });
        return true;
    }

    boolean activateSemantic(long block, long part, int action) {
        if (!visible || !presented || hitting || dirty || inFlight) return false;
        hitting = true;
        worker.postSemanticAction(epoch, semanticDemand.current(), block, part, action);
        return true;
    }

    void copyVisualChanged() { if (visible) request(); }

    void copyDisplayedCode(int block) {
        if (!visible || !presented || copying) return;
        RenderWorker origin = worker;
        RenderWorker.Source document = source;
        long frameEpoch = epoch;
        copying = true;
        origin.postCodeCopy(document, frameEpoch, block, (changed, action, failure) -> {
            copying = false;
            if (worker != origin || source != document || epoch != frameEpoch || !visible) return;
            if (failure != null) owner.failure(failure);
            else if (action != null) owner.dispatchAction(action);
        });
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
        else if (action != null) {
            if (action.charAt(0) == 'W' || action.charAt(0) == 'S') request();
            owner.dispatchAction(action);
        }
    }

    void selection(RenderWorker.Selection operation, JadeMarkdownView.SelectionCallback callback) {
        final RenderWorker origin = worker;
        final RenderWorker.Source document = source;
        if (origin == null || document == null) {
            if (callback != null) callback.onText("");
            return;
        }
        origin.postSelection(document, operation, (changed, text, failure) -> {
            // Drop old document results, especially delayed clipboard writes.
            boolean current = worker == origin && source == document;
            if (current && changed) request();
            if (current && failure != null) owner.failure(failure);
            if (callback != null) callback.onText(current && failure == null ? text : "");
        });
    }

    /** Read the selection for an explicit native menu command. Never silently drop it. */
    void readSelectionForCopy(RenderWorker.SelectionDone done) {
        RenderWorker origin = worker;
        RenderWorker.Source document = source;
        if (origin == null || document == null) {
            done.complete(false, "", "The selected document is no longer open");
            return;
        }
        if (!origin.postSelection(document, RenderWorker.Selection.READ, (changed, text, failure) -> {
            if (worker != origin || source != document) {
                done.complete(false, "", "The selected document changed before copying");
            } else {
                done.complete(false, text, failure);
            }
        })) {
            done.complete(false, "", "The reader is no longer active");
        }
    }

    JadeMarkdownView.FrameStats snapshot() {
        return new JadeMarkdownView.FrameStats(requests, callbacks, worker == null ? 0 : worker.paints(),
                frames, worker == null ? 0 : worker.bitmapBytes(),
                !scheduled && !inFlight && !hitting && (!visible || source == null || !dirty) && fling.isFinished());
    }
}
