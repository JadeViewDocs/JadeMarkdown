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
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeProvider;
import java.io.File;
import java.util.Objects;
import java.util.function.Consumer;

/** Native Markdown reader. Construct and call from the UI thread. No network access. */
public final class JadeMarkdownView extends SurfaceView implements SurfaceHolder.Callback {
    /** The host owns navigation and long-press actions. Links are never opened implicitly. */
    public interface Listener {
        default void onLink(String url) {}
        default void onImage(String name) {}
        default void onTask(int block, boolean checked) {}
        default void onWord(String word) {}
        default void onCodeCopied() {}
        /** Return true after writing the selection to a host-managed clipboard. */
        default boolean onCopySelection(String text) { return false; }
        default void onSelectionCopied() {}
        /** Called once per current profile after validation on the renderer thread. */
        default void onFontConfigurationResult(boolean applied, String error) {
            if (!applied) onError(error);
        }
        default void onError(String message) { Log.e("JadeMarkdown", message); }
    }

    @FunctionalInterface
    public interface SelectionCallback {
        void onText(String selectedText);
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
    private SemanticHost semantics;
    private AccessibilityManager accessibilityManager;
    private Runnable stopAccessibilityServicesWatch;
    private final AccessibilityManager.AccessibilityStateChangeListener accessibilityChanged =
            enabled -> {
                if (!enabled && accessibilityManager != null && !accessibilityManager.isEnabled()) {
                    releaseAccessibility();
                }
            };

    private void releaseAccessibility() {
        if (semantics != null) semantics.unsubscribe();
    }

    // Guarded nested type keeps the API 33 listener out of older View verification.
    private static final class AccessibilityApi33 {
        static Runnable watch(AccessibilityManager manager, java.util.concurrent.Executor main,
                              Runnable onChange) {
            boolean[] watching = {true};
            AccessibilityManager.AccessibilityServicesStateChangeListener listener =
                    ignored -> { if (watching[0]) onChange.run(); };
            manager.addAccessibilityServicesStateChangeListener(main, listener);
            return () -> {
                watching[0] = false;
                manager.removeAccessibilityServicesStateChangeListener(listener);
            };
        }
    }
    private final CodeCopyTouch codeCopy = new CodeCopyTouch();
    private final SelectionControls selectionControls;
    private final SelectionChrome selectionChrome;
    private final GestureDetector gestures;
    private final ScaleGestureDetector pinch;
    private Listener listener = new Listener() {};
    private boolean visible, surfaceReady;
    private int surfaceWidth, surfaceHeight;

    public JadeMarkdownView(Context context) { this(context, null); }

    public JadeMarkdownView(Context context, AttributeSet attrs) {
        super(context, attrs);
        pump = new FramePump(this);
        selectionControls = new SelectionControls(this, pump);
        selectionChrome = new SelectionChrome(context);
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
        selectionControls.reset();
        if (semantics != null) semantics.invalidate(true);
        pump.setSource(markdown, imageDirectory == null ? null : imageDirectory.getAbsolutePath());
    }

    public void setListener(Listener listener) { this.listener = Objects.requireNonNull(listener); }
    public void setDarkTheme(boolean dark) { pump.dark(dark); }
    public void setCodeToolbarEnabled(boolean enabled) { pump.toolbar(enabled); }
    public void setZoom(float factor) { pump.zoom(factor); }

    /** Update this reader's preferences, preserving the original text position and selection. */
    public void setFontConfig(FontProfile profile) { pump.fonts(Objects.requireNonNull(profile)); }
    public void resetFontConfig() { pump.fonts(FontProfile.DEFAULT); }

    void fontResult(String error) { listener.onFontConfigurationResult(error == null, error); }
    public float getZoom() { return pump.zoom(); }
    public FrameStats frameStats() { return pump.snapshot(); }

    /** Select text across the entire current document, including off-screen blocks. */
    public void selectAll() { pump.selection(RenderWorker.Selection.ALL, null); }
    public void clearSelection() {
        selectionControls.reset();
        pump.selection(RenderWorker.Selection.CLEAR, null);
    }

    /** Deliver plain text on the UI thread, or an empty string when nothing is selected. */
    public void getSelectedText(SelectionCallback callback) {
        pump.selection(RenderWorker.Selection.READ, Objects.requireNonNull(callback));
    }

    /** Copy the current selection, leaving the clipboard untouched for an empty selection. */
    public void copySelection() {
        getSelectedText(text -> writeSelection(text, false));
    }

    void copySelectionFromMenu(Consumer<Boolean> completion) {
        pump.readSelectionForCopy((changed, text, error) -> {
            if (error != null || text == null || text.isEmpty()) {
                failure(error == null ? "There is no text to copy" : error);
                completion.accept(false);
                return;
            }
            completion.accept(writeSelection(text, true));
        });
    }

