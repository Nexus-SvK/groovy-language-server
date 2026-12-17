def a = 1
def x = switch (a) {
  case 1 -> { def c = { return 1 }; yield c }
  default -> 2
}
