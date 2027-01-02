package dev.flui.platform;

import android.app.Activity;
import android.app.UiModeManager;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.database.ContentObserver;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Point;
import android.graphics.RectF;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.provider.Settings;
import android.text.Editable;
import android.text.Selection;
import android.text.SpannableStringBuilder;
import android.util.SparseArray;
import android.view.DragEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewStructure;
import android.view.WindowInsets;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import android.view.autofill.AutofillValue;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.CursorAnchorInfo;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.ExtractedText;
import android.view.inputmethod.ExtractedTextRequest;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

import java.util.concurrent.ConcurrentHashMap;

/**
 * The one view FLUI adds over a NativeActivity's content: the input method's
 * editor, the drop target, the drag source, the receiver of pasted and
 * keyboard content, the stylus handwriting editor, and the host of the
 * semantics tree as virtual views.
 *
 * It draws nothing and takes no touch: FLUI renders to the window surface and
 * reads input from the native input queue. Every method runs on the Java main
 * thread. The native side reaches it only through posted calls, and every
 * native method it calls either queues data for the FLUI owner thread or, for
 * the node provider, answers from the tree the native side applied on this
 * thread, so neither thread ever waits for the other.
 *
 * {@code handle} names the native bridge. The native side clears it, on this
 * thread, before it frees the bridge; a callback after that sees zero and
 * does nothing.
 */
public final class FluiView extends View {
    // Drag event actions, as {@link DragEvent} numbers them, passed to nativeDrag.
    static native boolean nativeDrag(long handle, int action, float x, float y,
            String[] mimeTypes, boolean local, boolean result);

    /** The key of the offer over the view, which a drop is taken as, or zero when none is. */
    static native long nativeDropOffer(long handle);

    /** Whether FLUI takes the drop of {@code offer}, whose clip is already held under it. */
    static native boolean nativeDrop(long handle, long offer, float x, float y, boolean local);

    static native void nativeImeState(long handle, String text, int selectionStart,
            int selectionEnd, int compositionStart, int compositionEnd);

    static native void nativeImeAction(long handle, int action, long uptimeMillis);

    static native void nativeImeCursorUpdates(long handle, int mode);

    static native void nativeImeEditCommand(long handle, int command);
    /** The system fills the field {@code field} with {@code text}. */
    static native void nativeAutofill(long handle, int field, String text);

    /** A setting FLUI reads that no configuration change reports has changed. */
    static native void nativeSettingsChanged(long handle);

    /** The window insets this view received have changed. */
    static native void nativeInsetsChanged(long handle);

    /**
     * The keyboard moves from the bottom edge {@code from} to {@code to}, in
     * pixels, starting at {@code startNanos} on {@link System#nanoTime}'s clock
     * for {@code durationMillis}, along an interpolator that takes the values
     * {@code q1}, {@code q2} and {@code q3} a quarter, half and three quarters
     * of the way (API 30).
     */
    static native void nativeKeyboardMotion(long handle, int from, int to, long startNanos,
            long durationMillis, float q1, float q2, float q3);

    /** The keyboard's motion ended or was cancelled (API 30). */
    static native void nativeKeyboardSettled(long handle);

    /**
     * The window took the mouse ({@code hasCapture}) or let it go (API 26):
     * the system's answer to {@link #requestPointerCapture}, its release, or
     * the focus leaving the window.
     */
    static native void nativePointerCaptureChanged(long handle, boolean hasCapture);

    /**
     * The window has the focus or not, heard on this thread with the pointer
     * capture's answers: on each change, and once as the view enters the
     * window, which reports no change. The system's release of a held
     * capture at a focus loss may come before or after it.
     */
    static native void nativeWindowFocusChanged(long handle, boolean hasWindowFocus);

    /** The node info of a virtual view, {@code HOST_VIEW_ID} for this view itself, or null. */
    static native AccessibilityNodeInfo nativeNodeInfo(long handle, View host, int virtualViewId);

    /** The node info of the virtual view that holds the focus of {@code focusType}, or null. */
    static native AccessibilityNodeInfo nativeFindFocus(long handle, View host, int focusType);

    /** Whether the semantics tree took {@code action} on a virtual view. */
    static native boolean nativePerformAction(long handle, View host, int virtualViewId,
            int action, Bundle arguments);

    /**
     * Whether any accessibility service is enabled: the semantics tree is built
     * only while one is.
     */
    static native void nativeAccessibilityServices(long handle, boolean enabled);

