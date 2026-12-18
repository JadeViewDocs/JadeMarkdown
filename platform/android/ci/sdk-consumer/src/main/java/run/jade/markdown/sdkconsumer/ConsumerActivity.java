package run.jade.markdown.sdkconsumer;

import android.app.Activity;
import android.os.Bundle;
import android.os.Build;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import run.jade.markdown.JadeMarkdownView;

public final class ConsumerActivity extends Activity {
    JadeMarkdownView reader;
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        reader = new JadeMarkdownView(this);
        setContentView(reader);
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
            WindowInsetsController insets = getWindow().getInsetsController();
            if (insets != null) insets.hide(WindowInsets.Type.systemBars());
        }
    }
}
