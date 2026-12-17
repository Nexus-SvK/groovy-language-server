class Base {
    String baseProp
    int baseField = 3
    String hello(Object o) { "o" }
}

class Item extends Base {
    def name = "n"
    Item next
    def later = Item.make()
    static Item make() { new Item() }
    Item() {}
    Item(String s) { name = s }
    Item(Integer i) {}
    String hello(String s) { s }
    String hello(int i) { "i" }
    String toString() { name }
    def run(Item p, q = 1) {
        def a = new Item("x")
        a.hello("s"); a.hello(1); a.hello(new Object())
        a.baseProp; a.baseField; a.next.name; a.@name
        def b = Item.make()
        b.toString()
        def c = a.next
        c.hello(2)
        this.name; name; baseProp; later.hello("z")
        Item[] arr = [a]
        arr[0].hello("q")
        [1, 2].each { it.toString() }
        "str".trim().length()
        new Item(5); new Base()
        def d
        d.foo(); p.hello(q); q.foo()
        def (x, y) = [1, 2]
        x.foo(); String.valueOf(1)
        int[] nums = [1]
        nums[0]
    }
}