    private boolean writeSelection(String text, boolean confirm) {
        if (text.isEmpty()) return false;
        if (!listener.onCopySelection(text) && !writeClipboard("Markdown selection", text, confirm)) {
            return false;
        }
        listener.onSelectionCopied();
        return true;
    }

    @Override public AccessibilityNodeProvider getAccessibilityNodeProvider() {
        AccessibilityManager manager = accessibilityManager;
        if (manager == null || !manager.isEnabled()) {
            releaseAccessibility();
            return null;
        }
        if (semantics == null) semantics = new SemanticHost(this, pump, manager);
        return semantics.provider;
    }

    @Override public boolean dispatchHoverEvent(MotionEvent event) {
        if (getAccessibilityNodeProvider() != null && semantics.provider.hover(event)) return true;
        return super.dispatchHoverEvent(event);
    }

    boolean semanticClient() { return semantics != null && semantics.active(); }

    void semanticFrame(String snapshot, int edges) {
        if (semantics != null) semantics.publish(snapshot, edges);
    }

    void semanticScrolled(int delta) {
        if (semanticClient()) semantics.provider.scrolled(delta);
    }

    @Override public boolean onTouchEvent(MotionEvent event) {
        if (selectionControls.onTouch(event)) return true;
        if (codeCopy.onTouch(event, pump)) return true;
        pinch.onTouchEvent(event);
        gestures.onTouchEvent(event);
        if (event.getActionMasked() == MotionEvent.ACTION_CANCEL) pump.cancelFling();
        return true;
    }

    int pressedCodeCopy() { return codeCopy.pressed(); }
    void presentCodeCopy(float[] targets) { codeCopy.present(targets); }
    void clearCodeCopy() { codeCopy.clear(); }

    @Override public boolean performClick() {
        super.performClick();
        return true;
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        accessibilityManager = getContext().getSystemService(AccessibilityManager.class);
        if (accessibilityManager != null) {
            accessibilityManager.addAccessibilityStateChangeListener(accessibilityChanged);
            if (android.os.Build.VERSION.SDK_INT >= 33) {
                stopAccessibilityServicesWatch = AccessibilityApi33.watch(accessibilityManager,
                        getContext().getMainExecutor(), this::releaseAccessibility);
            }
        }
        pump.attach();
        refreshTarget();
    }

    @Override protected void onDetachedFromWindow() {
        if (stopAccessibilityServicesWatch != null) stopAccessibilityServicesWatch.run();
        stopAccessibilityServicesWatch = null;
        if (accessibilityManager != null) accessibilityManager.removeAccessibilityStateChangeListener(accessibilityChanged);
        accessibilityManager = null;
        releaseAccessibility();
        surfaceReady = false;
        selectionControls.reset();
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
        if ((!visible || !surfaceReady) && semantics != null) semantics.invalidate(false);
        if (!visible || !surfaceReady) selectionControls.reset();
        pump.visibility(visible && surfaceReady, surfaceWidth, surfaceHeight);
    }

    SelectionChrome selectionChrome() { return selectionChrome; }
    void selectionFrame(SelectionChrome.Frame frame) { selectionControls.update(frame); }

    void failure(String message) { listener.onError(message); }

    private boolean writeClipboard(String label, String text, boolean confirm) {
        ClipboardManager clipboard = getContext().getSystemService(ClipboardManager.class);
        if (clipboard == null) {
            failure("Clipboard unavailable");
            return false;
        }
        try {
            clipboard.setPrimaryClip(ClipData.newPlainText(label, text));
        } catch (RuntimeException error) {
            failure("Clipboard write failed");
            return false;
        }
        if (confirm && !clipboardContains(clipboard, text)) {
            failure("The clipboard write could not be confirmed");
            return false;
        }
        return true;
    }

    private static boolean clipboardContains(ClipboardManager clipboard, String expected) {
        // This is an explicit, foreground menu command. Compare but never log the
        // clipboard payload before acknowledging or dismissing the selection toolbar.
        try {
            ClipData stored = clipboard.getPrimaryClip();
            CharSequence value = stored == null || stored.getItemCount() == 0
                    ? null : stored.getItemAt(0).getText();
            return value != null && expected.contentEquals(value);
        } catch (RuntimeException unavailable) {
            // Readback can be denied independently of the write.
            return false;
        }
    }

    void dispatchAction(String action) {
        String payload = action.substring(1);
        switch (action.charAt(0)) {
            case 'C':
                if (writeClipboard("Markdown code", payload, false)) listener.onCodeCopied();
                break;
            case 'L': listener.onLink(payload); break;
            case 'I': listener.onImage(payload); break;
            case 'W':
                selectionControls.requestMenu();
                listener.onWord(payload);
                break;
            case 'S': selectionControls.reset(); break;
            case '0':
            case '1': listener.onTask(Integer.parseInt(payload), action.charAt(0) == '1'); break;
            default: failure("Unknown renderer action");
        }
    }
}
