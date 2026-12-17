package run.jade.markdown;

import android.content.Context;
import android.content.res.TypedArray;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.drawable.Drawable;
import android.util.TypedValue;

/** System handle art with geometry shared by the Surface blit and touch hit-testing. */
final class SelectionChrome {
    static final class Frame {
        final float[] carets;
        final Rect[] handles;

        Frame(float[] carets, Rect[] handles) {
            this.carets = carets;
            this.handles = handles;
        }
    }

    private final Bitmap[] skins;

    SelectionChrome(Context context) {
        float density = context.getResources().getDisplayMetrics().density;
        TypedArray style = context.obtainStyledAttributes(null,
                new int[] {android.R.attr.textSelectHandleLeft, android.R.attr.textSelectHandleRight},
                android.R.attr.textViewStyle, 0);
        try {
            skins = new Bitmap[] {
                bitmap(style.getDrawable(0), density, context),
                bitmap(style.getDrawable(1), density, context),
            };
        } finally {
            style.recycle();
        }
    }

    Frame layout(float[] carets, int width, int height) {
        Rect[] handles = new Rect[2];
        for (int i = 0; i < 2; i++) {
            float x = carets[i * 2], y = carets[i * 2 + 1];
            if (!Float.isFinite(x) || !Float.isFinite(y)
                    || x < 0 || y < 0 || x > width || y >= height) continue;
            int w = Math.min(width, skins[i].getWidth());
            int h = Math.min(height, skins[i].getHeight());
            int left = Math.max(0, Math.min(width - w, Math.round(x - w * (i == 0 ? .75f : .25f))));
            int top = Math.min(height - h, Math.round(y));
            handles[i] = new Rect(left, top, left + w, top + h);
        }
        if (handles[0] != null && handles[0].equals(handles[1]) && width > handles[1].width()) {
            // A narrow mark right against the viewport edge can put both handles at
            // the same clipped origin. Keep both touch targets reachable.
            int dx = Math.max(1, handles[1].width() / 2);
            if (handles[1].right < width) handles[1].offset(Math.min(dx, width - handles[1].right), 0);
            else if (handles[0].left > 0) handles[0].offset(-Math.min(dx, handles[0].left), 0);
        }
        return new Frame(carets.clone(), handles);
    }

    void paint(Canvas surface, Frame frame) {
        if (frame == null) return;
        for (int i = 0; i < 2; i++) {
            if (frame.handles[i] != null) surface.drawBitmap(skins[i], null, frame.handles[i], null);
        }
    }

    private static Bitmap bitmap(Drawable theme, float density, Context context) {
        int min = Math.max(1, Math.round(18 * density));
        int max = Math.max(min, Math.round(48 * density));
        int w = theme == null ? min : Math.min(max, Math.max(min, theme.getIntrinsicWidth()));
        int h = theme == null ? min : Math.min(max, Math.max(min, theme.getIntrinsicHeight()));
        Bitmap raster = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(raster);
        if (theme != null) {
            Drawable drawable = theme.mutate();
            drawable.setBounds(0, 0, w, h);
            drawable.draw(canvas);
            int[] pixels = new int[w * h];
            raster.getPixels(pixels, 0, w, 0, 0, w, h);
            int opaque = 0;
            for (int pixel : pixels) if ((pixel >>> 24) >= 96) opaque++;
            if (opaque >= Math.max(1, w * h / 32)) return raster;
        }
        raster.eraseColor(0);
        TypedValue accent = new TypedValue();
        Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        boolean color = context.getTheme().resolveAttribute(android.R.attr.colorAccent, accent, true)
                && accent.type >= TypedValue.TYPE_FIRST_COLOR_INT
                && accent.type <= TypedValue.TYPE_LAST_COLOR_INT && (accent.data >>> 24) >= 200;
        fill.setColor(color ? accent.data : 0xff287ce1);
        canvas.drawCircle(w / 2f, h / 2f, Math.min(w, h) * .44f, fill);
        return raster;
    }
}
