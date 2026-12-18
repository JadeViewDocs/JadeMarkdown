package run.jade.markdown;

import android.graphics.Rect;
import android.icu.text.BreakIterator;
import android.os.Build;
import android.os.Bundle;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewParent;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** UI-thread adapter for the renderer's bounded semantic viewport. */
final class ReaderAccessibility extends AccessibilityNodeProvider {
    static final int NONE = Integer.MIN_VALUE;
    // Up to 128 shared reader stops plus at most one non-speaking cell owner per stop.
    static final int LIMIT = 256;
    private static final String SCROLL_CLASS = "android.widget.ScrollView";
    enum Role { TEXT, HEADING, LINK, IMAGE, LIST_ITEM, TABLE, TABLE_CELL, TABLE_CELL_GROUP, CODE, CODE_TITLE, COPY, TASK, QUOTE }

    static final class Node {
        final int id, parent;
        final Role role;
        final String text;
        final Rect bounds;
        final boolean checked, actionable, movable;
        final String listOrdinal;
        final int listPosition, listSize, listDepth, quoteDepth;
        final int tableRows, tableColumns, cellRow, cellColumn;
        final boolean cellHeader;

        Node(int id, int parent, Role role, String text, Rect bounds, boolean checked,
                boolean actionable, boolean movable, String listOrdinal, int listPosition,
                int listSize, int listDepth, int quoteDepth) {
            this.id = id;
            this.parent = parent;
            this.role = role;
            this.text = text;
            this.bounds = new Rect(bounds);
            this.checked = checked;
            this.actionable = actionable;
            this.movable = movable;
            this.listOrdinal = listOrdinal;
            boolean table = role == Role.TABLE, cell = isCell();
            this.tableRows = table ? listPosition : 0;
            this.tableColumns = table ? listSize : 0;
            this.cellRow = cell ? listPosition : -1;
            this.cellColumn = cell ? listSize : -1;
            this.cellHeader = cell && listDepth != 0;
            this.listPosition = table || cell ? 0 : listPosition;
            this.listSize = table || cell ? 0 : listSize;
            this.listDepth = table || cell ? 0 : listDepth;
            this.quoteDepth = quoteDepth;
        }
        boolean clickable() { return actionable; }
        boolean isCell() { return role == Role.TABLE_CELL || role == Role.TABLE_CELL_GROUP; }
        boolean isFocusTarget() { return role != Role.TABLE && role != Role.TABLE_CELL_GROUP; }
    }

    interface Host {
        /** Coalesce a request in the renderer worker; never synchronously wait in a provider call. */
        void requestViewport();
        boolean activate(int id);
        boolean scroll(boolean forward);
        boolean reveal(int id, boolean forward);
        boolean select(int id, int start, int end, java.util.function.Consumer<Boolean> done);
    }

    private final View view;
    private final Host host;
    private final AccessibilityManager manager;
    private final Map<Integer, Node> nodes = new LinkedHashMap<>();
    private int focused = NONE, hovered = NONE, directions;
    private int cursor, base;
    private boolean selecting;
    private boolean requested, ready;
    private long documentToken = Long.MIN_VALUE;

    ReaderAccessibility(View view, Host host, AccessibilityManager manager) {
        this.view = view;
        this.host = host;
        this.manager = manager;
    }

    int focusedId() { return focused; }

    boolean active() { return manager != null && manager.isEnabled() && view.isAttachedToWindow()
                && view.getWindowVisibility() == View.VISIBLE && view.isShown(); }

