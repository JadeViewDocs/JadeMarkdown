package run.jade.markdown;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.res.Configuration;
import android.util.AttributeSet;
import android.util.Log;
import android.view.GestureDetector;
import android.view.MotionEvent;
import android.view.ScaleGestureDetector;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import java.io.File;
import java.util.Objects;

/** Native Markdown reader. Construct and call from the UI thread. No network access. */
public final class JadeMarkdownView extends SurfaceView implements SurfaceHolder.Callback {
    /** The host owns navigation and long-press actions. Links are never opened implicitly. */
    public interface Listener {
        default void onLink(String url) {}
        default void onImage(String name) {}
        default void onTask(int block, boolean checked) {}
        default void onWord(String word) {}
        default void onCodeCopied() {}
        default void onError(String message) { Log.e("JadeMarkdown", message); }
    }

    /** Passive opt-in snapshot for tests and profiling. No timer or per-frame listener. */
    public static final class FrameStats {
        public final long requests, callbacks, paints, presented;
        public final int bitmapBytes;
        public final boolean idle;
        FrameStats(long requests, long callbacks, long paints, long presented,
                   int bitmapBytes, boolean idle) {
            this.requests = requests;
            this.callbacks = callbacks;
            this.paints = paints;
            this.presented = presented;
            this.bitmapBytes = bitmapBytes;
            this.idle = idle;
        }
    }

    private final FramePump pump;
    private final GestureDetector gestures;
    private final ScaleGestureDetector pinch;
    private Listener listener = new Listener() {};
    private boolean visible, surfaceReady;
    private int surfaceWidth, surfaceHeight;

    public JadeMarkdownView(Context context) { this(context, null); }

    public JadeMarkdownView(Context context, AttributeSet attrs) {
        super(context, attrs);
        pump = new FramePump(this);
        getHolder().addCallback(this);
        setClickable(true);
        pinch = new ScaleGestureDetector(context, new ScaleGestureDetector.SimpleOnScaleGestureListener() {
            @Override public boolean onScale(ScaleGestureDetector detector) {
                setZoom(getZoom() * detector.getScaleFactor());
                return true;
            }
        });
        gestures = new GestureDetector(context, new GestureDetector.SimpleOnGestureListener() {
            @Override public boolean onDown(MotionEvent event) {
                pump.cancelFling();
                return true;
            }
            @Override public boolean onScroll(MotionEvent first, MotionEvent current, float dx, float dy) {
                if (!pinch.isInProgress()) pump.scroll(dy);
                return true;
            }
            @Override public boolean onFling(MotionEvent first, MotionEvent last, float vx, float vy) {
                if (!pinch.isInProgress()) pump.startFling(-vy);
                return true;
            }
            @Override public boolean onSingleTapUp(MotionEvent event) {
                performClick();
                pump.hit(event.getX(), event.getY(), false);
                return true;
            }
            @Override public void onLongPress(MotionEvent event) {
                pump.hit(event.getX(), event.getY(), true);
            }
        });
    }

    public void setMarkdown(String markdown) { setMarkdown(markdown, null); }

    /** Optional root for trusted local assets. Null disables file access. UTF-8 limit: 16 MiB. */
    public void setMarkdown(String markdown, File imageDirectory) {
        Objects.requireNonNull(markdown);
        if (markdown.length() > 16 * 1024 * 1024) {
            throw new IllegalArgumentException("Markdown exceeds 16 MiB");
        }
        pump.setSource(markdown, imageDirectory == null ? null : imageDirectory.getAbsolutePath());
    }

    public void setListener(Listener listener) { this.listener = Objects.requireNonNull(listener); }
    public void setDarkTheme(boolean dark) { pump.dark(dark); }
    public void setCodeToolbarEnabled(boolean enabled) { pump.toolbar(enabled); }
    public void setZoom(float factor) { pump.zoom(factor); }
    public float getZoom() { return pump.zoom(); }
    public FrameStats frameStats() { return pump.snapshot(); }

    @Override public boolean onTouchEvent(MotionEvent event) {
        pinch.onTouchEvent(event);
        gestures.onTouchEvent(event);
        if (event.getActionMasked() == MotionEvent.ACTION_CANCEL) pump.cancelFling();
        return true;
    }

    @Override public boolean performClick() {
        super.performClick();
        return true;
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        pump.attach();
        refreshTarget();
    }

    @Override protected void onDetachedFromWindow() {
        surfaceReady = false;
        pump.detach();
        super.onDetachedFromWindow();
    }

    @Override public void onVisibilityAggregated(boolean isVisible) {
        super.onVisibilityAggregated(isVisible);
        visible = isVisible;
        refreshTarget();
    }

    @Override protected void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        pump.changed();
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {
        // The following surfaceChanged supplies the authoritative physical dimensions.
    }

    @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        surfaceReady = true;
        surfaceWidth = width;
        surfaceHeight = height;
        refreshTarget();
    }

    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        surfaceReady = false;
        refreshTarget();
    }

    private void refreshTarget() {
        pump.visibility(visible && surfaceReady, surfaceWidth, surfaceHeight);
    }

    void failure(String message) { listener.onError(message); }

    void dispatchAction(String action) {
        String payload = action.substring(1);
        switch (action.charAt(0)) {
            case 'C':
                ClipboardManager clipboard = getContext().getSystemService(ClipboardManager.class);
                if (clipboard == null) {
                    failure("Clipboard unavailable");
                    return;
                }
                try {
                    clipboard.setPrimaryClip(ClipData.newPlainText("Markdown code", payload));
                } catch (RuntimeException error) {
                    failure("Clipboard write failed");
                    return;
                }
                listener.onCodeCopied();
                break;
            case 'L': listener.onLink(payload); break;
            case 'I': listener.onImage(payload); break;
            case 'W': listener.onWord(payload); break;
            case '0':
            case '1': listener.onTask(Integer.parseInt(payload), action.charAt(0) == '1'); break;
            default: failure("Unknown renderer action");
        }
    }
}
