package fixture;

public enum Color implements Shape {
    RED(1), GREEN(2);
    private final int code;
    Color(int code) { this.code = code; }
    public double area() { return code; }
    public enum Shade { LIGHT, DARK }
}
