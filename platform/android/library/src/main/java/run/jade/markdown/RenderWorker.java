package run.jade.markdown;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.view.SurfaceHolder;
import java.nio.charset.StandardCharsets;

/** A bounded producer: one frame in flight; no worker loop, periodic timer or idle indexing. */
final class RenderWorker {
    static final class Source {
        final String text;
        final String root;

        Source(String text, String root) {
            this.text = text;
            this.root = root;
        }
    }

    static final class Drag {
        final long serial;
        final boolean start;
        final float x, y;
        Drag(long serial, boolean start, float x, float y) {
            this.serial = serial;
            this.start = start;
            this.x = x;
            this.y = y;
        }
    }

    static final class Frame {
        final Source source;
        final int width, height;
        final float density, textScale, delta;
        final boolean dark, toolbar;
        final long semantics;
        final boolean reportScroll;
        final long epoch;
        final Drag drag;
        final FontProfile fonts;
        final int pressedCopy;

        Frame(Source source, int width, int height, float density, float textScale, float delta,
              boolean dark, boolean toolbar, long epoch, Drag drag, FontProfile fonts, long semantics,
              boolean reportScroll, int pressedCopy) {
            this.source = source;
            this.width = width;
            this.height = height;
            this.density = density;
            this.textScale = textScale;
            this.delta = delta;
            this.dark = dark;
            this.toolbar = toolbar;
            this.epoch = epoch;
            this.drag = drag;
            this.fonts = fonts;
            this.semantics = semantics;
            this.reportScroll = reportScroll;
            this.pressedCopy = pressedCopy;
        }
    }

    enum Selection { ALL, CLEAR, READ }

    interface SelectionDone {
        void complete(boolean changed, String text, String failure);
    }

    interface Client {
        void frameFinished(RenderWorker worker, long epoch, int directions,
                           SelectionChrome.Frame handles, String semantics, int scrollDelta,
                           float[] copy, String failure);
        void hitFinished(RenderWorker worker, long epoch, String action, String failure);
        void fontsFinished(RenderWorker worker, FontProfile profile, String error);
    }

    private final HandlerThread thread = new HandlerThread("JadeMarkdown");
    private final Handler worker;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Client client;
    private final SurfaceHolder holder;
    private final SelectionChrome chrome;
    private final SemanticDemand semanticDemand;
    private volatile long epoch;
    private volatile Source currentSource;
    private volatile int bitmapBytes;
    private volatile long paints;
    // Fields below belong exclusively to the HandlerThread.
    private static final int HAS_SELECTION = 4;
    private final float[] selection = new float[4];
    private final float[] copyTargets = new float[1 + CodeCopyTouch.MAX_TARGETS * CodeCopyTouch.FIELDS];
    private final int[] scrollDelta = new int[1];
    private Bitmap bitmap;
    private SelectionChrome.Frame selectionFrame;
    private Source opened;
    private FontProfile attempted = FontProfile.DEFAULT, accepted = FontProfile.DEFAULT;
    private FontProfile installed = FontProfile.DEFAULT;

    RenderWorker(Client client, SurfaceHolder holder, SelectionChrome chrome, SemanticDemand semanticDemand) {
        this.client = client;
        this.holder = holder;
        this.chrome = chrome;
        this.semanticDemand = semanticDemand;
        thread.start();
        worker = new Handler(thread.getLooper());
    }

    long paints() { return paints; }
    int bitmapBytes() { return bitmapBytes; }
    void invalidate(long nextEpoch) { epoch = nextEpoch; }
    void setSource(Source source) { currentSource = source; }

