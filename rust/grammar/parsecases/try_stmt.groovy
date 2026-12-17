try (def r = open()) { r.read() } catch (IOException | RuntimeException e) { } finally { }
assert a : 'msg'
throw new X()
synchronized (a) { }
label: for (int i = 0; i < 3; i++) { continue label }
while (true) { break }
do { } while (false)
for (x in xs) { }
