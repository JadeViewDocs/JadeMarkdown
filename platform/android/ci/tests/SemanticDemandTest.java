package run.jade.markdown;

public final class SemanticDemandTest {
    public static void main(String[] args) throws Exception {
        SemanticDemand demand = new SemanticDemand();
        check(demand.current() == 0 && !demand.accepts(0), "initial viewport has no client");
        demand.subscribe();
        long first = demand.current();
        demand.subscribe();
        check(first != 0 && demand.accepts(first) && demand.current() == first, "first query starts one subscription");
        demand.unsubscribe();
        check(demand.current() == 0 && !demand.accepts(first), "disable immediately invalidates queued work");
        demand.subscribe();
        long second = demand.current();
        check(second != first && demand.accepts(second) && !demand.accepts(first),
                "reenable does not accept the old frame, geometry or event");
        demand.unsubscribe();
        check(!demand.accepts(first) && !demand.accepts(second), "detach cancels all former work");
    }

    private static void check(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }
}
