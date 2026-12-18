package run.jade.markdown;

import android.graphics.Rect;
import android.view.accessibility.AccessibilityManager;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.Map;

/** Source-addressed Android host bridge. All UI state stays on the main thread. */
final class SemanticHost implements ReaderAccessibility.Host {
    final ReaderAccessibility provider;
    private final FramePump pump;
    private final SemanticIds ids = new SemanticIds();
    private final Map<Integer, Target> targets = new HashMap<>();
    private long document, subscription;
    private boolean subscribed, revealing, revealForward;
    private long pendingBlock, pendingPart, pendingFragment;
    private boolean pending;

    SemanticHost(JadeMarkdownView view, FramePump pump, AccessibilityManager manager) {
        this.pump = pump;
        provider = new ReaderAccessibility(view, this, manager);
    }
    boolean active() { return subscribed && provider.active(); }
    void invalidate(boolean newDocument) {
        if (newDocument) ids.setDocument(++document);
        pending = false;
        targets.clear();
        provider.invalidate();
    }
    void unsubscribe() {
        if (subscribed) subscription++;
        subscribed = false;
        revealing = pending = false;
        pump.releaseSemanticDemand();
        targets.clear();
        provider.resetSilently();
    }

    @Override public void requestViewport() {
        subscribed = true;
        pump.subscribeSemanticDemand();
        pump.requestSemanticFrame();
    }
    @Override public boolean activate(int id) {
        Target target = targets.get(id);
        return target != null && target.action != 0
                && pump.activateSemantic(target.block, target.part, target.action);
    }
    @Override public boolean select(int id, int start, int end, java.util.function.Consumer<Boolean> done) {
        Target target = targets.get(id);
        return target != null && pump.semanticSelection(target.block, target.part, target.fragment, start, end, done);
    }
    @Override public boolean reveal(int id, boolean forward) {
        Target target = targets.get(id);
        if (target == null || revealing || pending) return false;
        revealing = true;
        final long token = document, client = subscription;
        boolean accepted = pump.semanticReveal(target.block, target.part, target.fragment, forward, next -> {
            if (client != subscription) return;
            revealing = false;
            if (document != token || next == null || !active()) return;
            String[] parts = next.split("\t", 3);
            if (parts.length != 3) return;
            try {
                pendingBlock = Long.parseUnsignedLong(parts[0]);
                pendingPart = Long.parseUnsignedLong(parts[1]);
                pendingFragment = Long.parseUnsignedLong(parts[2]);
            } catch (NumberFormatException malformed) { return; }
            revealForward = forward;
            pending = true;
        });
        if (!accepted) revealing = false;
        return accepted;
    }
    @Override public boolean scroll(boolean forward) { return pump.semanticScroll(forward); }
    void publish(String snapshot, int edges) {
        if (!active() || snapshot == null) return;
        ArrayList<ReaderAccessibility.Node> nodes = new ArrayList<>();
        targets.clear();
        int focus = provider.focusedId();
        for (String line : snapshot.split("\n", ReaderAccessibility.LIMIT + 1)) {
            if (nodes.size() >= ReaderAccessibility.LIMIT) break;
            String[] c = line.split("\t", 18);
            if (c.length != 18) continue;
            try {
                long block = Long.parseUnsignedLong(c[0]), part = Long.parseUnsignedLong(c[1]);
                long fragment = Long.parseUnsignedLong(c[16]);
                int id = ids.id(block, part, fragment, focus, 0);
                int parent = !"-".equals(c[2]) ? ids.id(Long.parseUnsignedLong(c[2]),
                        Long.parseUnsignedLong(c[3]), 0, focus, 0) : -1;
                int capabilities = Integer.parseInt(c[5]), action = capabilities & 3;
                Rect bounds = new Rect(Integer.parseInt(c[7]), Integer.parseInt(c[8]),
                        Integer.parseInt(c[9]), Integer.parseInt(c[10]));
                nodes.add(new ReaderAccessibility.Node(id, parent,
                        ReaderAccessibility.Role.valueOf(c[4]), c[17], bounds,
                        "1".equals(c[6]), action != 0, (capabilities & 4) != 0,
                        "-".equals(c[11]) ? "" : c[11], Integer.parseInt(c[12]),
                        Integer.parseInt(c[13]), Integer.parseInt(c[14]), Integer.parseInt(c[15])));
                targets.put(id, new Target(block, part, fragment, action));
            } catch (IllegalArgumentException invalid) { /* Refuse malformed native records. */ }
        }
        provider.publish(document, nodes, edges);
        if (pending) {
            pending = false; // exactly one handoff from the explicitly requested frame
            for (Map.Entry<Integer, Target> entry : targets.entrySet()) {
                Target id = entry.getValue();
                if (id.block == pendingBlock && id.part == pendingPart && id.fragment == pendingFragment) {
                    provider.focusRevealed(entry.getKey(), revealForward);
                    break;
                }
            }
        }
    }

    private static final class Target {
        final long block, part, fragment;
        final int action;
        Target(long block, long part, long fragment, int action) {
            this.block = block;
            this.part = part;
            this.fragment = fragment;
            this.action = action;
        }
    }
}
