import groovy.transform.Field

@Field int counter = 0

class Helper {
    static int inc(int x) { x + 1 }
}

def bump() {
    counter = Helper.inc(counter)
}

bump()
