package fixture;

import java.util.List;
import java.util.Map;
import java.util.function.Function;

public class Generic<T extends Number> extends java.util.AbstractList<T> implements Comparable<Generic<T>>, java.io.Serializable {
    public T value;
    protected List<T> items;
    private T[] arr;
    static int[][] grid;
    public final Map<String, ? extends List<? super Integer>> nested = null;
    public static final String CONST = "c";

    public Generic() {}
    protected Generic(T value, String... rest) { this.value = value; }

    public <U> U map(Function<? super T, ? extends U> f) { return f.apply(value); }
    public static <K extends Comparable<K>, V> Map<K, V[]> multi(K key, List<? extends V> values, long[] longs) { return null; }
    @Override public T get(int index) { return value; }
    @Override public int size() { return 0; }
    @Override public int compareTo(Generic<T> o) { return 0; }
    private void secret(double d, boolean b, char c, byte y, short s, float f) {}
    synchronized native void nat(Object o);
    public void varargs(int a, Object... more) {}

    public static class Nested { public int x; public Nested(int x) {} }
    public class Inner { public T inner() { return value; } }
    private static class Hidden {}
    protected interface ProtIface {}
}
