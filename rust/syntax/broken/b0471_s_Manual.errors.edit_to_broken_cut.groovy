package zoo

class Dog extends Animal implements Comparable<Dog> {
    int age
    String sound() { "woof" }
