class Statements {
    int loops(List<Integer> xs) {
        int total = 0
        for (int i = 0; i < xs.size(); i++) {
            total += xs[i]
        }
        for (x in xs) total += x
        for (def (a, b) = [0, 1]; a < 3; a++) { b++ }
        while (total > 100) { total -= 10 }
        do {
            total++
        } while (total < 5)
        outer:
        for (int j = 0; j < 3; j++) {
            for (int k = 0; k < 3; k++) {
                if (k == 1) continue outer
                if (j == 2) break outer
            }
        }
        return total
    }

    String branches(Object o) {
        if (o == null) {
            return "null"
        } else if (o instanceof String) {
            return "string"
        } else return "other"
    }

    String classic(int n) {
        switch (n) {
            case 1:
                return "one"
            case [2, 3]:
                return "few"
            case 4..10:
                break
            default:
                return "many"
        }
        return "range"
    }

    String arrows(Object v) {
        def r = switch (v) {
            case Integer -> "int"
            case String, GString -> { "text" }
            default -> "?"
        }
        return r
    }

    void errors() {
        try {
            throw new IllegalStateException("x")
        } catch (IllegalStateException | IllegalArgumentException e) {
            println e.message
        } catch (Exception e) {
            assert e != null : "never"
        } finally {
            synchronized (this) {
                println "done"
            }
        }
        try (def r = new StringReader("a.")) {
            r.read()
        }
        ;
    }
}
