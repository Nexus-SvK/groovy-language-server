class Closures {
    def run(List<Integer> xs) {
        def c0 = { -> 1 }
        def c1 = { it * 2 }
        def c2 = { int a, b = 3 -> a + b }
        def lambda = (int a, int b) -> a + b
        def lambda1 = x -> x + 1
        def lambdaBlock = (x) -> { return x }
