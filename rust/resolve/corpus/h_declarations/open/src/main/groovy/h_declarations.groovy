package com.example.decl

import java.util.concurrent.*
import java.util.function.Function
import static java.lang.Math.max
import static java.lang.Math.*
import java.util.ArrayList as AL
import groovy.transform.CompileStatic

@interface Marker {
    String value() default ""
    int[] numbers() default []
}

interface Shape {
    double area()
    default String describe() { "shape" }
}

trait Named {
    String name
    String greet() { "I am $name" }
}

enum Color {
    RED, GREEN('g'), BLUE {
        @Override
        String code() { 'b!' }
    }

    private final String c

    Color() { this('?') }
    Color(String c) { this.c = c }
    String code() { c }
}

record Point(int x, int y) {
    Point {
        assert x >= 0
    }
    int sum() { x + y }
}

@Marker(value = "abs", numbers = [1, 2])
abstract class Base<T extends Comparable<T>> implements Shape, Named {
    protected T value
    public static final int LIMIT = 10
    private String secret
    def untyped
    static int counter

    static {
        counter = 1
    }

    {
        untyped = 'instance init'
    }

    Base() { this(null) }
    Base(T value) {
        super()
        this.value = value
    }

    abstract double area()

    final <R> R map(Function<? super T, ? extends R> f) { f.apply(value) }

    static int twice(int... xs) { xs.sum() * 2 }

    protected synchronized void locked() throws IOException {}

    @Override
    String toString() { "Base($value)" }

    static class Nested {
        int n
    }

    class Inner {
        def outer() { value }
    }
}

@CompileStatic
class Circle extends Base<Integer> {
    double r = 1.0d

    Circle(int r) {
        super(r)
        this.r = r
    }

    double area() { Math.PI * r * r }

    def anonymous() {
        new Runnable() {
            void run() { println "run" }
        }
    }

    def generic(List<? extends Number> nums, Map<String, List<Integer>> m) {
        new HashMap<String, Integer>()
    }

    def defaults(int a = 1, String b = "x") { "$a$b" }
}
