def a = 1
while (true) {
  def x = switch (a) {
    case 1 -> { continue }
    default -> 2
  }
}
