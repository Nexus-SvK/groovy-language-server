package fixture;

public abstract class Named {
    public Named(String first, int second) {}
    public abstract String join(String left, String right);
    public static int add(int a, int b) { return a + b; }
}
