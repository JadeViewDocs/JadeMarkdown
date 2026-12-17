package run.jade.markdown;

import java.util.LinkedHashMap;
import java.util.Map;

/** Map shared (block, part) identities to disposable Android integer aliases. */
final class SemanticIds {
    private static final int LIMIT = 768;
    private final LinkedHashMap<Key, Integer> aliases = new LinkedHashMap<>(64, .75f, true);
    private long document = Long.MIN_VALUE;
    private long next = 1; // Never reuse an alias within the life of this View.

    void setDocument(long token) {
        if (document != token) {
            aliases.clear();
            document = token;
        }
    }

    int id(long block, long part, int focus, int pending) {
        Key key = new Key(block, part);
        Integer old = aliases.get(key);
        if (old != null) return old;
        if (next > Integer.MAX_VALUE) return Integer.MIN_VALUE;
        if (aliases.size() >= LIMIT) {
            Key evict = null;
            for (Map.Entry<Key, Integer> entry : aliases.entrySet()) {
                if (entry.getValue() != focus && entry.getValue() != pending) {
                    evict = entry.getKey();
                    break;
                }
            }
            if (evict == null) return Integer.MIN_VALUE;
            aliases.remove(evict);
        }
        int id = (int)next++;
        aliases.put(key, id);
        return id;
    }

    private static final class Key {
        final long block, part;
        Key(long block, long part) { this.block = block; this.part = part; }
        @Override public boolean equals(Object other) {
            if (!(other instanceof Key)) return false;
            Key key = (Key)other;
            return block == key.block && part == key.part;
        }
        @Override public int hashCode() { return 31 * Long.hashCode(block) + Long.hashCode(part); }
    }
}
