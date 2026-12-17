def x = switch (a) {
  case 1 -> 'one'
  case 2 -> { yield 'two' }
  default -> 'many'
}
