package zoo

class Kennel {
    List<Dog> dogs = []
    void add(Dog d) {
        dogs. << d
        d.describe()
    }
}
