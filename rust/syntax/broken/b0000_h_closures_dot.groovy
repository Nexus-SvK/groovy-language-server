class Closures {
    def run(List<Integer> xs) {
        def c0 = { -> 1 }
        def c1 = { it * 2 }
        def c2 = { int a, b = 3 -> a + b }
        def lambda = (int a, int b) -> a + b
        def lambda1 = x -> x + 1
        def lambdaBlock = (x) -> { return x }
        xs.each { println it }
        xs.eachWithIndex { v, i -> println "$i:$v" }
        def sorted = xs.sort { a, b -> b <=> a }.collect { it.toString() }
        def nested = xs.collect { a -> xs.collect { b -> a * b } }
        xs.inject(0) { acc, v -> acc + v }
        withThing(1) {
            println delegate
        }
        def curried = c2.curry(1)
        c1(5)
        c1.call(5)
        return [c0, c1, c2, lambda, lambda1, lambdaBlock, sorted., nested, curried]
    }

    def withThing(int n, Closure body) {
        body.delegate = n
        body()
    }
}
