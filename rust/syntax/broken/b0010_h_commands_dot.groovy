println "hello"
println("parens")
def greet(String who) { "hi $who" }
greet "bob"
def move(Map args) { args }
move to: "left", by: 3
move(to: "right", by: 2)
def take(n) { [of: { what -> [n, what] }] }
take 2 of "apples"
take(3).of("pears")
def configure(Closure c) { c() }
configure {
    println "inside"
}
def list = [3, 1, 2]
list.sort().each { println it }
def (a, b) = [1, 2]
def. (int x, String y) = [3, "y"]
(a, b) = [b, a]
assert a == 2
label: println "labelled"
