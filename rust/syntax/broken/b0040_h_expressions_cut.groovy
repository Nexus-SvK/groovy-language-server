class Expressions {
    def ops(int a, int b) {
        def sum = a + b - a * b / 2 % 3
        def pow = a ** 2
        def bits = (a & b) | (a ^ b) << 1 >> 1 >>> 1
        def neg = -a + +b + ~a
        def logic = !(a > b) && a <= b || a != b
        def cmp = a <=> b
        def tern = a > b ? a : b
        def elvis = null ?: "default"
        a++; --b
        a += 1; a -= 1; a *= 2; a /= 2; a %= 3; a **= 2; a <<= 1; a >>= 1; a |= 1; a &= 1; a ^= 1
        def isIn = a in [1, 2, 3]
        def notIn = a !in [4]
        def inst = sum instanceof Integer
        def notInst = sum !instanceof String
        def same = sum === tern
        def notSame = sum !== tern
        def match = "abc" =~ /a.c/
        def fullMatch = "abc" ==~ /abc/
        def pattern = ~/x+/
        return [sum, pow, bits, neg, logic, cmp, tern, elvis, isIn, notIn, inst, notInst, same, notSame, match, fullMatch, pattern]
    }

    def access(Map m, List<String> l, Expressions other) {
        def safe = other?.toString()
        def spread = l*.size()
        def attr = other.@hidden
        def ptr = this.&ops
        def ref = String::valueOf
        def sub = l[0] + m['key'] + m.key
        def safeIdx = l?[1]
        def range = (1..5) + (1..<5) + ('a'..'c')
        def list = [1, 2, [3, 4]]
        def map = [a: 1, 'b': 2, (sub): 3, *: m]
        def empty = [:]
        def cast = (String) safe
        def asType = list as Set
        def arr = new int[3]
        def arr2 = new String[2][3]
        def init = [1, 2] as int[]
        return [safe, spread, attr, ptr, ref, sub, safeIdx, range, list, map, empty, cast, asType, arr, arr2, init]
    }

    private int hidden = 0

    def literals() {
        def i = 42
        def l = 42L
