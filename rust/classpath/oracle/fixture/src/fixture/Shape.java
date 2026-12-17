package fixture;

public interface Shape extends java.io.Serializable {
    double area();
    default String describe(String prefix) { return prefix; }
    static Shape unit() { return null; }
    int SIDES = 0;
}
