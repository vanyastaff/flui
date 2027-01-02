package dev.flui.platform;

import android.app.Activity;
import android.graphics.Rect;
import android.text.InputType;
import android.util.SparseArray;
import android.view.View;
import android.view.ViewStructure;
import android.view.autofill.AutofillManager;
import android.view.autofill.AutofillValue;

import java.util.ArrayList;
import java.util.List;

/**
 * The fields of the window that the system may fill, as virtual views of
 * {@link FluiView} (API 26, ADR-0647).
 *
 * The native side posts the fields, and then what changed: which field the
 * user is in, a new text, a form that was sent. The system asks for the
 * fields on this thread and is answered from what was posted last; what it
 * fills goes to the FLUI owner thread, and comes back as a change.
 *
 * Its own class, loaded only on API 26 and later: the classes it names do not
 * exist before.
 */
final class FluiAutofill {
    /** One virtual view. */
    private static final class Field {
        int id;
        String hint;
        String text;
        /** Its text is hidden on the screen. */
        boolean concealed;
        /** In the view's pixels; empty while the window shows none of it. */
        Rect place;
    }

    private final FluiView view;
    /** {@code null} on a device without autofill. */
    private final AutofillManager manager;
    private List<Field> fields = new ArrayList<>();
    /** The fields being posted, which replace {@link #fields} at {@link #show}. */
    private List<Field> posted = new ArrayList<>();

    FluiAutofill(FluiView view, Activity activity) {
        this.view = view;
        manager = activity.getSystemService(AutofillManager.class);
    }

    /**
     * How long a field the user is in stands still before the system is told
     * where: a page that scrolls moves it every frame.
     */
    private static final long SETTLED_MS = 150;

    /** The field the user is in; {@code null} where the system was told of none. */
    private Field entered;
    /** The user is still in the field, which stands elsewhere now. */
    private final Runnable settled = new Runnable() {
        @Override
        public void run() {
            if (entered != null) {
                notifyEntered(entered);
            }
        }
    };

    /** A new list of fields follows. */
    public void begin() {
        posted = new ArrayList<>();
    }

    /** The next field of the list. */
    public void add(int id, String hint, String text, boolean concealed,
            int left, int top, int right, int bottom) {
        Field field = new Field();
        field.id = id;
        field.hint = hint;
        field.text = text;
        field.concealed = concealed;
        field.place = new Rect(left, top, right, bottom);
        posted.add(field);
    }

    /** The list is whole: the window has these fields now. */
    public void show() {
        fields = posted;
        posted = new ArrayList<>();
        follow();
        // The system leaves a view out that neither says it matters nor looks
        // like a field.
        view.setImportantForAutofill(fields.isEmpty()
                ? View.IMPORTANT_FOR_AUTOFILL_AUTO : View.IMPORTANT_FOR_AUTOFILL_YES);
    }

    /**
     * The system opens its list of accounts where the field was entered and
     * leaves it there: as the field moves, the list goes, and it is asked for
     * again once the field stands still.
     */
    private void follow() {
        Field was = entered;
        if (was == null) {
            return;
        }
        Field now = find(was.id);
        if (now == null || now.place.isEmpty()) {
            // The notice that it is left follows.
            return;
        }
        entered = now;
        if (!now.place.equals(was.place)) {
            manager.notifyViewExited(view, now.id);
            view.removeCallbacks(settled);
            view.postDelayed(settled, SETTLED_MS);
        }
    }

    /** The user went into the field: the system may offer to fill the form. */
    public void entered(int id) {
        Field field = find(id);
        if (manager == null || field == null) {
            return;
        }
        view.removeCallbacks(settled);
        entered = field;
        notifyEntered(field);
    }

    private void notifyEntered(Field field) {
        int[] origin = new int[2];
        view.getLocationOnScreen(origin);
        Rect place = new Rect(field.place);
        place.offset(origin[0], origin[1]);
        manager.notifyViewEntered(view, field.id, place);
    }

    /** The user is in no field the system was told of. */
    private void leave() {
        entered = null;
        view.removeCallbacks(settled);
    }

    /** The user left the field. */
    public void exited(int id) {
        leave();
        if (manager != null) {
            manager.notifyViewExited(view, id);
        }
    }

    /** The field holds {@code text} now. */
    public void changed(int id, String text) {
        if (manager != null) {
            manager.notifyValueChanged(view, id, AutofillValue.forText(text));
        }
    }

    /** The window shows the field, or no longer does (API 27). */
    public void shown(int id, boolean shown) {
        if (manager != null && android.os.Build.VERSION.SDK_INT >= 27) {
            manager.notifyViewVisibilityChanged(view, id, shown);
        }
    }

    /** The user is done with a form: the system offers to save what it was told of it. */
    public void commit() {
        leave();
        if (manager != null) {
            manager.commit();
        }
    }

    /** The window is gone: nothing is saved. */
    public void cancel() {
        leave();
        if (manager != null) {
            manager.cancel();
        }
    }

    boolean isEmpty() {
        return fields.isEmpty();
    }

    /** Whether the window shows the virtual view {@code id}. */
    boolean isShown(int id) {
        Field field = find(id);
        return field != null && !field.place.isEmpty();
    }

    /** Each field as a child of the view's own node in {@code structure}. */
    void provide(ViewStructure structure) {
        int next = structure.addChildCount(fields.size());
        for (Field field : fields) {
            ViewStructure node = structure.newChild(next++);
            node.setAutofillId(structure.getAutofillId(), field.id);
            node.setId(field.id, null, null, null);
            node.setClassName("android.widget.EditText");
            node.setAutofillType(View.AUTOFILL_TYPE_TEXT);
            node.setAutofillHints(new String[] {field.hint});
            node.setAutofillValue(AutofillValue.forText(field.text));
            node.setInputType(InputType.TYPE_CLASS_TEXT
                    | (field.concealed ? InputType.TYPE_TEXT_VARIATION_PASSWORD : 0));
            Rect place = field.place;
            node.setDimens(place.left, place.top, 0, 0, place.width(), place.height());
            node.setVisibility(place.isEmpty() ? View.INVISIBLE : View.VISIBLE);
            node.setEnabled(true);
            node.setFocusable(true);
        }
    }

    /** The system fills these fields: each is handed to the owner, which edits it. */
    void fill(SparseArray<AutofillValue> values) {
        long handle = view.handle();
        for (int at = 0; handle != 0 && at < values.size(); at++) {
            AutofillValue value = values.valueAt(at);
            if (value != null && value.isText()) {
                FluiView.nativeAutofill(handle, values.keyAt(at), value.getTextValue().toString());
            }
        }
    }

    private Field find(int id) {
        for (Field field : fields) {
            if (field.id == id) {
                return field;
            }
        }
        return null;
    }
}
