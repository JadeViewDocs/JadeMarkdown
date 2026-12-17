package run.jade.markdown;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Objects;

/** Immutable per-reader font preferences. Supply families, files or bytes directly. */
public final class FontProfile {
    private static final Source[] EMPTY = new Source[0];
    static final FontProfile DEFAULT = new Builder().build();
    private final Source[][] groups;
    private final Rule[] rules;
    private final String locale;

    private FontProfile(Builder builder) {
        groups = builder.groups.clone();
        rules = builder.rules.toArray(new Rule[0]);
        locale = builder.locale;
    }

    public static final class Source {
        final int kind, face;
        final byte[] value;
        private Source(int kind, int face, byte[] value) {
            if (face < 0) throw new IllegalArgumentException("Negative face index");
            this.kind = kind;
            this.face = face;
            this.value = value;
        }
        public static Source systemDefault() { return new Source(0, 0, null); }
        public static Source family(String name) { return new Source(1, 0, utf8(name)); }
        /** Local file readable by this app. The caller grants or stages access. */
        public static Source file(File file, int faceIndex) {
            return new Source(2, faceIndex, utf8(Objects.requireNonNull(file).getAbsolutePath()));
        }
        /** Bytes are snapshotted; callers may subsequently mutate their original array. */
        public static Source bytes(byte[] data, int faceIndex) {
            Objects.requireNonNull(data);
            if (data.length > 64 * 1024 * 1024) throw new IllegalArgumentException("Font source exceeds 64 MiB");
            return new Source(3, faceIndex, data.clone());
        }
    }

    private static final class Rule {
        final String language;
        final Source[] sources;
        Rule(String language, Source[] sources) { this.language = language; this.sources = sources; }
    }

    public static final class Builder {
        final Source[][] groups = { EMPTY, EMPTY, EMPTY, EMPTY };
        final ArrayList<Rule> rules = new ArrayList<>();
        String locale;
        public Builder chinese(Source... fonts) { groups[0] = copy(fonts); return this; }
        public Builder latin(Source... fonts) { groups[1] = copy(fonts); return this; }
        public Builder emoji(Source... fonts) { groups[2] = copy(fonts); return this; }
        public Builder code(Source... fonts) { groups[3] = copy(fonts); return this; }
        public Builder locale(String languageTag) { locale = languageTag; return this; }
        public Builder language(String languageTag, Source... fonts) {
            if (rules.size() >= 256) throw new IllegalArgumentException("Too many font rules");
            rules.add(new Rule(Objects.requireNonNull(languageTag), copy(fonts)));
            return this;
        }
        public FontProfile build() {
            long count = 0, total = 0;
            for (Source[] sources : groups) {
                count += sources.length;
                for (Source font : sources) if (font.kind == 3) total += font.value.length;
            }
            for (Rule rule : rules) {
                count += rule.sources.length;
                for (Source font : rule.sources) if (font.kind == 3) total += font.value.length;
            }
            if (count > 256 || total > 128L * 1024 * 1024) {
                throw new IllegalArgumentException("Font configuration exceeds its size budget");
            }
            return new FontProfile(this);
        }
        private static Source[] copy(Source[] input) {
            if (input.length > 256) throw new IllegalArgumentException("Too many font candidates");
            Source[] result = input.clone();
            for (Source source : result) Objects.requireNonNull(source);
            return result;
        }
    }

    /** Serial renderer thread only; flatten metadata but never bulk-copy Java font payloads here. */
    String apply() {
        int count = 0;
        for (Source[] group : groups) count += group.length;
        for (Rule rule : rules) count += rule.sources.length;
        int[] meta = new int[3 * count];
        byte[][] values = new byte[count][];
        byte[][] tags = new byte[rules.length][];
        int i = 0;
        for (int group = 0; group < groups.length + rules.length; group++) {
            Source[] sources;
            if (group < groups.length) sources = groups[group];
            else {
                Rule rule = rules[group - groups.length];
                tags[group - groups.length] = utf8(rule.language);
                sources = rule.sources;
            }
            for (Source s : sources) {
                meta[3*i] = group;
                meta[3*i + 1] = s.kind;
                meta[3*i + 2] = s.face;
                values[i++] = s.value;
            }
        }
        return NativeBridge.setFonts(meta, values, locale == null ? null : utf8(locale), tags);
    }

    private static byte[] utf8(String value) {
        return Objects.requireNonNull(value).getBytes(StandardCharsets.UTF_8);
    }
}
