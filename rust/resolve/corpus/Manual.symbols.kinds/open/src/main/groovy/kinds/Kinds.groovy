package kinds

import java.util.function.Supplier

interface Shape { double area() }

enum Color {
    RED, GREEN { String hex() { '#0f0' } };
    String hex() { '' }
}

trait Named { String name }

record Point(int x, int y) { int sum() { x + y } }

@interface Marker { int value() default 1 }

abstract class Base implements Comparable<Base>, Shape {
    protected int id
    private String secret = 's'
    static final int MAX = 3
    def dyn
    Base() { }
    Base(int id) { this.id = id }
    abstract double area()
    int compareTo(Base o) { id <=> o.id }
    static class Nested { int n }
    class Inner { def outer() { id } }
    Supplier<String> supplier() { new Supplier<String>() { String get() { 'x' } } }
}

class Square extends Base {
    double side
    double area() { side * side }
}
