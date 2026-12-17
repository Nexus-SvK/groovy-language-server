package demo.hover

import java.util.concurrent.TimeUnit

/**
 * A <b>shape</b> with <code>sides</code>.
 * <p>Second <em>para</em> with <a href="x" target='_blank'>link</a>.<br/>
 * <pre>code()</pre>
 * @param none ignored
 */
abstract class Shape implements Comparable<Shape> {
    /** Count of sides. */
    protected static final int SIDES = 0
    private transient String secret = "s"
    public volatile long stamp
    /**One line doc*/
    def label = 'x'
    static List<String> names = []
    int compareTo(Shape o) { 0 }
    protected abstract double area()
    private static String[] tags(String... t) { t }
    public final <T> T pick(T a, T b) { a }
    synchronized void tick() {}
}

interface Drawable { void draw(int times) }

enum Mode { ON, OFF }

/**
 *
 */
class Box extends Shape implements Drawable {
    Box() {}
    Box(int s) { this() }
    double area() { SIDES + names.size() + secret.length() }
    void draw(int times) {
        def m = Mode.ON
        m.name()
        TimeUnit.SECONDS.toMillis(1)
        def t = tags("a", "b")
        t.length
        new Box(1).pick(1, 2)
        label.toUpperCase()
        stamp.hashCode()
        System.out.println(times)
        Math.max(1, 2)
        def map = [a: 1]
        map.a
        def list = new ArrayList<String>()
        list.add("z")
    }
}
