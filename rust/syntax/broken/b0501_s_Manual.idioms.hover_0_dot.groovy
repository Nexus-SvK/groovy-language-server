package demo

import java.time.LocalDate

/**
 * Greets people.
 */
class Greeter {
    String name
    int count = 0
    static final String PREFIX = "Hi"

    /**
     * Says hello.
     * @param who the person
     */
    String greet(String who, int times = 1) {
        def msg = "${PREFIX} $who from ${name}"
        (1..times).each { i -> count++ }
        return msg
    }

    List<String> names(List<String> xs) {
        xs.collect { it.toUpperCase() }.findAll { it.size() > 2 }
    }
}

def g = new Greeter(name: "bob")
println g.greet("ann")
g.names(["a", "bcd"]).each { println. it }
def today = LocalDate.now()
def n = 1
def big = 1.5
def s = 'single' + /slashy/
