enum Color {
    RED, GREEN
    Color next() { RED }
}

class Outer {
    class Inner {
        def go() { 1 }
    }
    def use() {
        def i = new Inner()
        i.go()
        Color.RED.next()
        def anon = new Object() { def x() { 2 } }
        anon.x()
    }
}
