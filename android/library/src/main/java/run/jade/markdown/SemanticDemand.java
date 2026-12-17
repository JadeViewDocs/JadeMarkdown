package run.jade.markdown;

/** Main-thread subscription with one worker-visible generation. Zero means idle. */
final class SemanticDemand {
    private volatile long active;
    private long next;

    long current() { return active; }
    boolean accepts(long token) { return token != 0 && active == token; }
    void subscribe() {
        if (active == 0) active = ++next;
    }
    void unsubscribe() { active = 0; }
}