    /**
     * The secure, system and global settings behind FLUI's preferences:
     * configuration changes (locales, font scale and weight, density) reach the
     * native side as the activity's own configuration change instead.
     */
    private static final Uri[] OBSERVED_SETTINGS = {
        Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE),
        // `HAPTIC_FEEDBACK_ENABLED`, deprecated in API 33 but still what the
        // native side reads for the touch-feedback switch.
        Settings.System.getUriFor("haptic_feedback_enabled"),
        Settings.Secure.getUriFor("long_press_timeout"),
        Settings.Secure.getUriFor("high_text_contrast_enabled"),
        // `TIME_12_24`, the 24-hour switch `DateFormat.is24HourFormat` reads.
        Settings.System.getUriFor(Settings.System.TIME_12_24),
    };

    private long handle;
    private final Activity activity;
    private final InputMethodManager inputMethods;

    /** The text the input method edits, a mirror of the focused field's. */
    final SpannableStringBuilder editable = new SpannableStringBuilder();
    private boolean editing;
    /**
     * The input method's request to be sent the extracted text on every
     * change ({@code GET_EXTRACTED_TEXT_MONITOR}), until its connection is
     * replaced or the editor loses its field.
     */
    private ExtractedTextRequest extractedMonitor;
    /** The connection the input method was handed last. */
    private FluiInputConnection connection;
    private int inputType = EditorInfo.TYPE_CLASS_TEXT;
    private int imeOptions = EditorInfo.IME_ACTION_DONE;
    private boolean handwriting;
    /** Whether this view started the drag the system runs now. */
    private boolean dragging;
    /**
     * Each taken drop's clip and URI permissions, by its offer, until FLUI
     * concludes it. Written on this thread; read by FLUI's threads.
     */
    private final ConcurrentHashMap<Long, HeldDrop> drops = new ConcurrentHashMap<Long, HeldDrop>();
    /** The reads of dropped URIs' bytes running or stopped, by FLUI's ticket. */
    private final ConcurrentHashMap<Long, DropRead> dropReads =
            new ConcurrentHashMap<Long, DropRead>();
    /** The mirror's state last reported, so an unchanged state is not sent twice. */
    private String reportedText;
    private int reportedSelectionStart = -1;
    private int reportedSelectionEnd = -1;
    private int reportedCompositionStart = -1;
    private int reportedCompositionEnd = -1;
    /** Reports a change of {@link #OBSERVED_SETTINGS}, on this thread. */
    private final ContentObserver settings;
    /** Reports that the system turned its Battery Saver on or off, on this thread. */
    private final BroadcastReceiver batterySaver;
    /**
     * Whether {@link #settings}, {@link #batterySaver}, the contrast listener and
     * {@link #services} are registered.
     */
    private boolean observing;
    /** The contrast listener on API 34 and above, while {@link #observing}. */
    private Object contrast;
    /** The node provider, while the native side has an accessibility bridge for this view. */
    private AccessibilityNodeProvider nodes;
    /** The frame around the node a screen reader is on. */
    private final FluiReaderFrame readerFrame;
    /** The system's accessibility manager; {@code null} where the context has none. */
    private final AccessibilityManager accessibility;
    /**
     * Reports a change of whether any accessibility service is enabled, on this
     * thread, while {@link #observing}.
     */
    private final AccessibilityManager.AccessibilityStateChangeListener services;
    /** The fields the system may fill; {@code null} before API 26. */
    private final FluiAutofill autofill;

    private FluiView(Activity activity, long handle) {
        super(activity);
        this.activity = activity;
        this.handle = handle;
        inputMethods = (InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE);
        setFocusable(true);
        setFocusableInTouchMode(true);
        setWillNotDraw(true);
        setBackgroundColor(Color.TRANSPARENT);
        if (Build.VERSION.SDK_INT >= 26) {
            Api26.noFocusHighlight(this);
            autofill = new FluiAutofill(this, activity);
        } else {
            autofill = null;
        }
        if (Build.VERSION.SDK_INT >= 30) {
            FluiKeyboardMotion.install(this);
        }
        if (Build.VERSION.SDK_INT >= 31) {
            FluiContentReceiver.install(this);
        }
        if (Build.VERSION.SDK_INT >= 33) {
            Api33.manualHandwriting(this);
        }
        settings = new ContentObserver(new Handler(Looper.getMainLooper())) {
            @Override
            public void onChange(boolean selfChange) {
                settingsChanged();
            }
        };
        batterySaver = new BroadcastReceiver() {
            @Override
            public void onReceive(Context context, Intent intent) {
                settingsChanged();
            }
        };
        accessibility =
                (AccessibilityManager) activity.getSystemService(Context.ACCESSIBILITY_SERVICE);
        readerFrame = new FluiReaderFrame(this);
        services = new AccessibilityManager.AccessibilityStateChangeListener() {
            @Override
            public void onAccessibilityStateChanged(boolean enabled) {
                servicesChanged();
            }
        };
    }

    void settingsChanged() {
        long handle = this.handle;
        if (handle != 0) {
            nativeSettingsChanged(handle);
        }
    }

    /**
     * The services enabled may have changed: tell the native side whether any
     * is. The manager is asked now rather than the notice believed, so a
     * notice that arrives after the state moved on cannot end the tree of a
     * service still running, nor start one for a service gone. The native
     * side builds the tree from the report on, so that a service's first
     * question to the node provider finds it. Touch exploration alone
     * is not asked: other services read the tree without it.
     */
    void servicesChanged() {
        if (accessibility == null || !accessibility.isEnabled()) {
            readerFrame.hide();
        }
        long handle = this.handle;
        if (handle != 0) {
            nativeAccessibilityServices(handle, accessibility != null && accessibility.isEnabled());
        }
    }

    /**
     * Observe the settings and the accessibility services only while in the
     * window: a view that never gets there, or a bridge that freed its handle
     * after failing to keep the view, leaves nothing behind that could call
     * it. Registration comes first, then one report of each, so a change made
     * before observation began is read too.
     */
    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        if (handle != 0) {
            // Entering a window reports no focus change of its own.
            nativeWindowFocusChanged(handle, hasWindowFocus());
        }
        if (handle == 0 || observing) {
            return;
        }
        ContentResolver resolver = activity.getContentResolver();
        for (Uri setting : OBSERVED_SETTINGS) {
            resolver.registerContentObserver(setting, false, settings);
        }
        // The system alone sends this one, so the receiver names no export flag.
        activity.registerReceiver(
                batterySaver, new IntentFilter(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED));
        if (Build.VERSION.SDK_INT >= 34) {
            contrast = Api34.observeContrast(this);
        }
        if (accessibility != null) {
            accessibility.addAccessibilityStateChangeListener(services);
        }
        observing = true;
        settingsChanged();
        servicesChanged();
    }

    @Override
    protected void onDetachedFromWindow() {
        readerFrame.hide();
        stopObserving();
        super.onDetachedFromWindow();
    }

    private void stopObserving() {
        if (!observing) {
            return;
        }
        observing = false;
        activity.getContentResolver().unregisterContentObserver(settings);
        activity.unregisterReceiver(batterySaver);
        if (accessibility != null) {
            accessibility.removeAccessibilityStateChangeListener(services);
        }
        if (contrast != null) {
            Api34.forgetContrast(this, contrast);
            contrast = null;
        }
    }

    /**
     * Create the view and lay it over the activity's whole window. FLUI draws
     * the window's surface and places everything in its pixels, so the view
     * lies in the decor view, not in the content frame, which a window that is
     * not edge to edge sets below the status bar: the input method's caret,
     * the drop point and the semantics tree's bounds are then FLUI's own
     * coordinates. It is the decor view's first child, which an inset change
     * reaches before the content frame can consume it (API 29 and lower).
     */
    public static FluiView install(Activity activity, long handle) {
        FluiView view = new FluiView(activity, handle);
        ViewGroup decor = (ViewGroup) activity.getWindow().getDecorView();
        decor.addView(view, 0, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        return view;
    }

    /** The native bridge is going away: stop calling it and leave the window. */
    public void detach() {
        handle = 0;
        nodes = null;
        readerFrame.hide();
        setAccessibilityDelegate(null);
        stopObserving();
        editing = false;
        // keys(), not keySet(): the Java 8 signature of keySet() is missing
        // before API 24.
        for (java.util.Enumeration<Long> offers = drops.keys(); offers.hasMoreElements();) {
            releaseDrop(offers.nextElement());
        }
        inputMethods.restartInput(this);
        ViewGroup parent = (ViewGroup) getParent();
        if (parent != null) {
            parent.removeView(this);
        }
    }

    long handle() {
        return handle;
    }

    /**
     * Every view of the window hears a change of its pointer capture; the
     * captured mouse's relative motion itself reaches the native input queue.
     */
    @Override
    public void onPointerCaptureChange(boolean hasCapture) {
        long handle = this.handle;
        if (handle != 0) {
            nativePointerCaptureChanged(handle, hasCapture);
        }
    }

    /**
     * Takes every touch the native input queue passes on, which the library
     * has read by then. From Android 15 the decor view reads the progress of
     * a back swipe from the touches it hands to a child, and it hands a move
     * only to the child that took the press (ADR-0547).
     */
    @Override
    public boolean onTouchEvent(MotionEvent event) {
        return true;
    }

    /** Every view of the window hears the window's focus change. */
    @Override
    public void onWindowFocusChanged(boolean hasWindowFocus) {
        super.onWindowFocusChanged(hasWindowFocus);
        long handle = this.handle;
        if (handle != 0) {
            nativeWindowFocusChanged(handle, hasWindowFocus);
        }
    }

    /** The view covers the window, so every inset change reaches it. */
    @Override
    public WindowInsets onApplyWindowInsets(WindowInsets insets) {
        long handle = this.handle;
        if (handle != 0) {
            nativeInsetsChanged(handle);
        }
        return super.onApplyWindowInsets(insets);
    }

    // ---------------------------------------------------------------- IME

    @Override
    public boolean onCheckIsTextEditor() {
        return editing;
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo info) {
        if (!editing || handle == 0) {
            return null;
        }
        info.inputType = inputType;
        info.imeOptions = imeOptions | EditorInfo.IME_FLAG_NO_FULLSCREEN;
        info.initialSelStart = Selection.getSelectionStart(editable);
        info.initialSelEnd = Selection.getSelectionEnd(editable);
        if (Build.VERSION.SDK_INT >= 30) {
            Api30.surroundingText(info, editable);
        }
        if (Build.VERSION.SDK_INT >= 31) {
            info.contentMimeTypes = FluiContentReceiver.MIME_TYPES;
        }
        if (Build.VERSION.SDK_INT >= 35) {
            Api35.handwriting(info, handwriting);
        }
        // A new connection: the previous one's monitor request ended with it.
        extractedMonitor = null;
        connection = new FluiInputConnection(this);
        // The keyboard opens on capitals where a sentence or a word starts.
        info.initialCapsMode = connection.getCursorCapsMode(inputType);
        return connection;
    }

    /**
     * Focus the editor: the field's text, selection and composition become the
     * mirror the input method edits, and the soft keyboard shows.
     */
    public void focusEditor(int type, int options, boolean stylus, String text, int selectionStart,
            int selectionEnd, int compositionStart, int compositionEnd) {
        inputType = type;
        imeOptions = options;
        handwriting = stylus;
        setMirror(text, selectionStart, selectionEnd, compositionStart, compositionEnd);
        editing = true;
        requestFocus();
        inputMethods.restartInput(this);
        inputMethods.showSoftInput(this, 0);
    }

    /**
     * The focused field's status changed: the next connection, which the
     * {@link #pushState} restart that follows creates, carries it. Shows no
     * keyboard: the keyboard is shown by a focus or the field's own tap.
     */
    public void reconfigureEditor(int type, int options, boolean stylus) {
        inputType = type;
        imeOptions = options;
        handwriting = stylus;
    }

    /**
     * The user tapped the focused field: show the soft keyboard again, as a
     * tap on a platform text field does, so a keyboard put away with Back
     * returns. Nothing happens while the editor has no field.
     */
    public void showKeyboard() {
        if (!editing || handle == 0) {
            return;
        }
        if (!hasFocus()) {
            requestFocus();
        }
        inputMethods.showSoftInput(this, 0);
    }

    /** No field takes input any more. */
    public void blurEditor() {
        if (!editing) {
            return;
        }
        editing = false;
        extractedMonitor = null;
        inputMethods.hideSoftInputFromWindow(getWindowToken(), 0);
        inputMethods.restartInput(this);
    }

    /**
     * The field changed outside the input method's edits (or refused one): the
     * mirror becomes the owner's snapshot. With {@code restart} the input
     * method starts over on it (its composition was ended or rewritten, or
     * its copy of the text no longer matches); otherwise it is told the new
     * selection and composing bounds, and the extracted text if it monitors
     * it, and keeps its composition and suggestions.
     */
    public void pushState(String text, int selectionStart, int selectionEnd, int compositionStart,
            int compositionEnd, boolean restart) {
        setMirror(text, selectionStart, selectionEnd, compositionStart, compositionEnd);
        if (!editing) {
            return;
        }
        if (restart) {
            extractedMonitor = null;
            inputMethods.restartInput(this);
        } else {
            inputMethods.updateSelection(this, selectionStart, selectionEnd, compositionStart,
                    compositionEnd);
            sendExtractedText();
        }
    }

    private void setMirror(String text, int selectionStart, int selectionEnd, int compositionStart,
            int compositionEnd) {
        editable.clear();
        editable.clearSpans();
        editable.append(text);
        int length = editable.length();
        Selection.setSelection(editable, clamp(selectionStart, length), clamp(selectionEnd, length));
        if (compositionStart >= 0 && compositionEnd >= 0) {
            new Composer(this).setComposingRegion(clamp(compositionStart, length),
                    clamp(compositionEnd, length));
        }
        reportedText = editable.toString();
        reportedSelectionStart = Selection.getSelectionStart(editable);
        reportedSelectionEnd = Selection.getSelectionEnd(editable);
        reportedCompositionStart = BaseInputConnection.getComposingSpanStart(editable);
        reportedCompositionEnd = BaseInputConnection.getComposingSpanEnd(editable);
    }

    /**
     * Marks a composing range on the mirror: the platform's composing span is
     * private to {@link BaseInputConnection}, so only a connection can place it.
     */
    private static final class Composer extends BaseInputConnection {
        private final FluiView view;

        Composer(FluiView view) {
            super(view, true);
            this.view = view;
        }

        @Override
        public Editable getEditable() {
            return view.editable;
        }
    }

    private static int clamp(int value, int length) {
        return Math.max(0, Math.min(value, length));
    }

    /**
     * Report what the input method did since the last report, an edit inside
     * a batch it has not ended included. The native side calls this before it
     * hands the view a snapshot, so the snapshot is decided against every
     * edit the input method made; the batch's later edits are reported when
     * it ends, from this state.
     */
    public void reportPending() {
        report();
    }

    /** Send the mirror's state to the owner, when it changed since the last report. */
    void report() {
        if (handle == 0 || !editing) {
            return;
        }
        String text = editable.toString();
        int selectionStart = Selection.getSelectionStart(editable);
        int selectionEnd = Selection.getSelectionEnd(editable);
        int compositionStart = BaseInputConnection.getComposingSpanStart(editable);
        int compositionEnd = BaseInputConnection.getComposingSpanEnd(editable);
        if (text.equals(reportedText)
                && selectionStart == reportedSelectionStart && selectionEnd == reportedSelectionEnd
                && compositionStart == reportedCompositionStart
                && compositionEnd == reportedCompositionEnd) {
            return;
        }
        boolean moved = !text.equals(reportedText) || selectionStart != reportedSelectionStart
                || selectionEnd != reportedSelectionEnd;
        reportedText = text;
        reportedSelectionStart = selectionStart;
        reportedSelectionEnd = selectionEnd;
        reportedCompositionStart = compositionStart;
        reportedCompositionEnd = compositionEnd;
        nativeImeState(handle, text, selectionStart, selectionEnd, compositionStart,
                compositionEnd);
        // The input method's own edit changed the text or moved the selection: the
        // contract is that the editor says so, and the suggestion and
        // autocorrect-revert state of some keyboards depends on it. A report that
        // only moved the composing region changed neither, and must not be echoed.
        if (moved) {
            inputMethods.updateSelection(this, selectionStart, selectionEnd, compositionStart,
                    compositionEnd);
            sendExtractedText();
        }
    }

    /** {@code ExtractedText.FLAG_SINGLE_LINE}'s source: a field whose Enter does not break lines. */
    private boolean singleLine() {
        return (inputType & EditorInfo.TYPE_TEXT_FLAG_MULTI_LINE) == 0;
    }

    /** Wire codes for {@link #nativeImeEditCommand}, matching {@code text::android::ime}. */
    static final int EDIT_COMMAND_CUT = 1;
    static final int EDIT_COMMAND_COPY = 2;
    static final int EDIT_COMMAND_PASTE = 3;
    static final int EDIT_COMMAND_SELECT_ALL = 4;

    void editCommand(int command) {
        if (handle != 0 && editing) {
            // Flush any pending mirror edits first so they replay before the command.
            report();
            nativeImeEditCommand(handle, command);
        }
    }

    /**
     * The mirror as {@code request} asks for it: the whole text, or, when the
     * request hints at fewer characters than the text holds, a window of
     * that many around the selection (never splitting a surrogate pair),
     * with the selection counted from the window's start. With
     * {@code GET_EXTRACTED_TEXT_MONITOR} in {@code flags}, asked through the
     * current {@code connection}, the request is kept, and the text is sent
     * again on every change until the connection is replaced.
     */
    ExtractedText extractedText(FluiInputConnection asking, ExtractedTextRequest request,
            int flags) {
        if (request != null && asking == connection
                && (flags & InputConnection.GET_EXTRACTED_TEXT_MONITOR) != 0) {
            extractedMonitor = request;
        }
        return extract(request);
    }

    private ExtractedText extract(ExtractedTextRequest request) {
        int length = editable.length();
        int selectionStart = Math.max(0, Selection.getSelectionStart(editable));
        int selectionEnd = Math.max(0, Selection.getSelectionEnd(editable));
        int start = 0;
        int end = length;
        int limit = request == null ? 0 : request.hintMaxChars;
        if (limit > 0 && limit < length) {
            int low = Math.min(selectionStart, selectionEnd);
            int high = Math.max(selectionStart, selectionEnd);
            // Centred on the selection, then pulled back inside the text.
            start = Math.max(0, low - Math.max(0, limit - (high - low)) / 2);
            end = Math.min(length, start + limit);
            start = Math.max(0, end - limit);
            if (start > 0 && Character.isLowSurrogate(editable.charAt(start))) {
                start++;
            }
            if (end < length && Character.isHighSurrogate(editable.charAt(end - 1))) {
                end--;
            }
        }
        ExtractedText extracted = new ExtractedText();
        extracted.text = editable.subSequence(start, end).toString();
        extracted.startOffset = start;
        extracted.partialStartOffset = -1;
        extracted.partialEndOffset = -1;
        extracted.selectionStart = clamp(Selection.getSelectionStart(editable) - start, end - start);
        extracted.selectionEnd = clamp(Selection.getSelectionEnd(editable) - start, end - start);
        extracted.flags = singleLine() ? ExtractedText.FLAG_SINGLE_LINE : 0;
        return extracted;
    }

    /** Send the extracted text to an input method that monitors it. */
    private void sendExtractedText() {
        ExtractedTextRequest monitor = extractedMonitor;
        if (monitor != null && editing) {
            inputMethods.updateExtractedText(this, monitor.token, extract(monitor));
        }
    }

    void editorAction(int action) {
        if (handle != 0) {
            nativeImeAction(handle, action, android.os.SystemClock.uptimeMillis());
        }
    }

    void cursorUpdates(int mode) {
        if (handle != 0) {
            nativeImeCursorUpdates(handle, mode);
        }
    }

    /**
     * Where the caret, the field and the composing text's characters are, in
     * this view's pixels, for an input method that asked for cursor updates. A
     * negative field width means unknown. {@code characterRects} holds left,
     * top, right and bottom for each UTF-16 index from {@code charactersStart}
     * on, measured on the composing text {@code charactersText}, and
     * {@code characterFlags} each box's visibility. The boxes go to the input
     * method only while the mirror still composes that text there: an edit the
     * owner had not seen when it measured them gets none, not another text's.
     */
    public void updateCursorAnchor(float caretLeft, float caretTop, float caretBottom,
            float fieldLeft, float fieldTop, float fieldRight, float fieldBottom,
            String charactersText, int charactersStart, float[] characterRects,
            int[] characterFlags) {
        if (!editing) {
            return;
        }
        int[] origin = new int[2];
        getLocationOnScreen(origin);
        Matrix matrix = new Matrix();
        matrix.setTranslate(origin[0], origin[1]);
        CursorAnchorInfo.Builder builder = new CursorAnchorInfo.Builder()
                .setMatrix(matrix)
                .setSelectionRange(Selection.getSelectionStart(editable),
                        Selection.getSelectionEnd(editable))
                .setInsertionMarkerLocation(caretLeft, caretTop, caretBottom, caretBottom,
                        CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION);
        int compositionStart = BaseInputConnection.getComposingSpanStart(editable);
        if (compositionStart >= 0) {
            int compositionEnd = BaseInputConnection.getComposingSpanEnd(editable);
            CharSequence composing = editable.subSequence(compositionStart, compositionEnd);
            builder.setComposingText(compositionStart, composing);
            if (charactersStart == compositionStart
                    && charactersText.contentEquals(composing)) {
                for (int unit = 0; unit < characterFlags.length; unit++) {
                    builder.addCharacterBounds(charactersStart + unit, characterRects[unit * 4],
                            characterRects[unit * 4 + 1], characterRects[unit * 4 + 2],
                            characterRects[unit * 4 + 3], characterFlags[unit]);
                }
            }
        }
        if (Build.VERSION.SDK_INT >= 33 && fieldRight >= fieldLeft) {
            Api33.editorBounds(builder, new RectF(fieldLeft, fieldTop, fieldRight, fieldBottom));
        }
        inputMethods.updateCursorAnchorInfo(this, builder.build());
    }

    /**
     * Hand a stylus stroke that began inside the focused field to the input
     * method's handwriting. Returns whether the system can take it.
     */
    public boolean startHandwriting() {
        if (Build.VERSION.SDK_INT < 33 || !editing) {
            return false;
        }
        return Api33.startHandwriting(inputMethods, this);
    }

    /** Insert received text at the mirror's selection, as one input method edit. */
    void receiveText(CharSequence text) {
        int start = Math.max(0, Selection.getSelectionStart(editable));
        int end = Math.max(0, Selection.getSelectionEnd(editable));
        int from = Math.min(start, end);
        int to = Math.max(start, end);
        BaseInputConnection.removeComposingSpans(editable);
        editable.replace(from, to, text);
        Selection.setSelection(editable, from + text.length());
        report();
    }

    boolean isEditing() {
        return editing;
    }

    /**
     * The most text a paste carries, in UTF-8 bytes (64 MiB): the library's
     * {@code MAX_TEXT}, which every host's clipboard read answers.
     */
    static final int MAX_PASTED_BYTES = 67108864;

    /**
     * The text {@code clip}'s items hold ({@link FluiClip#textOf}),
     * joined in order; null when none holds any, or when the joined text is
     * longer than {@link #MAX_PASTED_BYTES} as UTF-8, which refuses it whole,
     * as every host's clipboard read refuses it. Its length is counted before
     * anything is copied. An item that holds no text (a URI, an intent, HTML
     * alone) adds nothing: {@code coerceToText} would read a URI's content
     * from another application's provider on this thread, all of it, before
     * its size is known.
     */
    static CharSequence clipText(ClipData clip) {
        long length = 0;
        boolean any = false;
        for (int index = 0; index < clip.getItemCount(); index++) {
            CharSequence text = FluiClip.textOf(clip.getItemAt(index));
            if (text != null) {
                any = true;
                length = saturatingAdd(length, utf8Length(text));
            }
        }
        if (!any || length > MAX_PASTED_BYTES) {
            return null;
        }
        StringBuilder joined = new StringBuilder();
        for (int index = 0; index < clip.getItemCount(); index++) {
            CharSequence text = FluiClip.textOf(clip.getItemAt(index));
            if (text != null) {
                joined.append(text);
            }
        }
        return joined;
    }

    // ------------------------------------------------------- drag and drop

    @Override
    public boolean onDragEvent(DragEvent event) {
        if (handle == 0) {
            return false;
        }
        int action = event.getAction();
        boolean local = event.getLocalState() != null;
        switch (action) {
            case DragEvent.ACTION_DRAG_STARTED:
            case DragEvent.ACTION_DRAG_ENTERED:
                return nativeDrag(handle, action, event.getX(), event.getY(),
                        mimeTypes(event.getClipDescription()), local, false);
            case DragEvent.ACTION_DRAG_LOCATION:
            case DragEvent.ACTION_DRAG_EXITED:
                return nativeDrag(handle, action, event.getX(), event.getY(), null, local, false);
            case DragEvent.ACTION_DROP:
                return drop(event, local);
            case DragEvent.ACTION_DRAG_ENDED:
                boolean ours = dragging;
                dragging = false;
                return nativeDrag(handle, action, 0, 0, null, ours, event.getResult());
            default:
                return false;
        }
    }

    private boolean drop(DragEvent event, boolean local) {
        long offer = nativeDropOffer(handle);
        if (offer == 0) {
            return false;
        }
        ClipData clip = event.getClipData();
        Object permissions = null;
        // Asked for before the native side answers: once it takes the drop,
        // FLUI may read a URI before this method returns.
        if (firstUri(clip) != null && Build.VERSION.SDK_INT >= 24) {
            permissions = Api24.permissions(activity, event);
        }
        HeldDrop held = new HeldDrop(new FluiClip(activity, clip), permissions);
        // Held before the native side wakes FLUI, which may read it at once.
        if (drops.putIfAbsent(offer, held) != null) {
            held.release();
            return false;
        }
        boolean taken = false;
        try {
            taken = nativeDrop(handle, offer, event.getX(), event.getY(), local);
        } finally {
            if (!taken) {
                releaseDrop(offer);
            }
        }
        return taken;
    }

    /**
     * FLUI concluded or refused the drop of {@code offer}: let go of its clip
     * and give back the URI permissions it held, once.
     */
    public void releaseDrop(long offer) {
        HeldDrop held = drops.remove(offer);
        if (held != null) {
            held.release();
        }
    }

    private static void release(Object permissions) {
        if (permissions != null && Build.VERSION.SDK_INT >= 24) {
            Api24.release(permissions);
        }
    }

    /**
     * A taken drop's clip and the permissions to read its URIs. A read that
     * found it before its release reads on; the release revokes only the
     * permissions, so such a read of a URI fails, and FLUI has answered its
     * request already.
     */
    private static final class HeldDrop {
        final FluiClip clip;
        private final Object permissions;

        HeldDrop(FluiClip clip, Object permissions) {
            this.clip = clip;
            this.permissions = permissions;
        }

        /** Called once: by whoever removed this drop from {@link #drops}. */
        void release() {
            FluiView.release(permissions);
        }
    }

    /** The clip held under {@code offer}, or null when it was released. */
    private FluiClip heldClip(long offer) {
        HeldDrop held = drops.get(offer);
        return held == null ? null : held.clip;
    }

    private static Uri firstUri(ClipData clip) {
        if (clip == null) {
            return null;
        }
        for (int index = 0; index < clip.getItemCount(); index++) {
            Uri uri = clip.getItemAt(index).getUri();
            if (uri != null) {
                return uri;
            }
        }
        return null;
    }

    /**
     * The most media types of a drag's description read: the library's
     * {@code MAX_OFFERED_TYPES}, which every host's drag reads of its source.
     */
    static final int MAX_OFFERED_TYPES = 100;

    /**
     * The longest media type read, in UTF-16 units: the library's
     * {@code MAX_TYPE_LEN}, in bytes, which no type within it is shorter than.
     */
    static final int MAX_TYPE_LENGTH = 255;

    /**
     * The first {@link #MAX_OFFERED_TYPES} media types another application's
     * {@code description} names, each one longer than {@link #MAX_TYPE_LENGTH}
     * left {@code null} in its place, so nothing past them crosses to native code.
     */
    private static String[] mimeTypes(ClipDescription description) {
        if (description == null) {
            return new String[0];
        }
        String[] types = new String[Math.min(description.getMimeTypeCount(), MAX_OFFERED_TYPES)];
        for (int index = 0; index < types.length; index++) {
            String type = description.getMimeType(index);
            types[index] = type != null && type.length() <= MAX_TYPE_LENGTH ? type : null;
        }
        return types;
    }

    /**
     * Start a system drag of what FLUI offers: plain text, HTML and the first
     * URI in one item, then one per further URI, described by every media type of the offer
     * (FLUI's session identity among them). Returns whether the system started it.
     */
    public boolean startDrag(String label, String[] mimeTypes, String text, String html,
            String[] uris, int flags, int shadowWidth, int shadowHeight, String session) {
        if (Build.VERSION.SDK_INT < 24) {
            return false;
        }
        ClipData clip = FluiClip.of(label, mimeTypes, text, html, uris);
        dragging = Api24.startDrag(this, clip, new Shadow(this, shadowWidth, shadowHeight),
                session, flags);
        return dragging;
    }

    /** A translucent tile the size FLUI asks for, under the touch point. */
    private static final class Shadow extends View.DragShadowBuilder {
        private final int width;
        private final int height;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);

        Shadow(View view, int width, int height) {
            super(view);
            this.width = Math.max(1, width);
            this.height = Math.max(1, height);
            paint.setColor(Color.argb(96, 128, 128, 128));
        }

        @Override
        public void onProvideShadowMetrics(Point size, Point touch) {
            size.set(width, height);
            touch.set(width / 2, height / 2);
        }

        @Override
        public void onDrawShadow(Canvas canvas) {
            float radius = Math.min(width, height) / 8f;
            canvas.drawRoundRect(new RectF(0, 0, width, height), radius, radius, paint);
        }
    }

    /**
     * {@link FluiClip#text} of the drop held under {@code offer}; null when it was released,
     * and for a drop whose text is empty. Called on a thread of FLUI's.
     */
    public byte[] readDropText(long offer, boolean html, long limit, long[] read) {
        FluiClip clip = heldClip(offer);
        byte[] text = clip == null ? null : clip.text(html, limit, read);
        return text != null && text.length == 0 && !html ? null : text;
    }

    /**
     * {@link FluiClip#uris} of the drop held under {@code offer}; null when it was released.
     * Called on a thread of FLUI's.
     */
    public String[] readDropUris(long offer, long limit, long[] read) {
        FluiClip clip = heldClip(offer);
        return clip == null ? null : clip.uris(limit, read);
    }

    /**
     * {@link FluiClip#bytes} of the drop held under {@code offer}, as FLUI's read
     * {@code ticket}; null too when it was released or {@link #cancelDropRead} stopped it.
     * Called on a thread of FLUI's.
     */
    public byte[] readDropBytes(long offer, long ticket, String mime, long limit, long[] read) {
        DropRead fresh = new DropRead();
        DropRead prior = dropReads.putIfAbsent(ticket, fresh);
        DropRead running = prior != null ? prior : fresh;
        running.begun = true;
        try {
            FluiClip clip = heldClip(offer);
            return clip == null ? null : clip.bytes(mime, running.read, limit, read);
        } finally {
            dropReads.remove(ticket);
        }
    }

    /**
     * Stop FLUI's read {@code ticket}: cancel its open and close its stream,
     * which makes a read blocked on it throw. A read that has not begun yet
     * finds itself stopped when it does. A stop that arrives after its read
     * ended is left behind, and is dropped once it is older than any read
     * may wait to begin. Called on a thread of FLUI's.
     */
    public void cancelDropRead(long ticket) {
        DropRead fresh = new DropRead();
        DropRead prior = dropReads.putIfAbsent(ticket, fresh);
        (prior != null ? prior : fresh).read.cancel();
        if (prior == null) {
            long now = android.os.SystemClock.uptimeMillis();
            for (java.util.Map.Entry<Long, DropRead> entry : dropReads.entrySet()) {
                DropRead left = entry.getValue();
                if (!left.begun && now - left.created > STALE_STOP_MILLIS) {
                    dropReads.remove(entry.getKey(), left);
                }
            }
        }
    }

    /** How long a stop waits for its read to begin, far past FLUI's deadline. */
    private static final long STALE_STOP_MILLIS = 60_000;

    /** One read of a dropped URI's bytes, running or stopped before it began. */
    private static final class DropRead {
        final FluiClip.Read read = new FluiClip.Read();
        final long created = android.os.SystemClock.uptimeMillis();
        /** Whether {@link #readDropBytes} took it up; set once, before any read. */
        volatile boolean begun;
    }

    static long saturatingAdd(long a, long b) {
        return a > Long.MAX_VALUE - b ? Long.MAX_VALUE : a + b;
    }


    /**
     * The UTF-8 length of {@code text}, a lone surrogate counted as U+FFFD,
     * counted without copying it. Any thread.
     */
    static long utf8Length(CharSequence text) {
        long length = 0;
        int count = text.length();
        for (int index = 0; index < count; index++) {
            char unit = text.charAt(index);
            if (unit < 0x80) {
                length += 1;
            } else if (unit < 0x800) {
                length += 2;
            } else if (Character.isHighSurrogate(unit) && index + 1 < count
                    && Character.isLowSurrogate(text.charAt(index + 1))) {
                length += 4;
                index++;
            } else {
                length += 3;
            }
        }
        return length;
    }

    /**
     * Write {@code text} as UTF-8 into {@code out} from {@code at}, a lone
     * surrogate as U+FFFD, exactly {@link #utf8Length} bytes; returns the end.
     */
    static int encodeUtf8(CharSequence text, byte[] out, int at) {
        int count = text.length();
        for (int index = 0; index < count; index++) {
            char unit = text.charAt(index);
            int scalar = unit;
            if (Character.isHighSurrogate(unit) && index + 1 < count
                    && Character.isLowSurrogate(text.charAt(index + 1))) {
                scalar = Character.toCodePoint(unit, text.charAt(++index));
            } else if (Character.isSurrogate(unit)) {
                scalar = 0xfffd;
            }
            if (scalar < 0x80) {
                out[at++] = (byte) scalar;
            } else if (scalar < 0x800) {
                out[at++] = (byte) (0xc0 | (scalar >>> 6));
                out[at++] = (byte) (0x80 | (scalar & 0x3f));
            } else if (scalar < 0x10000) {
                out[at++] = (byte) (0xe0 | (scalar >>> 12));
                out[at++] = (byte) (0x80 | ((scalar >>> 6) & 0x3f));
                out[at++] = (byte) (0x80 | (scalar & 0x3f));
            } else {
                out[at++] = (byte) (0xf0 | (scalar >>> 18));
                out[at++] = (byte) (0x80 | ((scalar >>> 12) & 0x3f));
                out[at++] = (byte) (0x80 | ((scalar >>> 6) & 0x3f));
                out[at++] = (byte) (0x80 | (scalar & 0x3f));
            }
        }
        return at;
    }

    // ----------------------------------------------------------- autofill

    /** The fields the system may fill, which the native side posts to. */
    public FluiAutofill autofill() {
        return autofill;
    }

    @Override
    public void onProvideAutofillVirtualStructure(ViewStructure structure, int flags) {
        if (autofill == null || autofill.isEmpty()) {
            super.onProvideAutofillVirtualStructure(structure, flags);
        } else {
            autofill.provide(structure);
        }
    }

    @Override
    public void autofill(SparseArray<AutofillValue> values) {
        if (autofill != null) {
            autofill.fill(values);
        }
    }

    @Override
    public boolean isVisibleToUserForAutofill(int virtualId) {
        return autofill == null || autofill.isEmpty()
                ? super.isVisibleToUserForAutofill(virtualId) : autofill.isShown(virtualId);
    }

    // ------------------------------------------------------- accessibility

    /**
     * Install the accessibility delegate or take it out: the native side calls
     * this once the window's accessibility bridge exists, and again when it
     * goes away. A view without one answers as a plain view. A new bridge is
     * told at once whether any service is enabled, since the report made as
     * the view entered the window reached no bridge.
     */
    public void provideNodes(boolean provide) {
        if (provide) {
            nodes = new Nodes();
            setAccessibilityDelegate(new NodesDelegate());
            servicesChanged();
        } else {
            nodes = null;
            readerFrame.hide();
            setAccessibilityDelegate(null);
        }
    }

    /** The native side applied a change of the semantics tree. */
    public void nodesChanged() {
        readerFrame.moved();
    }

    /** The node of {@code virtualViewId} as a service sees it; {@code null} when there is none. */
    AccessibilityNodeInfo node(int virtualViewId) {
        AccessibilityNodeProvider nodes = this.nodes;
        return nodes == null ? null : nodes.createAccessibilityNodeInfo(virtualViewId);
    }

    /** Hands the framework {@link #nodes}, while the native bridge lives. */
    private final class NodesDelegate extends View.AccessibilityDelegate {
        @Override
        public AccessibilityNodeProvider getAccessibilityNodeProvider(View host) {
            AccessibilityNodeProvider nodes = FluiView.this.nodes;
            return nodes != null && handle != 0 ? nodes : super.getAccessibilityNodeProvider(host);
        }
    }

    /**
     * FLUI's semantics tree as virtual views of this one. Every call answers
     * from the tree the native side applied on this thread, so none waits for
     * the owner.
     */
    private final class Nodes extends AccessibilityNodeProvider {
        @Override
        public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualViewId) {
            long handle = FluiView.this.handle;
            return handle == 0 ? null : nativeNodeInfo(handle, FluiView.this, virtualViewId);
        }

        @Override
        public AccessibilityNodeInfo findFocus(int focusType) {
            long handle = FluiView.this.handle;
            return handle == 0 ? null : nativeFindFocus(handle, FluiView.this, focusType);
        }

        @Override
        public boolean performAction(int virtualViewId, int action, Bundle arguments) {
            long handle = FluiView.this.handle;
            boolean taken = handle != 0
                    && nativePerformAction(handle, FluiView.this, virtualViewId, action, arguments);
            if (taken) {
                readerFrame.performed(virtualViewId, action);
            }
            return taken;
        }
    }

    // ------------------------------------------- per-API-level entry points

    private static final class Api24 {
        static boolean startDrag(View view, ClipData clip, View.DragShadowBuilder shadow,
                Object local, int flags) {
            return view.startDragAndDrop(clip, shadow, local, flags);
        }

        static Object permissions(Activity activity, DragEvent event) {
            return activity.requestDragAndDropPermissions(event);
        }

        static void release(Object permissions) {
            ((android.view.DragAndDropPermissions) permissions).release();
        }
    }

    private static final class Api26 {
        static void noFocusHighlight(View view) {
            view.setDefaultFocusHighlightEnabled(false);
        }
    }

    private static final class Api30 {
        static void surroundingText(EditorInfo info, CharSequence text) {
            info.setInitialSurroundingText(text);
        }
    }

    private static final class Api33 {
        static void manualHandwriting(View view) {
            view.setAutoHandwritingEnabled(false);
        }

        static boolean startHandwriting(InputMethodManager inputMethods, View view) {
            inputMethods.startStylusHandwriting(view);
            return true;
        }

        static void editorBounds(CursorAnchorInfo.Builder builder, RectF bounds) {
            builder.setEditorBoundsInfo(new android.view.inputmethod.EditorBoundsInfo.Builder()
                    .setEditorBounds(bounds)
                    .setHandwritingBounds(bounds)
                    .build());
        }
    }

    private static final class Api34 {
        /** Report a change of the system contrast level, on the main thread. */
        static Object observeContrast(final FluiView view) {
            UiModeManager.ContrastChangeListener listener = new UiModeManager.ContrastChangeListener() {
                @Override
                public void onContrastChanged(float contrast) {
                    view.settingsChanged();
                }
            };
            modes(view).addContrastChangeListener(view.activity.getMainExecutor(), listener);
            return listener;
        }

        static void forgetContrast(FluiView view, Object listener) {
            modes(view).removeContrastChangeListener((UiModeManager.ContrastChangeListener) listener);
        }

        private static UiModeManager modes(FluiView view) {
            return (UiModeManager) view.activity.getSystemService(Context.UI_MODE_SERVICE);
        }
    }

    private static final class Api35 {
        static void handwriting(EditorInfo info, boolean enabled) {
            info.setStylusHandwritingEnabled(enabled);
        }
    }
}
