package run.jade.markdown.demo;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.os.Bundle;
import android.os.SystemClock;
import android.os.ParcelFileDescriptor;
import android.util.Log;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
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
    private volatile String error, word, image, copied;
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
                    @Override public void onCodeCopied() {
                        ClipboardManager clip = activity.getSystemService(ClipboardManager.class);
                        if (clip != null && clip.hasPrimaryClip()) {
                            copied = clip.getPrimaryClip().getItemAt(0).getText().toString();
                        }
                    }
                });
            });
            settle(0);
            verifyPreview();
            verifyPowerAndBurst();
            verifyInput();
            verifyResizeAndResume();
            verifyBackground();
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
            if (panelTop == -1 && near(frame.getPixel(dp(32), y), 244, 246, 248, 2)) {
                int row = 0;
                for (int x = dp(24); x < width - dp(24); x += 6) {
                    if (near(frame.getPixel(x, y), 244, 246, 248, 2)) row++;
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
        tap(dp(55), dp(34), 800);
        await("word hit", () -> word != null && word.contains("Jade"));
        tap(width - dp(55), panelTop + dp(24), 65);
        await("real clipboard", () -> copied != null);
        check("let text = \"你好，Android 🌱\";\n    println!(\"{text}\");\n".equals(copied),
                "Wrong clipboard body, indentation, unicode or trailing linefeed");
        Log.i(TAG, "PASS image hit, word hit, system clipboard (UTF-8 body + final LF)");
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

    private static boolean near(int color, int r, int g, int b, int tolerance) {
        return Math.abs(Color.red(color) - r) <= tolerance && Math.abs(Color.green(color) - g) <= tolerance
                && Math.abs(Color.blue(color) - b) <= tolerance;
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
