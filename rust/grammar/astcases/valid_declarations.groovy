interface I { default void m() {} }
abstract class C { abstract void m() }
class D { D() { super() } }
@interface A { int x() default 1 }
trait T { void m() {} }
record R(int x) {}
sealed class S permits U {}
final class U extends S {}
enum E { A; void m() {} }
class O { private static class In {} }
interface J { void m() }
class V { def m() {}; static f(int... xs) {} }
