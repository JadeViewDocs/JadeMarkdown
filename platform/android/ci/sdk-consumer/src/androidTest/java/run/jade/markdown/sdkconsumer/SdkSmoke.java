package run.jade.markdown.sdkconsumer;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;
import android.view.PixelCopy;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import run.jade.markdown.JadeMarkdownView;

public final class SdkSmoke extends Instrumentation {
    private JadeMarkdownView view;
    private final AtomicReference<String> renderError = new AtomicReference<>();

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            check("x86_64".equals(Build.SUPPORTED_ABIS[0]), "Expected x86_64 emulator");
            ConsumerActivity app = (ConsumerActivity) startActivitySync(
                    new Intent(getTargetContext(), ConsumerActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            File root = app.getFilesDir();
            try (FileOutputStream out = new FileOutputStream(new File(root, "pixel.png"))) {
                out.write(asset("pixel.png"));
            }
            String source = new String(asset("document.md"), StandardCharsets.UTF_8);
            runOnMainSync(() -> {
                view = app.reader;
                view.setListener(new JadeMarkdownView.Listener() {
                    @Override public void onError(String message) { renderError.set(message); }
                });
                view.setZoom(0.8f);
                view.setMarkdown(source, root);
            });
            awaitFrame(0);
            String selected = selectAllText();
            for (String marker : new String[] {
                    "SDK-LOAD-HEADING", "\u6d4b\u8bd5\u6b63\u6587", "\ud83e\udde9",
                    "SDK-LIST-ITEM", "SDK-TASK-OPEN", "SDK-TASK-DONE", "SDK-QUOTE",
                    "SDK-TABLE-BODY", "SDK-LINK-LABEL", "SDK_CODE_VALUE",
                    "SDK-HTML-INLINE", "SDK-HTML-BLOCK"}) {
                check(selected.contains(marker), "Missing parsed text: " + marker + "\n" + selected);
            }
            check(!selected.contains("<mark>") && !selected.contains("<strong>") &&
                    !selected.contains("https://example.com/jademarkdown"),
                    "Selected text exposed raw HTML or Markdown link syntax");
            long frame = view.frameStats().presented;
            runOnMainSync(() -> view.clearSelection());
            awaitFrame(frame);
            captureSurface(new File(root, "sdk-load-android-x86_64.png"));

            frame = view.frameStats().presented;
            runOnMainSync(() -> view.setMarkdown("# SDK-REPLACEMENT"));
            awaitFrame(frame);
            selected = selectAllText();
            check(selected.contains("SDK-REPLACEMENT") && !selected.contains("SDK-LOAD-HEADING"),
                    "Document replacement retained stale content");
            result.putString("jade", "PASS");
            finish(Activity.RESULT_OK, result);
        } catch (Throwable failure) {
            Log.e("JadeSdkSmoke", "FAIL", failure);
            result.putString("jade", "FAIL " + failure);
            finish(Activity.RESULT_CANCELED, result);
        }
    }

    private byte[] asset(String name) throws Exception {
        try (InputStream in = getTargetContext().getAssets().open(name);
             ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[4096];
            int count;
            while ((count = in.read(buffer)) != -1) out.write(buffer, 0, count);
            return out.toByteArray();
        }
    }

    private void awaitFrame(long previous) {
        long deadline = SystemClock.uptimeMillis() + 20_000;
        while (SystemClock.uptimeMillis() < deadline) {
            check(renderError.get() == null, "Renderer error: " + renderError.get());
            AtomicReference<JadeMarkdownView.FrameStats> frame = new AtomicReference<>();
            runOnMainSync(() -> frame.set(view.frameStats()));
            if (frame.get().presented > previous && frame.get().idle) return;
            SystemClock.sleep(25);
        }
        throw new AssertionError("Timed out waiting for a presented, idle SDK frame");
    }

    private String selectAllText() throws Exception {
        AtomicReference<String> readback = new AtomicReference<>();
        CountDownLatch ready = new CountDownLatch(1);
        runOnMainSync(() -> {
            view.selectAll();
            view.getSelectedText(text -> { readback.set(text); ready.countDown(); });
        });
        check(ready.await(10, TimeUnit.SECONDS), "Timed out reading selection");
        check(readback.get() != null, "SDK returned null document text");
        return readback.get();
    }

    private void captureSurface(File path) throws Exception {
        AtomicReference<Bitmap> screenshot = new AtomicReference<>();
        CountDownLatch ready = new CountDownLatch(1);
        AtomicInteger status = new AtomicInteger(-1);
        runOnMainSync(() -> {
            Bitmap bitmap = Bitmap.createBitmap(view.getWidth(), view.getHeight(), Bitmap.Config.ARGB_8888);
            screenshot.set(bitmap);
            PixelCopy.request(view, bitmap, value -> {
                status.set(value);
                ready.countDown();
            }, new Handler(Looper.getMainLooper()));
        });
        check(ready.await(10, TimeUnit.SECONDS) && status.get() == PixelCopy.SUCCESS,
                "Failed to capture SDK SurfaceView: " + status.get());
        Bitmap bitmap = screenshot.get();
        int blue = 0, coral = 0;
        int[] row = new int[bitmap.getWidth()];
        for (int y = 0; y < bitmap.getHeight(); y += 2) {
            bitmap.getPixels(row, 0, row.length, 0, y, row.length, 1);
            for (int x = 0; x < row.length; x += 2) {
                if (near(row[x], 38, 91, 175)) blue++;
                if (near(row[x], 238, 142, 118)) coral++;
            }
        }
        check(blue >= 8 && coral >= 8, "Local image pixels absent: blue=" + blue + " coral=" + coral);
        try (FileOutputStream out = new FileOutputStream(path)) {
            check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, out), "PNG compression failed");
        }
        bitmap.recycle();
    }

    private static boolean near(int c, int r, int g, int b) {
        return Math.abs(Color.red(c) - r) <= 8 && Math.abs(Color.green(c) - g) <= 8 &&
                Math.abs(Color.blue(c) - b) <= 8;
    }

    private static void check(boolean okay, String message) {
        if (!okay) throw new AssertionError(message);
    }
}
