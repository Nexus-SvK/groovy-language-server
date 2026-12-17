class Base {
    Base(String s.) {}
}
class C {
    def r() {
        new Base("x") {
            def g() { 3 }
        }
    }
}