    void postFrame(Frame request) {
        worker.post(() -> {
            int directions = -1;
            String error = null;
            selectionFrame = null;
            try {
                directions = render(request);
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                releaseBitmap();
                error = ex.toString();
            }
            final int result = directions < 0 ? directions : directions & 3;
            final SelectionChrome.Frame handles = directions >= 0 ? selectionFrame : null;
            selectionFrame = null;
            String snapshot = null;
            if (result >= 0 && semanticDemand.accepts(request.semantics) && request.epoch == epoch && request.source == currentSource) {
                try { snapshot = NativeBridge.accessibilitySnapshot(); }
                catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                    android.util.Log.w("JadeMarkdown", "Accessibility snapshot unavailable", ex);
                }
            }
            final String resultSnapshot = snapshot, failure = error;
            final int appliedScroll = request.reportScroll && snapshot != null ? scrollDelta[0] : 0;
            int fields = result < 0 ? 0 : (int)copyTargets[0];
            final float[] copy = fields > 0 && fields < copyTargets.length
                    ? java.util.Arrays.copyOfRange(copyTargets, 1, 1 + fields) : null;
            main.post(() -> client.frameFinished(this, request.epoch, result, handles,
                    semanticDemand.accepts(request.semantics) ? resultSnapshot : null, appliedScroll, copy, failure));
        });
    }

    private int render(Frame r) {
        if (r.epoch != epoch) return -1;
        if (r.width <= 0 || r.height <= 0 || r.width > 8192 || r.height > 8192
                || (long) r.width * r.height > 16L * 1024 * 1024) {
            throw new IllegalArgumentException("Viewport exceeds 16 megapixels");
        }
        if (!ensureOpen(r.source) || r.epoch != epoch) return -1;
        applyFonts(r.fonts);
        if (r.epoch != epoch) return -1;
        if (bitmap == null || bitmap.getWidth() != r.width || bitmap.getHeight() != r.height) {
            releaseBitmap();
            bitmap = Bitmap.createBitmap(r.width, r.height, Bitmap.Config.ARGB_8888);
            bitmap.setDensity(Bitmap.DENSITY_NONE);
            bitmapBytes = bitmap.getAllocationByteCount();
        }
        paints++;
        Drag drag = r.drag;
        scrollDelta[0] = 0;
        int directions = NativeBridge.paint(bitmap, r.density, r.textScale, r.delta, r.dark, r.toolbar,
                drag == null ? 0 : drag.serial, drag != null && drag.start,
                drag == null ? 0 : drag.x, drag == null ? 0 : drag.y, selection, r.pressedCopy, copyTargets,
                r.reportScroll && semanticDemand.accepts(r.semantics) ? scrollDelta : null);
        if (r.epoch != epoch) return -1;
        // lockCanvas serializes the blit with surface replacement. Never hold this lock
        // while parsing, shaping text, allocating the bitmap or waiting for another thread.
        Canvas screen = holder.lockCanvas();
        if (screen == null) return -1;
        try {
            if (r.epoch != epoch || screen.getWidth() != r.width || screen.getHeight() != r.height) {
                return -1;
            }
            screen.drawBitmap(bitmap, 0, 0, null);
            if ((directions & HAS_SELECTION) != 0) {
                selectionFrame = chrome.layout(selection, r.width, r.height);
                chrome.paint(screen, selectionFrame);
            }
        } finally {
            holder.unlockCanvasAndPost(screen);
        }
        return directions;
    }

    private boolean ensureOpen(Source requested) {
        if (currentSource != requested) return false;
        if (opened != requested) {
            // Drop the old native document before allocating a second input buffer.
            if (opened != null) NativeBridge.close();
            opened = null;
            byte[] input = requested.text.getBytes(StandardCharsets.UTF_8);
            byte[] root = requested.root == null ? null : requested.root.getBytes(StandardCharsets.UTF_8);
            if (currentSource != requested) return false;
            NativeBridge.open(input, root);
            installed = FontProfile.DEFAULT;
            opened = requested;
        }
        return currentSource == requested;
    }

    boolean postSelection(Source source, Selection operation, SelectionDone done) {
        return worker.post(() -> {
            boolean changed = false;
            String text = "", error = null;
            try {
                // Selection belongs to a source, not to a scale or Surface epoch.
                if (ensureOpen(source)) {
                    if (operation == Selection.READ) text = NativeBridge.selectedText();
                    else changed = NativeBridge.setSelection(operation == Selection.ALL);
                }
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                error = ex.toString();
            }
            final boolean updated = changed;
            final String selected = text, failure = error;
            main.post(() -> done.complete(updated, selected, failure));
        });
    }

    private String tryFonts(FontProfile profile) {
        try { return profile.apply(); }
        catch (RuntimeException | LinkageError | OutOfMemoryError error) { return error.toString(); }
    }

    private void applyFonts(FontProfile requested) {
        if (attempted != requested) {
            attempted = requested;
            final String result = tryFonts(requested);
            if (result == null) accepted = installed = requested;
            main.post(() -> client.fontsFinished(this, requested, result));
        }
        if (installed != accepted) {
            // A replacement document has a fresh renderer. Reapply the last good profile
            // once, then leave system fallback in place if an app file no longer exists.
            final String result = tryFonts(accepted);
            installed = accepted;
            if (result != null) main.post(() -> client.fontsFinished(this, requested, result));
        }
    }

    void postSemanticRead(long id, long token, SelectionDone done) {
        worker.post(() -> {
            String snapshot = null;
            try {
                if (epoch == id && semanticDemand.accepts(token)) snapshot = NativeBridge.accessibilitySnapshot();
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                android.util.Log.w("JadeMarkdown", "Accessibility snapshot unavailable", ex);
            }
            final String result = snapshot;
            main.post(() -> done.complete(false, semanticDemand.accepts(token) ? result : null, null));
        });
    }

    void postSemanticReveal(long id, long token, long block, long part, long fragment, boolean forward, SelectionDone done) {
        worker.post(() -> {
            String target = null, failure = null;
            try {
                if (epoch == id && semanticDemand.accepts(token)) target = NativeBridge.accessibilityReveal(block, part, fragment, forward);
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                failure = ex.toString();
            }
            final String result = target, error = failure;
            main.post(() -> {
                boolean current = semanticDemand.accepts(token);
                done.complete(current && result != null, current ? result : null, current ? error : null);
            });
        });
    }

    void postSemanticSelection(long id, long token, long block, long part, long fragment, int start, int end, SelectionDone done) {
        worker.post(() -> {
            int code = 0;
            String failure = null;
            try {
                if (epoch == id && semanticDemand.accepts(token)) code = NativeBridge.accessibilitySetSelection(block, part, fragment, start, end);
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                failure = ex.toString();
            }
            final int status = code;
            final String error = failure;
            main.post(() -> {
                boolean current = semanticDemand.accepts(token);
                done.complete(current && status == 2, current && status > 0 ? "" : null, current ? error : null);
            });
        });
    }

    void postSemanticAction(long id, long token, long block, long part, int action) {
        worker.post(() -> {
            String value = null, failure = null;
            try {
                if (epoch == id && semanticDemand.accepts(token)) value = NativeBridge.accessibilityActivate(block, part, action);
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                failure = ex.toString();
            }
            final String result = value, error = failure;
            main.post(() -> {
                boolean current = semanticDemand.accepts(token);
                client.hitFinished(this, id, current ? result : null, current ? error : null);
            });
        });
    }

    void postCodeCopy(Source source, long id, int block, SelectionDone done) {
        worker.post(() -> {
            String action = null, failure = null;
            try {
                if (epoch == id && source == currentSource && source == opened) {
                    action = NativeBridge.codeCopy(block);
                }
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                failure = ex.toString();
            }
            final String result = action, error = failure;
            main.post(() -> done.complete(false, result, error));
        });
    }

    void postHit(long id, float x, float y, boolean longPress) {
        worker.post(() -> {
            String action = null, failure = null;
            try {
                if (epoch == id) action = NativeBridge.hit(x, y, longPress);
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                failure = ex.toString();
            }
            final String result = action, error = failure;
            main.post(() -> client.hitFinished(this, id, result, error));
        });
    }

    private void releaseBitmap() {
        if (bitmap != null) bitmap.recycle();
        bitmap = null;
        bitmapBytes = 0;
    }

    void suspend() {
        worker.post(() -> {
            releaseBitmap();
            if (opened != null) NativeBridge.suspend();
        });
    }

    void close() {
        currentSource = null;
        worker.post(() -> {
            releaseBitmap();
            if (opened != null) NativeBridge.close();
            opened = null;
            thread.quitSafely();
        });
    }
}
