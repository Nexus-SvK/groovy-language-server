def a = 1
for (i in [1]) {
  def x = switch (a) {
    case 1 -> { break }
    default -> 2
  }
}
