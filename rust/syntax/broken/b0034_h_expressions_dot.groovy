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
        def sub = l[0] + m['key'] + m.key.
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
        def big = 42G
        def hex = 0xFF
        def oct = 017
        def bin = 0b1010
        def under = 1_000_000
        def f = 1.5f
        def d = 1.5d
        def dec = 1.5
        def exp = 1e10
        def c = 'c' as char
        def t = true
        def n = null
        def s1 = 'single'
        def s2 = "double"
        def s3 = '''triple
single'''
        def s4 = """triple ${i}
double"""
        def s5 = /slashy ${i} \/ path/
        def s6 = $/dollar ${i} slashy $$ /$
        def gs = "a $i b ${i + 1} c ${-> i} d $s1.length e"
        def esc = "tab\t newline\n unicodeé quote\""
        return [i, l, big, hex, oct, bin, under, f, d, dec, exp, c, t, n, s1, s2, s3, s4, s5, s6, gs, esc]
    }
}
