package run.jade.markdown.demo;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Activity;
import android.app.Instrumentation;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Rect;
import android.os.Bundle;
import android.os.SystemClock;
import android.os.ParcelFileDescriptor;
import android.util.Log;
import android.view.Choreographer;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import android.view.accessibility.AccessibilityWindowInfo;
import java.lang.reflect.Field;
import java.io.File;
import java.io.FileOutputStream;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;
import java.util.function.Supplier;
import run.jade.markdown.JadeMarkdownView;
import run.jade.markdown.JadeMarkdownView.FrameStats;

/** Real display, input and clipboard. The only waiting/polling is in this test APK. */
public final class Smoke extends Instrumentation {
    private static final String TAG = "JadeSmoke";
    private ReaderActivity activity;
    private JadeMarkdownView reader;
    private volatile String error, word, image, copied, selectionCopied;
    private float density;
    private final int[] origin = new int[2];

    @Override public void onCreate(Bundle args) {
        super.onCreate(args);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            check("x86_64".equals(android.os.Build.SUPPORTED_ABIS[0]), "Expected x86_64 emulator");
            activity = (ReaderActivity) startActivitySync(new Intent(getTargetContext(), ReaderActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK));
            runOnMainSync(() -> {
                reader = activity.reader();
                density = reader.getResources().getDisplayMetrics().density;
                reader.setListener(new JadeMarkdownView.Listener() {
                    @Override public void onError(String message) { error = message; }
                    @Override public void onImage(String value) { image = value; }
                    @Override public void onWord(String value) { word = value; }
                    @Override public void onCodeCopied() { copied = clipboardText(); }
                    @Override public void onSelectionCopied() { selectionCopied = clipboardText(); }
                });
            });
            settle(0);
            verifyPreview();
            verifyPowerAndBurst();
            verifyInput();
            verifyResizeAndResume();
            verifyBackground();
            verifyColdAccessibility();
            check(error == null, error);
            result.putString("jade", "PASS");
            finish(Activity.RESULT_OK, result);
        } catch (Throwable problem) {
            Log.e(TAG, "FAIL", problem);
            try { if (reader != null) screenshot("failure"); } catch (Throwable ignored) { }
            result.putString("jade", "FAIL " + problem);
            finish(Activity.RESULT_CANCELED, result);
        }
    }

    private void verifyPreview() throws Exception {
        Bitmap frame = screenshot("preview");
        int width = frame.getWidth();
        int heading = 0, body = 0, emoji = 0, orange = 0, cyan = 0, panelTop = -1;
        for (int y = 0; y < frame.getHeight(); y++) {
            if (panelTop == -1 && lightCodePanel(frame.getPixel(dp(32), y))) {
                int row = 0;
                for (int x = dp(24); x < width - dp(24); x += 6) {
                    if (lightCodePanel(frame.getPixel(x, y))) row++;
                }
                if (row > (width - dp(48)) / 10) panelTop = y;
            }
            for (int x = 0; x < width; x += 2) {
                int color = frame.getPixel(x, y);
                int r = Color.red(color), g = Color.green(color), b = Color.blue(color);
                if (y < dp(62) && r < 100 && g < 100 && b < 100) heading++;
                if (y >= dp(68) && y < dp(101)) {
                    if (x < dp(194) && r < 130 && g < 130 && b < 130) body++;
                    if (g > r + 18 && g > b + 20) emoji++;
                }
                if (r > 225 && g > 116 && g < 205 && b < 146 && y > dp(220)) orange++;
                if (b > 177 && g > 130 && r < 110 && y > dp(220)) cyan++;
            }
        }
        Log.i(TAG, "preview " + width + "x" + frame.getHeight() + " density=" + density
                + " title=" + heading + " Chinese=" + body + " emojiGreen=" + emoji
                + " imageOrange=" + orange + " imageCyan=" + cyan + " panel=" + panelTop);
        check(heading > 150 && body > 100 && emoji > 5, "Heading/Chinese/color emoji");
        check(orange > 400 && cyan > 400 && panelTop > dp(110), "Local alpha image and code panel");
        // Locate the image by its distinctive opaque center, not a sleep or a fake view.
        int imageY = -1;
        for (int y = dp(230); y < frame.getHeight(); y++) {
            int pixel = frame.getPixel(dp(200), y);
            if (Color.red(pixel) > 230 && Color.green(pixel) < 200 && Color.blue(pixel) < 120) {
                imageY = y + dp(8);
                break;
            }
        }
        check(imageY > 0, "Could not locate image");
        frame.recycle();
        tap(dp(200), imageY, 50);
        await("image hit", () -> "alpha.png".equals(image));
        // Real DOWN must change visible button pixels before UP may write clipboard.
        float copyX = width - dp(55), copyY = panelTop + dp(24);
        Bitmap normal = screenshot("code-copy-normal");
        copied = null;
        long framesAtDown = stats().presented;
        long down = SystemClock.uptimeMillis();
        touch(down, MotionEvent.ACTION_DOWN, copyX, copyY);
        settle(framesAtDown);
        Bitmap pressed = screenshot("code-copy-pressed");
        int changed = 0;
        for (int py = (int)copyY - dp(6); py < copyY + dp(6); py++)
            for (int px = (int)copyX - dp(12); px < copyX + dp(12); px++)
                if (normal.getPixel(px, py) != pressed.getPixel(px, py)) changed++;
        normal.recycle();
        pressed.recycle();
        check(changed > 40 && copied == null, "Code Copy press must paint without copying");
        touch(down, MotionEvent.ACTION_UP, copyX, copyY);
        await("real clipboard", () -> copied != null);
        check("let text = \"你好，Android 🌱\";\n    println!(\"{text}\");\n".equals(copied),
                "Wrong clipboard body, indentation, unicode or trailing linefeed");
        verifyTouchSelection(width);
        long frames = stats().presented;
        selectionCopied = null;
        runOnMainSync(reader::selectAll);
        String entire = selectedText();
        check(entire.startsWith("JadeMarkdown\n") && entire.contains("只有实际发生变化")
                && !entire.contains("```"), "Select all missed the off-screen tail");
        settle(frames);
        runOnMainSync(reader::copySelection);
        await("selection clipboard", () -> selectionCopied != null);
        check(entire.equals(selectionCopied), "Selected text differs from the system clipboard");
        frames = stats().presented;
        runOnMainSync(reader::clearSelection);
        check(selectedText().isEmpty(), "Clear selection did not reset the native range");
        settle(frames);
        Log.i(TAG, "PASS image, long-press selection, original code, select all and selection clipboard");
    }

    private void verifyTouchSelection(int width) throws Exception {
        android.app.UiAutomation ui = getUiAutomation();
        AccessibilityServiceInfo service = ui.getServiceInfo();
        service.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS;
        ui.setServiceInfo(service);
        Bitmap before = screenshot("before-selection-handles");
        long frames = stats().presented;
        tap(dp(55), dp(34), 800);
        await("word hit", () -> word != null && word.contains("Jade"));
        settle(frames);
        check(word.equals(selectedText()), "Long press did not select the visible word");

        // Read the real drawn handle position to send a true DOWN, MOVE and UP
        // through the Android view. Do not call the native drag handler directly.
        float[] handle = onUi(this::visibleRightHandle);
        Rect[] rectangles = onUi(this::visibleHandleRects);
        Bitmap handles = screenshot("selection-handles");
        for (Rect rect : rectangles) {
            int changed = 0;
            for (int y = rect.top + 1; y < rect.bottom; ++y)
                for (int x = rect.left; x < rect.right; ++x)
                    if (before.getPixel(x, y) != handles.getPixel(x, y)) changed++;
            check(changed > Math.max(6, dp(5)), "A handle was not visible in Surface pixels");
        }
        before.recycle();
        handles.recycle();
        frames = stats().presented;
        drag(handle[0], handle[1], dp(125) + handle[2], dp(83) + handle[3]);
        settle(frames);
        String expanded = selectedText();
        check(expanded.startsWith(word + "\n") && expanded.length() > word.length(),
                "Dragging the right handle did not expand across paragraphs");

        final String initial = "jade-selection-copy-sentinel";
        runOnMainSync(() -> {
            ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
            check(clipboard != null, "Android clipboard missing");
            clipboard.setPrimaryClip(ClipData.newPlainText("Jade smoke", initial));
            selectionCopied = null;
        });
        check(initial.equals(onUi(this::clipboardText)), "Could not seed the device clipboard");
        String copy = activity.getString(android.R.string.copy);
        AtomicReference<AccessibilityNodeInfo> item = new AtomicReference<>();
        await("floating Copy action", () -> {
            for (AccessibilityWindowInfo window : ui.getWindows()) {
                AccessibilityNodeInfo root = window.getRoot();
                if (root == null) continue;
                for (AccessibilityNodeInfo node : root.findAccessibilityNodeInfosByText(copy)) {
                    boolean isCopy = copy.equalsIgnoreCase(String.valueOf(node.getText()))
                            || copy.equalsIgnoreCase(String.valueOf(node.getContentDescription()));
                    if (node.isVisibleToUser() && isCopy) {
                        AccessibilityNodeInfo clickable = node.isClickable() ? node : node.getParent();
                        if (clickable != null && clickable.isClickable()) {
                            item.set(clickable);
                            return true;
                        }
                    }
                }
            }
            return false;
        });
        Rect copyButton = new Rect();
        item.get().getBoundsInScreen(copyButton);
        check(!copyButton.isEmpty(), "Floating Copy action has no touch target");
        tap(copyButton.exactCenterX() - origin[0], copyButton.exactCenterY() - origin[1], 60);
        await("floating Copy confirmed with the selected text", () -> expanded.equals(selectionCopied));
        check(expanded.equals(onUi(this::clipboardText)), "Real Copy did not replace the clipboard sentinel");
        long clearFrame = stats().presented;
        tap(width - dp(5), onUi(reader::getHeight) - dp(6), 65);
        settle(clearFrame);
        check(selectedText().isEmpty(), "A tap away from both handles did not clear selection");
        Log.i(TAG, "PASS long press, real handle drag, native Copy, blank tap");
    }

    private float[] visibleRightHandle() {
        try {
            Object controls = field(JadeMarkdownView.class, "selectionControls").get(reader);
            Object frame = field(controls.getClass(), "frame").get(controls);
            check(frame != null, "No presented selection frame");
            Class<?> type = frame.getClass();
            float[] points = (float[]) field(type, "carets").get(frame);
            Rect[] handles = (Rect[]) field(type, "handles").get(frame);
            check(handles[0] != null && handles[1] != null, "Both handles must have painted bounds");
            Rect bounds = handles[1];
            float x = bounds.exactCenterX(), y = bounds.exactCenterY();
            return new float[] {x, y, x - points[2], y - points[3] + dp(2)};
        } catch (ReflectiveOperationException failure) {
            throw new AssertionError(failure);
        }
    }

    private Rect[] visibleHandleRects() {
        try {
            Object controls = field(JadeMarkdownView.class, "selectionControls").get(reader);
            Object frame = field(controls.getClass(), "frame").get(controls);
            Rect[] handles = (Rect[]) field(frame.getClass(), "handles").get(frame);
            return new Rect[] {new Rect(handles[0]), new Rect(handles[1])};
        } catch (ReflectiveOperationException failure) {
            throw new AssertionError(failure);
        }
    }

    private static Field field(Class<?> owner, String name) throws ReflectiveOperationException {
        Field field = owner.getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    private void drag(float x0, float y0, float x1, float y1) {
        long down = SystemClock.uptimeMillis();
        touch(down, MotionEvent.ACTION_DOWN, x0, y0);
        for (int i = 1; i <= 12; ++i) {
            SystemClock.sleep(18);
            touch(down, MotionEvent.ACTION_MOVE, x0 + (x1 - x0) * i / 12, y0 + (y1 - y0) * i / 12);
        }
        touch(down, MotionEvent.ACTION_UP, x1, y1);
    }

    private void verifyPowerAndBurst() throws Exception {
        quiet("visible", 1500);
        FrameStats a = stats();
        runOnMainSync(() -> {
            for (int i = 1; i <= 120; i++) reader.setZoom(1 + i / 600f);
        });
        settle(a.presented);
        FrameStats b = stats();
        Log.i(TAG, "burst requests=" + (b.requests - a.requests) + " callbacks=" +
                (b.callbacks - a.callbacks) + " paints=" + (b.paints - a.paints)
                + " posts=" + (b.presented - a.presented));
        check(b.requests - a.requests == 120 && b.callbacks == a.callbacks + 1
                && b.paints == a.paints + 1 && b.presented == a.presented + 1
                && Math.abs(onUi(reader::getZoom) - 1.2f) < .001f, "Only the newest frame should render");
        Bitmap zoomed = screenshot("zoom");
        zoomed.recycle();
        runOnMainSync(() -> reader.setZoom(1));
        settle(b.presented);
    }

    private void verifyInput() throws Exception {
        Bitmap before = screenshot("before-scroll");
        float x = before.getWidth() * .55f, y = before.getHeight() * .76f;
        long frames = stats().presented;
        long down = SystemClock.uptimeMillis();
        touch(down, MotionEvent.ACTION_DOWN, x, y);
        for (int i = 1; i <= 15; i++) {
            SystemClock.sleep(22);
            touch(down, MotionEvent.ACTION_MOVE, x, y - dp(14) * i);
        }
        SystemClock.sleep(130);
        touch(down, MotionEvent.ACTION_UP, x, y - dp(210));
        settle(frames);
        Bitmap after = screenshot("scroll");
        int diff = 0;
        for (int i = dp(32); i < before.getHeight() - dp(40); i += 9)
            for (int col = dp(24); col < before.getWidth() - dp(20); col += 9)
                if (before.getPixel(col, i) != after.getPixel(col, i)) diff++;
        before.recycle();
        after.recycle();
        check(diff > 250, "Scrolling must change the displayed pixels");
        Log.i(TAG, "PASS scroll; changed sampled pixels=" + diff);
    }

    private void verifyResizeAndResume() throws Exception {
        long frames = stats().presented;
        runOnMainSync(() -> activity.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE));
        await("landscape", () -> onUi(() -> reader.getWidth() > reader.getHeight()));
        settle(frames);
        Bitmap portrait = screenshot("landscape");
        check(portrait.getWidth() > portrait.getHeight(), "Landscape frame");
        portrait.recycle();
        frames = stats().presented;
        runOnMainSync(() -> activity.setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_PORTRAIT));
        await("portrait", () -> onUi(() -> reader.getWidth() < reader.getHeight()));
        settle(frames);
        runOnMainSync(() -> reader.setVisibility(View.INVISIBLE));
        await("hidden release", () -> stats().bitmapBytes == 0 && stats().idle);
        runOnMainSync(() -> reader.setDarkTheme(true));
        quiet("hidden", 1500);
        frames = stats().presented;
        runOnMainSync(() -> reader.setVisibility(View.VISIBLE));
        settle(frames);
        Bitmap restored = screenshot("restored");
        check(near(restored.getPixel(dp(3), dp(4)), 29, 32, 37, 4), "Resume ignored new theme");
        restored.recycle();
        quiet("resumed", 1000);
        Log.i(TAG, "PASS rotation, hidden buffer release and dark resume");
    }

    private void verifyBackground() throws Exception {
        // Test a genuine window visibility change, not just View.INVISIBLE. All shell
        // commands are in this separate instrumentation APK on a disposable emulator.
        check(onUi(() -> activity.moveTaskToBack(true)), "Could not background example");
        await("background release", () -> stats().idle && stats().bitmapBytes == 0
                && !onUi(reader::hasWindowFocus));
        runOnMainSync(() -> {
            reader.setDarkTheme(false);
            reader.setZoom(1.15f);
        });
        quiet("background", 1500);
        long frames = stats().presented;
        try (ParcelFileDescriptor.AutoCloseInputStream response =
                     new ParcelFileDescriptor.AutoCloseInputStream(getUiAutomation().executeShellCommand(
                             "am start -W -f 0x30000000 -n run.jade.markdown.demo/.ReaderActivity"))) {
            byte[] data = new byte[1024];
            while (response.read(data) > 0) { /* Wait for ActivityManager, not a wall-clock delay. */ }
        }
        settle(frames);
        Bitmap foreground = screenshot("foreground");
        check(Color.red(foreground.getPixel(dp(3), dp(4))) > 230,
                "Background style change not reflected in resumed surface");
        foreground.recycle();
        quiet("foreground", 1000);
        Log.i(TAG, "PASS actual Activity background, worker idle, fresh foreground surface");
    }

    private void quiet(String phase, int duration) {
        FrameStats a = stats();
        SystemClock.sleep(duration);
        FrameStats b = stats();
        Log.i(TAG, phase + " " + duration + "ms callbacks=" + (b.callbacks - a.callbacks)
                + " paints=" + (b.paints - a.paints) + " posts=" + (b.presented - a.presented)
                + " retainedBitmap=" + b.bitmapBytes);
        check(a.idle && b.idle && a.callbacks == b.callbacks && a.paints == b.paints
                && a.presented == b.presented, "Unexpected idle activity: " + phase);
    }

    private void verifyColdAccessibility() throws Exception {
        android.app.UiAutomation ui = getUiAutomation();
        AtomicReference<AccessibilityNodeInfo> tree = new AtomicReference<>();
        AtomicReference<String> firstQuery = new AtomicReference<>();
        runOnMainSync(() -> {
            reader = new JadeMarkdownView(activity);
            activity.setContentView(reader);
        });
        await("new reader Surface", () -> onUi(() -> reader.getHolder().getSurface().isValid()));
        ui.setOnAccessibilityEventListener(event -> {
            if (event.getEventType() == AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED
                    && (event.getContentChangeTypes() & AccessibilityEvent.CONTENT_CHANGE_TYPE_SUBTREE) != 0
                    && "android.widget.ScrollView".equals(String.valueOf(event.getClassName()))) {
                AccessibilityNodeInfo source = event.getSource();
                if (source != null && source.getChildCount() > 0) tree.set(source);
            }
        });
        try {
            StringBuilder document = new StringBuilder("# Readable heading\n\n"
                    + "| [Cell link](https://example.invalid/table) | Other |\n"
                    + "| --- | --- |\n| Left | Right |\n\n");
            for (int i = 0; i < 120; i++) document.append("Readable paragraph ").append(i).append(".\n\n");
            runOnMainSync(() -> {
                reader.setMarkdown(document.toString());
                // Queued just after FramePump's callback in the same VSYNC phase: the worker's
                // completion cannot run on the UI thread yet and the first frame has no client.
                Choreographer.getInstance().postFrameCallback(time -> {
                    FrameStats v = reader.frameStats();
                    AccessibilityNodeProvider provider = reader.getAccessibilityNodeProvider();
                    AccessibilityNodeInfo host = provider == null ? null
                            : provider.createAccessibilityNodeInfo(AccessibilityNodeProvider.HOST_VIEW_ID);
                    boolean cold = v.callbacks == 1 && v.presented == 0 && host != null
                            && host.getChildCount() == 0;
                    firstQuery.set(!cold ? "Expected a cold query while the renderer is in flight"
                            : host.isFocusable() || host.isClickable()
                                    || (host.getActions() & AccessibilityNodeInfo.ACTION_CLICK) != 0
                            ? "The empty drawing Surface is not an actionable control" : "ok");
                });
            });
            await("first accessibility search", () -> firstQuery.get() != null);
            check("ok".equals(firstQuery.get()), firstQuery.get());
            await("subtree notification without another user interaction", () -> tree.get() != null);
            check(stats().presented == 1, "A late accessibility request should not repaint the first frame");
            AccessibilityNodeInfo heading = tree.get().getChild(0);
            check(heading != null && heading.isHeading() && "Readable heading".equals(String.valueOf(heading.getText()))
                    && heading.isVisibleToUser() && heading.isImportantForAccessibility(),
                    "Android accessibility did not see the actual heading");
            check(heading.performAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS),
                    "Could not focus the visible heading through the Android accessibility API");
            AccessibilityNodeInfo focused = ui.findFocus(AccessibilityNodeInfo.FOCUS_ACCESSIBILITY);
            check(heading.equals(focused), "Android accessibility focus did not reach the heading");
            Log.i(TAG, "PASS initial accessibility lookup during the first frame, subtree event and heading focus");

            AccessibilityNodeInfo viewport = tree.get();
            AccessibilityNodeInfo table = viewport.getChild(1);
            AccessibilityNodeInfo cell = table == null ? null : table.getChild(0);
            AccessibilityNodeInfo link = cell == null ? null : cell.getChild(0);
            AccessibilityNodeInfo.CollectionInfo collection = table == null ? null : table.getCollectionInfo();
            AccessibilityNodeInfo.CollectionItemInfo item = cell == null ? null : cell.getCollectionItemInfo();
            check(collection != null && collection.getRowCount() == 2 && collection.getColumnCount() == 2
                    && item != null && item.getRowIndex() == 0 && item.getColumnIndex() == 0 && item.isHeading()
                    && !cell.isFocusable() && link != null && link.isClickable()
                    && "Cell link".equals(String.valueOf(link.getText())),
                    "A link-only table header must keep its collection and cell parent without duplicating speech");
            verifySemanticScroll(ui, viewport, AccessibilityNodeInfo.ACTION_SCROLL_FORWARD, 1);
            check(viewport.refresh() && !heading.equals(viewport.getChild(0)),
                    "Forward event did not publish the scrolled document");
            verifySemanticScroll(ui, viewport, AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD, -1);
            check(viewport.refresh() && heading.equals(viewport.getChild(0)),
                    "Backward event did not return to the first heading");
            Log.i(TAG, "PASS Android scroll actions, signed renderer displacement and updated accessible viewport");
        } finally {
            ui.setOnAccessibilityEventListener(null);
        }
    }

    private void verifySemanticScroll(android.app.UiAutomation ui, AccessibilityNodeInfo viewport,
                                      int action, int sign) throws Exception {
        check(viewport.isScrollable(), "Reader is not exposed as a scrollable viewport");
        AccessibilityEvent event = ui.executeAndWaitForEvent(
                () -> check(viewport.performAction(action), "Accessibility scroll action did not queue"),
                e -> e.getEventType() == AccessibilityEvent.TYPE_VIEW_SCROLLED && viewport.equals(e.getSource()),
                5000);
        check(event.isScrollable() && event.getScrollDeltaY() * sign > 0 && event.getScrollDeltaX() == 0,
                "Scroll event did not carry the actual signed vertical displacement");
        event.recycle();
    }

    private Bitmap screenshot(String name) throws Exception {
        SystemClock.sleep(225);
        int[] extent = onUi(() -> {
            reader.getLocationOnScreen(origin);
            return new int[] { reader.getWidth(), reader.getHeight() };
        });
        Bitmap screen = getUiAutomation().takeScreenshot();
        check(screen != null, "No screenshot");
        Bitmap region = Bitmap.createBitmap(screen, origin[0], origin[1], extent[0], extent[1]);
        Bitmap copy = region.copy(Bitmap.Config.ARGB_8888, false);
        region.recycle();
        if (screen != region) screen.recycle();
        try (FileOutputStream stream = new FileOutputStream(
                new File(getTargetContext().getFilesDir(), name + ".png"))) {
            check(copy.compress(Bitmap.CompressFormat.PNG, 100, stream), "Save PNG");
        }
        return copy;
    }

    private void tap(float x, float y, int ms) {
        long down = SystemClock.uptimeMillis();
        touch(down, MotionEvent.ACTION_DOWN, x, y);
        SystemClock.sleep(ms);
        touch(down, MotionEvent.ACTION_UP, x, y);
    }

    private void touch(long down, int action, float x, float y) {
        MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action,
                origin[0] + x, origin[1] + y, 0);
        event.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        sendPointerSync(event);
        event.recycle();
    }

    private int dp(int n) { return Math.round(n * density); }

    private static boolean lightCodePanel(int color) {
        // Surface screenshots can round the same light panel through RGB565.
        return near(color, 244, 246, 248, 2) || near(color, 247, 247, 247, 2);
    }

    private static boolean near(int color, int r, int g, int b, int tolerance) {
        return Math.abs(Color.red(color) - r) <= tolerance && Math.abs(Color.green(color) - g) <= tolerance
                && Math.abs(Color.blue(color) - b) <= tolerance;
    }

    private String selectedText() {
        AtomicReference<String> selection = new AtomicReference<>();
        runOnMainSync(() -> reader.getSelectedText(selection::set));
        await("selected text", () -> selection.get() != null);
        return selection.get();
    }

    private String clipboardText() {
        ClipboardManager clip = activity.getSystemService(ClipboardManager.class);
        ClipData value = clip == null ? null : clip.getPrimaryClip();
        if (value == null || value.getItemCount() == 0) return null;
        CharSequence text = value.getItemAt(0).getText();
        return text == null ? null : text.toString();
    }

    private FrameStats stats() { return onUi(reader::frameStats); }

    private <T> T onUi(Supplier<T> work) {
        AtomicReference<T> result = new AtomicReference<>();
        runOnMainSync(() -> result.set(work.get()));
        return result.get();
    }

    private void settle(long previous) {
        await("fresh frame", () -> {
            FrameStats s = stats();
            return s.presented > previous && s.idle && s.bitmapBytes > 0 && onUi(reader::hasWindowFocus);
        });
    }

    private void await(String what, BooleanSupplier done) {
        long deadline = SystemClock.uptimeMillis() + 18000;
        do {
            check(error == null, error);
            if (done.getAsBoolean()) return;
            SystemClock.sleep(60);
        } while (SystemClock.uptimeMillis() < deadline);
        throw new AssertionError("Timeout waiting for " + what);
    }

    private static void check(boolean ok, String message) {
        if (!ok) throw new AssertionError(message);
    }
}
