import static java.lang.Math.max

def twice(int v) { v * 2 }
int counter = 0
def total = twice(3)
for (int i = 0; i < 3; i++) { counter += i }
for (String w in ["a"]) { w.size() }
try { twice(1) } catch (IllegalStateException e) { e.message }
def f = { String z -> z.trim() }
f("x")
max(1, 2)
total.toString()
class Helper { static def help() { 1 } }
Helper.help()
