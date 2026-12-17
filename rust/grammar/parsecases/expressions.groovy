def a = 1 + 2 * 3 - -4 ** 2
def b = a ? 1 : 2 ?: 3
def c = a << 2 >> 1 >>> 3
def d = a in [1] && !(a instanceof String) || a =~ /x/
def (e, f) = [1, 2]
a += 1
def g = a..<b
def h = new int[3][]
def i = (String) a
def j = a?.b?[0]*.c.@d
def k = { x, y -> x + y }
def l = (x) -> x
def m = this.&foo
def n = a::b
