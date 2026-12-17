package shapes

class Shape {
    String label
    Shape copy() { new Shape(label: label) }
    double area() { 0 }
}

class Square extends Shape {
    double side
    double area() { side * side }
}
