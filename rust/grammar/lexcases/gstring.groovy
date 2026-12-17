def b = 1
def s = "a $b c ${b + 1} e"
def t = """triple $b
 "" "quoted" $b.c.d end"""
def n = "${"${b}"}"
def e = "$b."
def m = "x $"
