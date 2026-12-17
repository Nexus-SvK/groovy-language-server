package fixture.sub;

public final class Leaf extends fixture.Named {
    public Leaf() { super("a", 1); }
    public String join(String l, String r) { return l + r; }
}
