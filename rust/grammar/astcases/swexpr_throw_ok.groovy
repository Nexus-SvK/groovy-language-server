def x = switch (1) {
  case 1: throw new RuntimeException()
  default: yield 2
}
