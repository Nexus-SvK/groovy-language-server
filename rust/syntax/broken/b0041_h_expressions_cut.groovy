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