    /** Called only after a current renderer frame posts; ownership of stale frames stays with host. */
    void publish(long token, List<Node> snapshot, int edges) {
        requested = false;
        if (!active()) { invalidate(); return; }
        if (token != documentToken) {
            invalidate();
            documentToken = token;
        }
        boolean changed = !ready || directions != edges;
        directions = edges;
        ready = true;
        Map<Integer, Node> next = new LinkedHashMap<>();
        for (Node node : snapshot) {
            if (node.id <= 0 || node.text == null || node.bounds.isEmpty()) continue;
            if (node.text.isEmpty() && node.role != Role.TABLE
                    && !node.isCell() && node.role != Role.TASK) continue;
            if (next.size() == LIMIT) break;
            next.putIfAbsent(node.id, node);
        }
        if (focused != NONE && !next.containsKey(focused)) {
            event(focused, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
            focused = NONE;
        }
        if (hovered != NONE && !next.containsKey(hovered)) {
            event(hovered, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT);
            hovered = NONE;
        }
        changed |= nodes.size() != next.size();
        if (!changed) {
            for (Node node : next.values()) {
                Node old = nodes.get(node.id);
                if (old == null || old.parent != node.parent || old.role != node.role
                        || !old.listOrdinal.equals(node.listOrdinal)
                        || old.listPosition != node.listPosition || old.listSize != node.listSize
                        || old.listDepth != node.listDepth || old.quoteDepth != node.quoteDepth
                        || old.tableRows != node.tableRows || old.tableColumns != node.tableColumns
                        || old.cellRow != node.cellRow || old.cellColumn != node.cellColumn
                        || old.cellHeader != node.cellHeader
                        || old.checked != node.checked || old.actionable != node.actionable || old.movable != node.movable || !old.bounds.equals(node.bounds)
                        || !old.text.equals(node.text)) {
                    changed = true;
                    break;
                }
            }
        }
        nodes.clear();
        nodes.putAll(next);
        if (changed) event(HOST_VIEW_ID, AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);
    }

    void invalidate() { invalidate(true); }

    void resetSilently() { invalidate(false); }

    private void invalidate(boolean notify) {
        if (notify && focused != NONE) event(focused, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
        if (notify && hovered != NONE) event(hovered, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT);
        nodes.clear();
        focused = hovered = NONE;
        cursor = base = 0;
        selecting = false;
        directions = 0;
        requested = ready = false;
    }

    void requestIfActive() {
        if (active() && !requested) {
            requested = true;
            host.requestViewport();
        }
    }

    @Override public AccessibilityNodeInfo createAccessibilityNodeInfo(int id) {
        if (!active()) return null;
        if (id == HOST_VIEW_ID) {
            if (!ready) requestIfActive();
            AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(view);
            view.onInitializeAccessibilityNodeInfo(info);
            // TalkBack identifies auto-scroll containers by role as well as the scroll flag.
            info.setClassName(SCROLL_CLASS);
            // The Surface hosts gestures, but only its semantic children are controls.
            // In particular, do not let TalkBack land on an unlabeled clickable host while loading.
            info.setClickable(false);
            info.setFocusable(false);
            if (Build.VERSION.SDK_INT >= 28) info.setScreenReaderFocusable(false);
            info.removeAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_CLICK);
            info.removeAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_FOCUS);
            info.removeAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_CLEAR_FOCUS);
            info.removeAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_ACCESSIBILITY_FOCUS);
            info.removeAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_CLEAR_ACCESSIBILITY_FOCUS);
            addChildren(info, HOST_VIEW_ID);
            info.setScrollable(directions != 0);
            if ((directions & 1) != 0) {
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_BACKWARD);
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_UP);
            }
            if ((directions & 2) != 0) {
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_FORWARD);
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_DOWN);
            }
            return info;
        }
        Node node = nodes.get(id);
        if (node == null) return null;
        AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain();
        info.setSource(view, id);
        int parent = nodes.containsKey(node.parent) ? node.parent : HOST_VIEW_ID;
        if (parent == HOST_VIEW_ID) info.setParent(view); else info.setParent(view, parent);
        addChildren(info, id);
        info.setPackageName(view.getContext().getPackageName());
        info.setClassName(node.role == Role.COPY ? "android.widget.Button"
                : node.role == Role.IMAGE ? "android.widget.ImageView"
                : node.role == Role.TASK ? "android.widget.CheckBox"
                : node.role == Role.TABLE ? "android.widget.TableLayout"
                : node.role == Role.TABLE_CELL_GROUP ? "android.view.ViewGroup" : "android.widget.TextView");
        if (node.role == Role.IMAGE) info.setContentDescription(node.text);
        else info.setText(node.text);
        semantics(info, node);
        if (node.movable) {
            info.setMovementGranularities(AccessibilityNodeInfo.MOVEMENT_GRANULARITY_CHARACTER
                    | AccessibilityNodeInfo.MOVEMENT_GRANULARITY_WORD);
            info.addAction(AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY);
            info.addAction(AccessibilityNodeInfo.ACTION_PREVIOUS_AT_MOVEMENT_GRANULARITY);
            info.addAction(AccessibilityNodeInfo.ACTION_SET_SELECTION);
            if (focused == id) info.setTextSelection(Math.min(base, cursor), Math.max(base, cursor));
        }
        info.setEnabled(view.isEnabled());
        info.setImportantForAccessibility(true);
        info.setFocusable(node.isFocusTarget());
        info.setAccessibilityFocused(focused == id);
        if (Build.VERSION.SDK_INT >= 28) info.setHeading(node.role == Role.HEADING || node.cellHeader);
        if (node.role == Role.TASK) {
            info.setCheckable(true);
            info.setChecked(node.checked);
        }
        if (node.clickable()) {
            info.setClickable(true);
            info.addAction(AccessibilityNodeInfo.ACTION_CLICK);
        }
        if (node.isFocusTarget()) {
            info.addAction(focused == id ? AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS
                    : AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
        }
        Rect inParent = new Rect(node.bounds);
        Node parentNode = nodes.get(parent);
        if (parentNode != null) inParent.offset(-parentNode.bounds.left, -parentNode.bounds.top);
        info.setBoundsInParent(inParent);
        Rect screen = new Rect(node.bounds);
        int[] origin = new int[2];
        view.getLocationOnScreen(origin);
        screen.offset(origin[0], origin[1]);
        Rect visible = new Rect();
        boolean shown = view.getLocalVisibleRect(visible) && Rect.intersects(visible, node.bounds);
        info.setBoundsInScreen(screen);
        info.setVisibleToUser(shown);
        return info;
    }

    private void semantics(AccessibilityNodeInfo info, Node node) {
        if (node.role == Role.TABLE) {
            info.setCollectionInfo(AccessibilityNodeInfo.CollectionInfo.obtain(
                    node.tableRows, node.tableColumns, false));
        } else if (node.isCell()) {
            info.setCollectionItemInfo(AccessibilityNodeInfo.CollectionItemInfo.obtain(
                    node.cellRow, 1, node.cellColumn, 1, node.cellHeader));
        }
        Bundle extras = info.getExtras();
        // Match the role-description metadata used by Chromium. Do not add a
        // URLSpan: the one explicit Android ACTION_CLICK uses the host policy.
        if (node.role == Role.LINK) {
            extras.putCharSequence("AccessibilityNodeInfo.roleDescription",
                    view.getContext().getText(R.string.jade_markdown_accessibility_link));
        } else if (node.role == Role.QUOTE) {
            extras.putCharSequence("AccessibilityNodeInfo.roleDescription",
                    view.getContext().getText(R.string.jade_markdown_accessibility_quote));
        }
        // Collection metadata describes the real source list, not the viewport.
        // Retain nesting without calling the entire reader a single collection.
        if (node.listPosition > 0) {
            extras.putInt("run.jade.markdown.list.position", node.listPosition);
            extras.putInt("run.jade.markdown.list.size", node.listSize);
            extras.putInt("run.jade.markdown.list.depth", node.listDepth);
            if (!node.listOrdinal.isEmpty()) {
                extras.putString("run.jade.markdown.list.ordinal", node.listOrdinal);
            }
            if (Build.VERSION.SDK_INT >= 30 && node.role == Role.LIST_ITEM) {
                info.setStateDescription(node.listOrdinal.isEmpty()
                        ? view.getContext().getString(R.string.jade_markdown_accessibility_list_item,
                                node.listPosition, node.listSize)
                        : view.getContext().getString(R.string.jade_markdown_accessibility_numbered_item,
                                node.listOrdinal, node.listPosition, node.listSize));
            }
        }
        if (node.quoteDepth > 0) extras.putInt("run.jade.markdown.quote.depth", node.quoteDepth);
    }

    @Override public AccessibilityNodeInfo findFocus(int type) {
        return type == AccessibilityNodeInfo.FOCUS_ACCESSIBILITY && focused != NONE
                ? createAccessibilityNodeInfo(focused) : null;
    }

    @Override public boolean performAction(int id, int action, Bundle arguments) {
        if (!active()) return false;
        if (id == HOST_VIEW_ID) {
            if (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD
                    || action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_DOWN.getId()) {
                return (directions & 2) != 0 && host.scroll(true);
            }
            if (action == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD
                    || action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_UP.getId()) {
                return (directions & 1) != 0 && host.scroll(false);
            }
            return false;
        }
        Node node = nodes.get(id);
        if (node == null) return false;
        if (node.isFocusTarget() && action == AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS && focused != id) {
            if (focused != NONE) event(focused, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
            focused = id;
            cursor = base = 0;
            event(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
            return true;
        }
        if (action == AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS && focused == id) {
            focused = NONE;
            event(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
            return true;
        }
        if (node.movable && id == focused && arguments != null) {
            if (action == AccessibilityNodeInfo.ACTION_SET_SELECTION) {
                int start = arguments.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, -1);
                int end = arguments.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, -1);
                return setSelection(node, start, end, null);
            }
            if (action == AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY
                    || action == AccessibilityNodeInfo.ACTION_PREVIOUS_AT_MOVEMENT_GRANULARITY) {
                return move(node, action, arguments);
            }
        }
        if (action == AccessibilityNodeInfo.ACTION_CLICK && view.isEnabled() && node.clickable() && host.activate(id)) {
            event(id, AccessibilityEvent.TYPE_VIEW_CLICKED);
            return true;
        }
        return false;
    }

    void focusRevealed(int id, boolean forward) {
        Node node = nodes.get(id);
        Rect visible = new Rect();
        if (node == null || !view.getLocalVisibleRect(visible)
                || !Rect.intersects(visible, node.bounds)) return;
        if (id != focused && !performAction(id, AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS, null)) return;
        cursor = base = forward ? 0 : node.text.length();
    }

    private boolean move(Node node, int action, Bundle args) {
        int unit = args.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_MOVEMENT_GRANULARITY_INT);
        if (unit != AccessibilityNodeInfo.MOVEMENT_GRANULARITY_CHARACTER
                && unit != AccessibilityNodeInfo.MOVEMENT_GRANULARITY_WORD) return false;
        final boolean forward = action == AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY;
        BreakIterator it = unit == AccessibilityNodeInfo.MOVEMENT_GRANULARITY_CHARACTER
                ? BreakIterator.getCharacterInstance() : BreakIterator.getWordInstance();
        it.setText(node.text);
        int from = Math.min(cursor, node.text.length());
        int to = forward ? it.following(from) : it.preceding(from);
        if (unit == AccessibilityNodeInfo.MOVEMENT_GRANULARITY_WORD) {
            while (to != BreakIterator.DONE
                    && !hasWord(node.text, Math.min(from, to), Math.max(from, to))) {
                from = to;
                to = forward ? it.next() : it.previous();
            }
        }
        if (to == BreakIterator.DONE) return !args.getBoolean(AccessibilityNodeInfo.ACTION_ARGUMENT_EXTEND_SELECTION_BOOLEAN)
                && host.reveal(node.id, forward);
        final int first = Math.min(from, to), last = Math.max(from, to), next = to;
        Runnable event = () -> textEvent(node, AccessibilityEvent.TYPE_VIEW_TEXT_TRAVERSED_AT_MOVEMENT_GRANULARITY,
                first, last, action, unit);
        if (args.getBoolean(AccessibilityNodeInfo.ACTION_ARGUMENT_EXTEND_SELECTION_BOOLEAN)) {
            return setSelection(node, base, next, event);
        }
        if (base != cursor) return setSelection(node, next, next, event);
        cursor = base = next;
        event.run();
        return true;
    }

    private static boolean hasWord(String text, int from, int to) {
        while (from < to) {
            int value = text.codePointAt(from);
            if (Character.isLetterOrDigit(value)) return true;
            from += Character.charCount(value);
        }
        return false;
    }

    private boolean setSelection(Node node, int start, int end, Runnable after) {
        if (selecting || start < 0 || end < 0 || start > node.text.length() || end > node.text.length()) return false;
        selecting = true;
        boolean accepted = host.select(node.id, start, end, ok -> {
            selecting = false;
            if (!ok || focused != node.id || !nodes.containsKey(node.id)) return;
            boolean changed = base != start || cursor != end;
            base = start;
            cursor = end;
            if (changed) textEvent(node, AccessibilityEvent.TYPE_VIEW_TEXT_SELECTION_CHANGED,
                    Math.min(start, end), Math.max(start, end), 0, 0);
            if (after != null) after.run();
        });
        if (!accepted) selecting = false;
        return accepted;
    }

    private void textEvent(Node node, int type, int start, int end, int action, int unit) {
        if (!active() || view.getParent() == null) return;
        AccessibilityEvent event = AccessibilityEvent.obtain(type);
        event.setSource(view, node.id);
        event.setPackageName(view.getContext().getPackageName());
        event.setClassName("android.widget.TextView");
        event.setFromIndex(start);
        event.setToIndex(end);
        event.setItemCount(node.text.length());
        event.setAction(action);
        event.setMovementGranularity(unit);
        event.getText().add(node.text);
        view.getParent().requestSendAccessibilityEvent(view, event);
    }

    boolean hover(MotionEvent event) {
        if (!active() || !manager.isTouchExplorationEnabled()) return false;
        int action = event.getActionMasked();
        if (action != MotionEvent.ACTION_HOVER_ENTER && action != MotionEvent.ACTION_HOVER_MOVE
                && action != MotionEvent.ACTION_HOVER_EXIT) return false;
        if (!ready) requestIfActive();
        int hit = NONE;
        if (action != MotionEvent.ACTION_HOVER_EXIT) {
            for (Node node : nodes.values()) {
                if (node.isFocusTarget() && node.bounds.contains((int)event.getX(), (int)event.getY())) {
                    hit = node.id;
                    if (node.clickable()) break;
                }
            }
        }
        if (hovered != hit) {
            if (hit != NONE) event(hit, AccessibilityEvent.TYPE_VIEW_HOVER_ENTER);
            if (hovered != NONE) event(hovered, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT);
            hovered = hit;
        }
        return true;
    }

    private void addChildren(AccessibilityNodeInfo info, int id) {
        for (Node child : nodes.values()) {
            int parent = nodes.containsKey(child.parent) ? child.parent : HOST_VIEW_ID;
            if (parent == id) info.addChild(view, child.id);
        }
    }

    private void event(int id, int type) {
        event(id, type, 0);
    }

    void scrolled(int delta) {
        event(HOST_VIEW_ID, AccessibilityEvent.TYPE_VIEW_SCROLLED, delta);
    }

    private void event(int id, int type, int scrollDelta) {
        if (!active()) return;
        ViewParent parent = view.getParent();
        if (parent == null) return;
        AccessibilityEvent event = AccessibilityEvent.obtain(type);
        event.setPackageName(view.getContext().getPackageName());
        event.setClassName(id == HOST_VIEW_ID ? SCROLL_CLASS : view.getClass().getName());
        event.setSource(view, id);
        Node node = nodes.get(id);
        if (node != null) event.getText().add(node.text);
        if (type == AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED) {
            event.setContentChangeTypes(AccessibilityEvent.CONTENT_CHANGE_TYPE_SUBTREE);
        } else if (type == AccessibilityEvent.TYPE_VIEW_SCROLLED) {
            // The bounded layout has no exact document-wide height or absolute offset.
            event.setScrollable(true);
            event.setEnabled(view.isEnabled());
            if (Build.VERSION.SDK_INT >= 28) {
                event.setScrollDeltaX(0);
                event.setScrollDeltaY(scrollDelta);
            }
        }
        parent.requestSendAccessibilityEvent(view, event);
    }
}
