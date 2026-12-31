package dev.flui.platform;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.os.Build;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;

/**
 * The frame around the node a screen reader's cursor is on.
 *
 * The framework draws that frame over the views it draws itself, and it draws
 * none in this window: {@code NativeActivity} takes the window's surface for
 * the native renderer. So the frame lies in a panel window of its own over the
 * activity's, which takes no touch, no focus and no place in the accessibility
 * tree, and which exists only while a cursor is on one of FLUI's nodes. Its
 * color and width are the ones the service asked the system for (API 31).
 *
 * Java main thread.
 */
final class FluiReaderFrame extends View {
    /** The framework's own frame before API 31, which gives no way to read it. */
    private static final int COLOR = Color.argb(0xbf, 0x39, 0xb5, 0x00);
    private static final float WIDTH_DP = 4f;

    private final FluiView view;
    private final WindowManager windows;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    /** The node framed, on the screen; empty when none is in sight. */
    private final Rect node = new Rect();
    /** This view's corner on the screen, read as it draws. */
    private final int[] corner = new int[2];
    /** The virtual view the cursor is on, while {@link #shown}. */
    private int virtualViewId;
    private boolean shown;

    FluiReaderFrame(FluiView view) {
        super(view.getContext());
        this.view = view;
        windows = (WindowManager) view.getContext().getSystemService(Context.WINDOW_SERVICE);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        paint.setStyle(Paint.Style.STROKE);
    }

    /** The service's {@code action} on {@code virtualViewId} was taken. */
    void performed(int virtualViewId, int action) {
        if (action == AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS) {
            this.virtualViewId = virtualViewId;
            show();
        } else if (action == AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS
                // The node left is cleared after the next one was focused.
                && virtualViewId == this.virtualViewId) {
            hide();
        }
    }

    private void show() {
        if (!shown) {
            WindowManager.LayoutParams layout = new WindowManager.LayoutParams(
                    WindowManager.LayoutParams.MATCH_PARENT,
                    WindowManager.LayoutParams.MATCH_PARENT,
                    WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                            | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                            | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
                    PixelFormat.TRANSLUCENT);
            layout.gravity = Gravity.TOP | Gravity.LEFT;
            layout.token = view.getWindowToken();
            layout.setTitle("FLUI screen reader frame");
            if (Build.VERSION.SDK_INT >= 30) {
                Api30.coverTheWindow(layout);
            } else if (Build.VERSION.SDK_INT >= 28) {
                Api28.coverTheCutout(layout);
            }
            try {
                windows.addView(this, layout);
            } catch (WindowManager.BadTokenException leaving) {
                // The activity's window is going away, and the cursor with it.
                return;
            }
            shown = true;
        }
        moved();
    }

    /** No node of this window holds the cursor, or nothing answers for one any more. */
    void hide() {
        if (shown) {
            shown = false;
            windows.removeViewImmediate(this);
        }
    }

    /** The tree changed: the node may have moved, left the sight or ended. */
    void moved() {
        if (!shown) {
            return;
        }
        AccessibilityNodeInfo info = view.node(virtualViewId);
        Rect now = new Rect();
        if (info != null && info.isVisibleToUser()) {
            info.getBoundsInScreen(now);
        }
        if (!now.equals(node)) {
            node.set(now);
            invalidate();
        }
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (node.isEmpty()) {
            return;
        }
        AccessibilityManager manager = (AccessibilityManager)
                getContext().getSystemService(Context.ACCESSIBILITY_SERVICE);
        float width = WIDTH_DP * getResources().getDisplayMetrics().density;
        int color = COLOR;
        if (Build.VERSION.SDK_INT >= 31 && manager != null) {
            width = Api31.width(manager);
            color = Api31.color(manager);
        }
        paint.setStrokeWidth(width);
        paint.setColor(color);
        getLocationOnScreen(corner);
        // Inside the node, so that one at the window's edge is framed whole.
        float inset = width / 2;
        canvas.drawRect(
                node.left - corner[0] + inset,
                node.top - corner[1] + inset,
                node.right - corner[0] - inset,
                node.bottom - corner[1] - inset,
                paint);
    }

    private static final class Api28 {
        static void coverTheCutout(WindowManager.LayoutParams layout) {
            layout.layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }
    }

    private static final class Api30 {
        static void coverTheWindow(WindowManager.LayoutParams layout) {
            layout.layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            layout.setFitInsetsTypes(0);
        }
    }

    private static final class Api31 {
        static float width(AccessibilityManager manager) {
            return manager.getAccessibilityFocusStrokeWidth();
        }

        static int color(AccessibilityManager manager) {
            return manager.getAccessibilityFocusColor();
        }
    }
}
