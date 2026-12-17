import shapes.Shape
import shapes.Square as Sq

class Drawing {
    List<Shape> shapes = []
    Sq first
    def draw() {
        def s = new Sq(side: 2)
        s.area(); s.copy().label; first.side; s.label
        Shape t = s.copy()
        t.area()
        shapes[0].area()
    }
}
