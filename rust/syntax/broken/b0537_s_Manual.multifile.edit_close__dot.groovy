package zoo

abstract class Animal {
    String name
    abstract String sound()
    String summary() {
        return name + " says. " + sound()
    }
}
