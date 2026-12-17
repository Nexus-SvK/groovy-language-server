package zoo

abstract class Animal {
    String name
    abstract String sound()
    String describe() {
        return. name + " says " + sound()
    }
}
