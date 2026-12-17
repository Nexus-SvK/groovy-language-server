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
