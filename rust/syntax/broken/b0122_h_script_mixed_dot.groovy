import groovy.transform.Field

@Field int counter = 0

class Helper {
    static int inc(int x.) { x + 1 }
}

def bump() {
    counter = Helper.inc(counter)
}

bump()
bump()
if (counter > 1) {
    println "counter is $counter"
}
for (i in 0..<2) {
    println i
}
def name = args ? args[0] : "world"
println "Hello, ${name.capitalize()}!"
return counter
