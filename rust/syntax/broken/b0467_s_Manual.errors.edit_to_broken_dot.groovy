package zoo

class Dog extends Animal implements Comparable<Dog> {
    int age
    String sound() { "woof" }
    int compareTo(Dog other) { age <=> other.age. }
}
