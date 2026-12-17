package run.jade.markdown.demo;

import android.app.Activity;
import android.content.res.Configuration;
import android.os.Bundle;
import android.view.WindowInsets;
import android.widget.FrameLayout;
import android.widget.Toast;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import run.jade.markdown.JadeMarkdownView;

/** A normal embedding host; no test-specific UI or WebView. */
public final class ReaderActivity extends Activity {
    private JadeMarkdownView reader;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        reader = new JadeMarkdownView(this);
        reader.setListener(new JadeMarkdownView.Listener() {
            @Override public void onLink(String url) { show(url); }
            @Override public void onImage(String name) { show(name); }
            @Override public void onCodeCopied() { showCopied(); }
            @Override public void onSelectionCopied() { showCopied(); }
            @Override public void onError(String message) {
                JadeMarkdownView.Listener.super.onError(message);
                show(message);
            }
        });
        reader.setDarkTheme(isDark(getResources().getConfiguration()));
        FrameLayout frame = new FrameLayout(this);
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
            frame.setOnApplyWindowInsetsListener((view, insets) -> {
                android.graphics.Insets bars = insets.getInsets(
                        WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                view.setPadding(bars.left, bars.top, bars.right, bars.bottom);
                return insets;
            });
        }
        frame.addView(reader);
        setContentView(frame);
        new Thread(() -> {
            try {
                File images = new File(getFilesDir(), "preview-images");
                Files.createDirectories(images.toPath());
                try (InputStream image = getAssets().open("alpha.png")) {
                    Files.copy(image, new File(images, "alpha.png").toPath(), StandardCopyOption.REPLACE_EXISTING);
                }
                String document;
                try (InputStream source = getAssets().open("preview.md");
                     java.util.Scanner scanner = new java.util.Scanner(source, StandardCharsets.UTF_8.name())) {
                    document = scanner.useDelimiter("\\A").next();
                }
                runOnUiThread(() -> {
                    if (!isDestroyed() && !isFinishing()) reader.setMarkdown(document, images);
                });
            } catch (IOException error) {
                runOnUiThread(() -> show(error.toString()));
            }
        }, "JadeDemoAssets").start();
    }

    public JadeMarkdownView reader() { return reader; }

    @Override public void onConfigurationChanged(Configuration config) {
        super.onConfigurationChanged(config);
        reader.setDarkTheme(isDark(config));
    }

    private static boolean isDark(Configuration config) {
        return (config.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
    }

    private void showCopied() {
        if (android.os.Build.VERSION.SDK_INT < 33) show("Copied");
    }

    private void show(String message) {
        Toast.makeText(this, message, Toast.LENGTH_SHORT).show();
    }
}
