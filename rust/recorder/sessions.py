#!/usr/bin/env python3
"""Writes the hand-made LSP sessions that the JUnit tests do not cover (ADR-002).

Each session becomes rust/app-cases/lsp/sessions/Manual.<name>.client.jsonl, and, when it needs
files on disk before the server starts, a Manual.<name>.files/ folder that lsp-replay copies into
the workspace. Positions are computed from the source text, so edit the Groovy below freely and
run this again, then record with lsp-replay.

Usage: python3 -I rust/recorder/sessions.py
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "app-cases", "lsp", "sessions")
SRC = "{root}/src/main/groovy/"


def uri(name):
    return SRC + name


def at(text, needle, nth=0, delta=0):
    """LSP position (line, UTF-16 column) of the nth occurrence of needle, plus delta characters."""
    idx = -1
    for _ in range(nth + 1):
        idx = text.index(needle, idx + 1)
    idx += delta
    before = text[:idx]
    line = before.count("\n")
    col_text = before[before.rfind("\n") + 1:]
    col = len(col_text.encode("utf-16-le")) // 2
    return {"line": line, "character": col}


def open_(name, text, version=1):
    return {"method": "textDocument/didOpen",
            "params": {"textDocument": {"uri": uri(name), "languageId": "groovy", "version": version, "text": text}}}


def change(name, text, version):
    return {"method": "textDocument/didChange",
            "params": {"textDocument": {"uri": uri(name), "version": version}, "contentChanges": [{"text": text}]}}


def close(name):
    return {"method": "textDocument/didClose", "params": {"textDocument": {"uri": uri(name)}}}


def req(method, name, pos, **extra):
    params = {"textDocument": {"uri": uri(name)}, "position": pos}
    params.update(extra)
    return {"method": "textDocument/" + method, "params": params}


def hover(name, pos):
    return req("hover", name, pos)


def definition(name, pos):
    return req("definition", name, pos)


def type_definition(name, pos):
    return req("typeDefinition", name, pos)


def references(name, pos, include_decl=True):
    return req("references", name, pos, context={"includeDeclaration": include_decl})


def rename(name, pos, new_name):
    return req("rename", name, pos, newName=new_name)


def completion(name, pos):
    return req("completion", name, pos, context={"triggerKind": 1})


def signature_help(name, pos):
    return req("signatureHelp", name, pos)


def document_symbol(name):
    return {"method": "textDocument/documentSymbol", "params": {"textDocument": {"uri": uri(name)}}}


def workspace_symbol(query):
    return {"method": "workspace/symbol", "params": {"query": query}}


def change_range(name, edits, version):
    """A didChange with ranged edits: [(start, end, text)], positions as from at()."""
    return {"method": "textDocument/didChange",
            "params": {"textDocument": {"uri": uri(name), "version": version},
                       "contentChanges": [{"range": {"start": a, "end": b}, "text": t} for a, b, t in edits]}}


def config(classpath):
    return {"method": "workspace/didChangeConfiguration", "params": {"settings": {"groovy": {"classpath": classpath}}}}


IDIOMS = """package demo

import java.time.LocalDate

/**
 * Greets people.
 */
class Greeter {
    String name
    int count = 0
    static final String PREFIX = "Hi"

    /**
     * Says hello.
     * @param who the person
     */
    String greet(String who, int times = 1) {
        def msg = "${PREFIX} $who from ${name}"
        (1..times).each { i -> count++ }
        return msg
    }

    List<String> names(List<String> xs) {
        xs.collect { it.toUpperCase() }.findAll { it.size() > 2 }
    }
}

def g = new Greeter(name: "bob")
println g.greet("ann")
g.names(["a", "bcd"]).each { println it }
def today = LocalDate.now()
def n = 1
def big = 1.5
def s = 'single' + /slashy/
"""

ANIMAL = """package zoo

abstract class Animal {
    String name
    abstract String sound()
    String describe() {
        return name + " says " + sound()
    }
}
"""

DOG = """package zoo

class Dog extends Animal implements Comparable<Dog> {
    int age
    String sound() { "woof" }
    int compareTo(Dog other) { age <=> other.age }
}
"""

KENNEL = """package zoo

class Kennel {
    List<Dog> dogs = []
    void add(Dog d) {
        dogs << d
        d.describe()
    }
}
"""

BROKEN = """class Broken {
    void run() {
        def x = (1 +
    }
}
"""

UNRESOLVED = """import com.example.Missing

class Uses {
    Missing a
    Missing make() { new Missing() }
    NotThere b
}
"""

EMOJI = """class Emoji {
    String face = "\U0001F600\U0001F600"; int after = 1
    int other() { after + 1 }
}
"""

CRLF = "class Crlf {\r\n    int value = 1\r\n    int twice() {\r\n        value * 2\r\n    }\r\n}\r\n"

COMPLETE = """import java.util.concurrent.ConcurrentHashMap

class Complete {
    String text = "abc"
    void run() {
        def local = new ArrayList<String>()
        text.
    }
}
"""

COMPLETE_IMPORT = """import java.util.conc
class C {}
"""

COMPLETE_NEW = """class N {
    void run() {
        def m = new HashM
    }
}
"""

KINDS = """package kinds

import java.util.function.Supplier

interface Shape { double area() }

enum Color {
    RED, GREEN { String hex() { '#0f0' } };
    String hex() { '' }
}

trait Named { String name }

record Point(int x, int y) { int sum() { x + y } }

@interface Marker { int value() default 1 }

abstract class Base implements Comparable<Base>, Shape {
    protected int id
    private String secret = 's'
    static final int MAX = 3
    def dyn
    Base() { }
    Base(int id) { this.id = id }
    abstract double area()
    int compareTo(Base o) { id <=> o.id }
    static class Nested { int n }
    class Inner { def outer() { id } }
    Supplier<String> supplier() { new Supplier<String>() { String get() { 'x' } } }
}

class Square extends Base {
    double side
    double area() { side * side }
}
"""

SCRIPT = """def helper(int a) { a * 2 }
int twice(x) { x * 2 }
def v = helper(1)
println twice(v)
class InScript { def m() {} }
"""

ALPHA = """class Alpha {
    def a() {}
}
"""

BETA = """class Beta extends Alpha {
    def b() {}
}
"""

LIB = """package lib

class Lib {
    int answer() { 42 }
}
"""

OTHER = """package lib

class Other { def o }
"""

MAIN = """class Main {
    def run() { new lib.Lib().answer() }
}
"""

ON_DISK = """package lib

class FromDisk {
    static int answer() { 42 }
}
"""

USES_DISK = """class UsesDisk {
    int value() { lib.FromDisk.answer() }
}
"""

USES_JAR = """import jardemo.Widget

class UsesJar {
    Widget w = new Widget()
    int size() { w.size(3) }
}
"""

WIDGET_JAVA = """package jardemo;
public class Widget {
    public int size(int factor) { return factor * 2; }
    public String label;
}
"""

DEFS = """class Base {
    String baseProp
    int baseField = 3
    String hello(Object o) { "o" }
}

class Item extends Base {
    def name = "n"
    Item next
    def later = Item.make()
    static Item make() { new Item() }
    Item() {}
    Item(String s) { name = s }
    Item(Integer i) {}
    String hello(String s) { s }
    String hello(int i) { "i" }
    String toString() { name }
    def run(Item p, q = 1) {
        def a = new Item("x")
        a.hello("s"); a.hello(1); a.hello(new Object())
        a.baseProp; a.baseField; a.next.name; a.@name
        def b = Item.make()
        b.toString()
        def c = a.next
        c.hello(2)
        this.name; name; baseProp; later.hello("z")
        Item[] arr = [a]
        arr[0].hello("q")
        [1, 2].each { it.toString() }
        "str".trim().length()
        new Item(5); new Base()
        def d
        d.foo(); p.hello(q); q.foo()
        def (x, y) = [1, 2]
        x.foo(); String.valueOf(1)
        int[] nums = [1]
        nums[0]
    }
}
"""

DEF_LIB = """package shapes

class Shape {
    String label
    Shape copy() { new Shape(label: label) }
    double area() { 0 }
}

class Square extends Shape {
    double side
    double area() { side * side }
}
"""

DEF_MAIN = """import shapes.Shape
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
"""

DEF_SCRIPT = """import static java.lang.Math.max

def twice(int v) { v * 2 }
int counter = 0
def total = twice(3)
for (int i = 0; i < 3; i++) { counter += i }
for (String w in ["a"]) { w.size() }
try { twice(1) } catch (IllegalStateException e) { e.message }
def f = { String z -> z.trim() }
f("x")
max(1, 2)
total.toString()
class Helper { static def help() { 1 } }
Helper.help()
"""

DEF_SHAPES = """enum Color {
    RED, GREEN
    Color next() { RED }
}

class Outer {
    class Inner {
        def go() { 1 }
    }
    def use() {
        def i = new Inner()
        i.go()
        Color.RED.next()
        def anon = new Object() { def x() { 2 } }
        anon.x()
    }
}
"""

HOVERS = """package demo.hover

import java.util.concurrent.TimeUnit

/**
 * A <b>shape</b> with <code>sides</code>.
 * <p>Second <em>para</em> with <a href="x" target='_blank'>link</a>.<br/>
 * <pre>code()</pre>
 * @param none ignored
 */
abstract class Shape implements Comparable<Shape> {
    /** Count of sides. */
    protected static final int SIDES = 0
    private transient String secret = "s"
    public volatile long stamp
    /**One line doc*/
    def label = 'x'
    static List<String> names = []
    int compareTo(Shape o) { 0 }
    protected abstract double area()
    private static String[] tags(String... t) { t }
    public final <T> T pick(T a, T b) { a }
    synchronized void tick() {}
}

interface Drawable { void draw(int times) }

enum Mode { ON, OFF }

/**
 *
 */
class Box extends Shape implements Drawable {
    Box() {}
    Box(int s) { this() }
    double area() { SIDES + names.size() + secret.length() }
    void draw(int times) {
        def m = Mode.ON
        m.name()
        TimeUnit.SECONDS.toMillis(1)
        def t = tags("a", "b")
        t.length
        new Box(1).pick(1, 2)
        label.toUpperCase()
        stamp.hashCode()
        System.out.println(times)
        Math.max(1, 2)
        def map = [a: 1]
        map.a
        def list = new ArrayList<String>()
        list.add("z")
    }
}
"""


def every_position(name, text, methods=("definition", "typeDefinition")):
    """A request of each method at every position of text, line ends included."""
    out = []
    for line_no, line in enumerate(text.split("\n")):
        for col in range(len(line) + 1):
            for method in methods:
                if method == "references":
                    out.append(references(name, {"line": line_no, "character": col}))
                elif method == "signatureHelp":
                    out.append(signature_help(name, {"line": line_no, "character": col}))
                elif method == "completion":
                    out.append(completion(name, {"line": line_no, "character": col}))
                else:
                    out.append(req(method, name, {"line": line_no, "character": col}))
    return out


def every_word(name, text, methods=("definition", "typeDefinition")):
    """A request of each method at the start of each identifier in text."""
    import re
    out = []
    for m in re.finditer(r"[A-Za-z_$][A-Za-z0-9_$]*", text):
        before = text[:m.start()]
        pos = {"line": before.count("\n"), "character": len(before) - before.rfind("\n") - 1}
        for method in methods:
            if method == "rename":
                out.append(rename(name, pos, "renamed"))
            elif method == "hover":
                out.append(hover(name, pos))
            elif method == "references":
                out.append(references(name, pos))
            else:
                out.append(req(method, name, pos))
    return out


def sessions():
    s = {}
    i = IDIOMS
    s["idioms.hover"] = [open_("Idioms.groovy", i)] + [hover("Idioms.groovy", at(i, n, k, d)) for n, k, d in [
        ("Greeter {", 0, 2), ("greet(String", 0, 1), ("who,", 0, 1), ("msg =", 0, 1), ("PREFIX =", 0, 1),
        ("g = new", 0, 0), ("g.greet", 0, 3), ("today", 0, 1), ("n = 1", 0, 0), ("big", 0, 1), ("s = 'single", 0, 0),
        ("count++", 0, 1), ("it.toUpperCase", 0, 0), ("LocalDate.now", 0, 2), ("names(List", 0, 1), ("i ->", 0, 0),
        ("println g", 0, 2), ("package demo", 0, 2)]]
    s["idioms.navigation"] = [open_("Idioms.groovy", i)] + [
        definition("Idioms.groovy", at(i, "g.greet", 0, 3)),
        definition("Idioms.groovy", at(i, "$who", 0, 2)),
        definition("Idioms.groovy", at(i, "${name}", 0, 3)),
        definition("Idioms.groovy", at(i, "g.names", 0, 0)),
        definition("Idioms.groovy", at(i, "LocalDate.now", 0, 2)),
        definition("Idioms.groovy", at(i, "count++", 0, 1)),
        type_definition("Idioms.groovy", at(i, "g.greet", 0, 0)),
        type_definition("Idioms.groovy", at(i, "today", 0, 1)),
        type_definition("Idioms.groovy", at(i, "msg", 1, 1)),
    ]
    s["idioms.references_rename"] = [open_("Idioms.groovy", i)] + [
        references("Idioms.groovy", at(i, "String name", 0, 8)),
        references("Idioms.groovy", at(i, "greet(String", 0, 1)),
        references("Idioms.groovy", at(i, "msg =", 0, 1), include_decl=False),
        references("Idioms.groovy", at(i, "Greeter {", 0, 2)),
        rename("Idioms.groovy", at(i, "greet(String", 0, 1), "salute"),
        rename("Idioms.groovy", at(i, "Greeter {", 0, 2), "Welcomer"),
        rename("Idioms.groovy", at(i, "count = 0", 0, 1), "total"),
        rename("Idioms.groovy", at(i, "msg =", 0, 1), "text"),
    ]
    s["idioms.symbols"] = [open_("Idioms.groovy", i), document_symbol("Idioms.groovy"),
                           workspace_symbol("Gre"), workspace_symbol(""), workspace_symbol("zzz")]
    s["idioms.signature_completion"] = [open_("Idioms.groovy", i)] + [
        signature_help("Idioms.groovy", at(i, 'greet("ann")', 0, 6)),
        signature_help("Idioms.groovy", at(i, 'names(["a"', 0, 6)),
        completion("Idioms.groovy", at(i, "g.greet", 0, 2)),
        completion("Idioms.groovy", at(i, "g.greet", 0, 4)),
        completion("Idioms.groovy", at(i, "today", 0, 2)),
    ]

    zoo = [open_("zoo/Animal.groovy", ANIMAL), open_("zoo/Dog.groovy", DOG), open_("zoo/Kennel.groovy", KENNEL)]
    s["multifile.navigation"] = zoo + [
        definition("zoo/Kennel.groovy", at(KENNEL, "d.describe", 0, 3)),
        definition("zoo/Dog.groovy", at(DOG, "extends Animal", 0, 9)),
        definition("zoo/Kennel.groovy", at(KENNEL, "List<Dog>", 0, 6)),
        type_definition("zoo/Kennel.groovy", at(KENNEL, "d.describe", 0, 0)),
        hover("zoo/Kennel.groovy", at(KENNEL, "d.describe", 0, 3)),
        hover("zoo/Dog.groovy", at(DOG, "sound()", 0, 1)),
        references("zoo/Animal.groovy", at(ANIMAL, "describe()", 0, 1)),
        references("zoo/Animal.groovy", at(ANIMAL, "class Animal", 0, 7)),
        rename("zoo/Animal.groovy", at(ANIMAL, "describe()", 0, 1), "explain"),
        workspace_symbol("o"),
        document_symbol("zoo/Dog.groovy"),
        completion("zoo/Kennel.groovy", at(KENNEL, "d.describe", 0, 2)),
    ]
    s["multifile.edit_close"] = zoo + [
        change("zoo/Kennel.groovy", KENNEL.replace("d.describe()", "d.sound()"), 2),
        definition("zoo/Kennel.groovy", at(KENNEL.replace("d.describe()", "d.sound()"), "d.sound", 0, 3)),
        references("zoo/Dog.groovy", at(DOG, "sound()", 0, 1)),
        close("zoo/Dog.groovy"),
        workspace_symbol("Dog"),
        change("zoo/Animal.groovy", ANIMAL.replace("describe", "summary"), 2),
        workspace_symbol("summary"),
    ]

    s["errors.syntax"] = [open_("Broken.groovy", BROKEN), open_("zoo/Dog.groovy", DOG),
                          hover("Broken.groovy", at(BROKEN, "run", 0, 1)),
                          document_symbol("Broken.groovy"),
                          hover("zoo/Dog.groovy", at(DOG, "sound", 0, 1)),
                          change("Broken.groovy", BROKEN.replace("(1 + ", "(1 + 2)"), 2),
                          hover("Broken.groovy", at(BROKEN, "run", 0, 1))]
    s["errors.unresolved"] = [open_("Uses.groovy", UNRESOLVED),
                              hover("Uses.groovy", at(UNRESOLVED, "Missing a", 0, 9)),
                              definition("Uses.groovy", at(UNRESOLVED, "Missing make", 0, 1)),
                              document_symbol("Uses.groovy")]
    s["errors.edit_to_broken_and_back"] = [open_("zoo/Dog.groovy", DOG),
                                           change("zoo/Dog.groovy", DOG.replace("{ \"woof\" }", "{ \"woof\" "), 2),
                                           document_symbol("zoo/Dog.groovy"),
                                           change("zoo/Dog.groovy", DOG, 3),
                                           document_symbol("zoo/Dog.groovy")]

    s["positions.emoji"] = [open_("Emoji.groovy", EMOJI),
                            hover("Emoji.groovy", at(EMOJI, "after = 1", 0, 1)),
                            definition("Emoji.groovy", at(EMOJI, "after + 1", 0, 1)),
                            references("Emoji.groovy", at(EMOJI, "after = 1", 0, 1)),
                            document_symbol("Emoji.groovy")]
    s["positions.crlf"] = [open_("Crlf.groovy", CRLF),
                           definition("Crlf.groovy", at(CRLF, "value * 2", 0, 1)),
                           hover("Crlf.groovy", at(CRLF, "twice", 0, 1)),
                           references("Crlf.groovy", at(CRLF, "value = 1", 0, 1)),
                           document_symbol("Crlf.groovy")]
    s["positions.outside_document"] = [open_("zoo/Dog.groovy", DOG),
                                       hover("zoo/Dog.groovy", {"line": 2, "character": 500}),
                                       hover("zoo/Dog.groovy", {"line": 400, "character": 0}),
                                       definition("zoo/Dog.groovy", {"line": 400, "character": 3}),
                                       references("zoo/Dog.groovy", {"line": 2, "character": 500}),
                                       hover("Unopened.groovy", {"line": 0, "character": 0})]

    s["completion.members_and_types"] = [open_("Complete.groovy", COMPLETE),
                                         completion("Complete.groovy", at(COMPLETE, "text.", 0, 5)),
                                         completion("Complete.groovy", at(COMPLETE, "local =", 0, 3)),
                                         completion("Complete.groovy", at(COMPLETE, "ConcurrentHashMap", 0, 10))]
    s["completion.import"] = [open_("C.groovy", COMPLETE_IMPORT),
                              completion("C.groovy", at(COMPLETE_IMPORT, "conc", 0, 4))]
    s["completion.constructor"] = [open_("N.groovy", COMPLETE_NEW),
                                   completion("N.groovy", at(COMPLETE_NEW, "HashM", 0, 5))]

    s["workspace.files_on_disk"] = [open_("UsesDisk.groovy", USES_DISK),
                                    definition("UsesDisk.groovy", at(USES_DISK, "answer", 0, 1)),
                                    workspace_symbol("FromDisk"),
                                    hover("UsesDisk.groovy", at(USES_DISK, "answer", 0, 1))]
    s["config.classpath_jar"] = [open_("UsesJar.groovy", USES_JAR),
                                 hover("UsesJar.groovy", at(USES_JAR, "Widget w", 0, 1)),
                                 config(["{rootpath}/lib/widget.jar"]),
                                 hover("UsesJar.groovy", at(USES_JAR, "Widget w", 0, 1)),
                                 completion("UsesJar.groovy", at(USES_JAR, "w.size", 0, 2)),
                                 signature_help("UsesJar.groovy", at(USES_JAR, "size(3", 0, 5)),
                                 config(["{rootpath}/lib/missing.jar"]),
                                 hover("UsesJar.groovy", at(USES_JAR, "Widget w", 0, 1)),
                                 {"method": "workspace/didChangeConfiguration", "params": {"settings": "not an object"}}]

    s["protocol.unknown_and_lifecycle"] = [open_("zoo/Dog.groovy", DOG),
                                           {"method": "textDocument/formatting",
                                            "params": {"textDocument": {"uri": uri("zoo/Dog.groovy")},
                                                       "options": {"tabSize": 4, "insertSpaces": True}}},
                                           {"method": "custom/notAMethod", "params": {}},
                                           {"method": "$/unknownRequest", "params": {}},
                                           {"method": "$/cancelRequest", "params": {"id": 99}, "notification": True},
                                           {"method": "textDocument/didSave",
                                            "params": {"textDocument": {"uri": uri("zoo/Dog.groovy")}}}]
    k = KINDS
    s["symbols.kinds"] = [open_("kinds/Kinds.groovy", k), document_symbol("kinds/Kinds.groovy"),
                          workspace_symbol(""), workspace_symbol("A"), workspace_symbol("in"),
                          workspace_symbol("<init>"), workspace_symbol("zzz")]
    s["symbols.script"] = [open_("Script.groovy", SCRIPT), document_symbol("Script.groovy"), workspace_symbol("")]
    broken = ALPHA.replace("def a() {}", "def a( {}")
    renamed = ALPHA.replace("Alpha", "Alpha2")
    s["symbols.broken_order"] = [
        open_("Alpha.groovy", ALPHA), open_("Beta.groovy", BETA),
        document_symbol("Alpha.groovy"), document_symbol("Beta.groovy"),
        change("Alpha.groovy", broken, 2),
        document_symbol("Alpha.groovy"), document_symbol("Beta.groovy"), workspace_symbol("a"),
        change("Alpha.groovy", renamed, 3),
        document_symbol("Alpha.groovy"), document_symbol("Beta.groovy"), workspace_symbol(""),
    ]
    s["symbols.disk"] = [
        open_("Main.groovy", MAIN), workspace_symbol(""),
        open_("lib/Lib.groovy", LIB.replace("answer", "reply")), workspace_symbol(""),
        close("lib/Lib.groovy"), workspace_symbol(""),
        document_symbol("lib/Other.groovy"), workspace_symbol("o"),
    ]
    r = ALPHA
    s["symbols.range_edit"] = [
        open_("Alpha.groovy", r), document_symbol("Alpha.groovy"),
        change_range("Alpha.groovy", [(at(r, "def a"), at(r, "def a"), "def z() {}\n    ")], 2),
        document_symbol("Alpha.groovy"),
        change_range("Alpha.groovy", [(at(r, "Alpha"), at(r, "Alpha", 0, 5), "Gamma"),
                                       (at(r, "def"), at(r, "def"), "BROKEN")], 3),
        document_symbol("Alpha.groovy"),
        change_range("Alpha.groovy", [({"line": 2, "character": 0}, {"line": 2, "character": 999}, "x")], 4),
        document_symbol("Alpha.groovy"), workspace_symbol(""),
    ]
    s["symbols.config"] = [
        open_("Alpha.groovy", ALPHA), open_("Beta.groovy", BETA), document_symbol("Beta.groovy"),
        config(["/nonexistent/lib.jar"]), workspace_symbol(""), document_symbol("Alpha.groovy"),
    ]
    s["definition.members"] = [open_("Defs.groovy", DEFS)] + every_word("Defs.groovy", DEFS)
    s["definition.cross_file"] = (
        [open_("shapes/Shapes.groovy", DEF_LIB), open_("Drawing.groovy", DEF_MAIN)]
        + every_word("Drawing.groovy", DEF_MAIN)
        + [change("shapes/Shapes.groovy", DEF_LIB.replace("double area() { 0 }", "\n    double area() { 0 }"), 2)]
        + every_word("Drawing.groovy", DEF_MAIN)
        + every_word("shapes/Shapes.groovy", DEF_LIB, ("definition",))
        + [close("shapes/Shapes.groovy")]
        + every_word("Drawing.groovy", DEF_MAIN, ("definition",))
    )
    s["definition.script"] = [open_("Script.groovy", DEF_SCRIPT)] + every_word("Script.groovy", DEF_SCRIPT)
    s["definition.every_position"] = (
        [open_("Defs.groovy", DEFS), open_("Shapes.groovy", DEF_SHAPES), open_("Script.groovy", DEF_SCRIPT)]
        + every_position("Defs.groovy", DEFS)
        + every_position("Shapes.groovy", DEF_SHAPES)
        + every_position("Script.groovy", DEF_SCRIPT)
    )
    s["hover.every_position"] = (
        [open_("Defs.groovy", DEFS), open_("Shapes.groovy", DEF_SHAPES), open_("Script.groovy", DEF_SCRIPT),
         open_("demo/hover/Hovers.groovy", HOVERS), open_("Idioms.groovy", IDIOMS)]
        + every_position("Defs.groovy", DEFS, ("hover",))
        + every_position("Shapes.groovy", DEF_SHAPES, ("hover",))
        + every_position("Script.groovy", DEF_SCRIPT, ("hover",))
        + every_position("demo/hover/Hovers.groovy", HOVERS, ("hover",))
        + every_position("Idioms.groovy", IDIOMS, ("hover",))
    )
    s["hover.cross_file"] = (
        [open_("shapes/Shapes.groovy", DEF_LIB), open_("Drawing.groovy", DEF_MAIN)]
        + every_word("Drawing.groovy", DEF_MAIN, ("hover",))
        + [close("shapes/Shapes.groovy")]
        + every_word("Drawing.groovy", DEF_MAIN, ("hover",))
    )
    five = [("Defs.groovy", DEFS), ("Shapes.groovy", DEF_SHAPES), ("Script.groovy", DEF_SCRIPT),
            ("demo/hover/Hovers.groovy", HOVERS), ("Idioms.groovy", IDIOMS)]
    s["references.every_position"] = [open_(n, t) for n, t in five] + [
        r for n, t in five for r in every_position(n, t, ("references",))]
    s["rename.every_word"] = [open_(n, t) for n, t in five] + [
        r for n, t in five for r in every_word(n, t, ("rename",))]
    crlf = DEFS.replace("\n", "\r\n")
    s["rename.crlf"] = [open_("Defs.groovy", crlf)] + every_word("Defs.groovy", DEFS, ("rename", "references"))
    edited = DEF_LIB.replace("double area() { 0 }", "\n    double area() { 0 }")
    s["references.cross_file"] = (
        [open_("Drawing.groovy", DEF_MAIN), open_("shapes/Shapes.groovy", DEF_LIB)]
        + every_word("Drawing.groovy", DEF_MAIN, ("references", "rename"))
        + every_word("shapes/Shapes.groovy", DEF_LIB, ("references", "rename"))
        + [change("shapes/Shapes.groovy", edited, 2)]
        + every_word("shapes/Shapes.groovy", edited, ("references", "rename"))
        + every_word("Drawing.groovy", DEF_MAIN, ("references",))
        + [close("shapes/Shapes.groovy")]
        + every_word("Drawing.groovy", DEF_MAIN, ("references", "rename"))
    )
    three = [("Defs.groovy", DEFS), ("demo/hover/Hovers.groovy", HOVERS), ("Script.groovy", DEF_SCRIPT)]
    s["signature.every_position"] = [open_(n, t) for n, t in three] + [
        r for n, t in three for r in every_position(n, t, ("signatureHelp",))]
    typing = DEFS.replace('a.hello("s"); a.hello(1); a.hello(new Object())', 'a.hello("s", ')
    typing2 = DEFS.replace('new Item(5); new Base()', 'new Item(')
    s["signature.typing"] = (
        [open_("Defs.groovy", typing)]
        + [signature_help("Defs.groovy", at(typing, 'a.hello("s", ', 0, d)) for d in range(0, 14)]
        + every_word("Defs.groovy", typing, ("definition", "hover"))
        + [change("Defs.groovy", typing2, 2)]
        + [signature_help("Defs.groovy", at(typing2, "new Item(\n", 0, d)) for d in range(0, 10)]
        + every_word("Defs.groovy", typing2, ("definition", "hover"))
    )
    dotted = DEFS.replace("b.toString()", "b.")
    s["completion.state"] = (
        [open_("Defs.groovy", dotted), open_("Script.groovy", DEF_SCRIPT)]
        + [completion("Defs.groovy", at(dotted, "b.\n", 0, 2)),
           completion("Defs.groovy", at(dotted, "new Item(5)", 0, 4)),
           completion("Defs.groovy", at(dotted, "def run", 0, -4))]
        + every_word("Defs.groovy", dotted, ("definition", "hover"))
        + [completion("Script.groovy", at(DEF_SCRIPT, "f(\"x\")", 0, 8))]
        + every_word("Script.groovy", DEF_SCRIPT, ("definition", "hover"))
        + every_position("Defs.groovy", dotted, ("completion",))[:400:7]
        + every_word("Defs.groovy", dotted, ("definition",))
    )
    blanks = []
    for line_no, line in enumerate(DEFS.split("\n")):
        blanks.append({"line": line_no, "character": len(line)})
    s["completion.placeholder"] = [open_("Defs.groovy", DEFS)] + [
        r for i, pos in enumerate(blanks[:40])
        for r in [completion("Defs.groovy", pos)]
        + every_word("Defs.groovy", DEFS.split("\n")[0] + "\n", ("definition",))
        + [definition("Defs.groovy", at(DEFS, "a.next.name", 0, 7)),
           hover("Defs.groovy", at(DEFS, "c.hello", 0, 2)),
           signature_help("Defs.groovy", at(DEFS, "hello(2)", 0, 6))]]
    broken = DEF_MAIN.replace("s.area(); s.copy().label; first.side; s.label", "s.ar")
    broken = broken.replace("Shape t = s.copy()", "Shape t = new Squa")
    s["completion.broken"] = (
        [open_("shapes/Shapes.groovy", DEF_LIB), open_("Drawing.groovy", broken)]
        + [completion("Drawing.groovy", at(broken, "s.ar", 0, 4)),
           completion("Drawing.groovy", at(broken, "new Squa", 0, 8)),
           completion("Drawing.groovy", at(broken, "new Squa", 0, 4)),
           signature_help("Drawing.groovy", at(broken, "s.ar", 0, 2))]
        + every_word("shapes/Shapes.groovy", DEF_LIB, ("definition", "references"))
        + every_word("Drawing.groovy", broken, ("definition",))
        + [completion("shapes/Shapes.groovy", at(DEF_LIB, "double side", 0, 0))]
        + [change("Drawing.groovy", DEF_MAIN, 2)]
        + every_word("Drawing.groovy", DEF_MAIN, ("definition", "hover"))
        + every_word("shapes/Shapes.groovy", DEF_LIB, ("references",))
    )
    def word_points(name, text, offsets):
        import re
        out = []
        for m in re.finditer(r"[A-Za-z_$][A-Za-z0-9_$]*", text):
            for d in offsets:
                k = m.start() + d if d >= 0 else m.end()
                # a short prefix lists up to 1000 classes per answer, an import every class
                line_text = text[text.rfind("\n", 0, m.start()) + 1:].split("\n")[0]
                if k > m.end() or k - m.start() < 3 and d != 2 or line_text.startswith(("import", "package")):
                    continue
                before = text[:k]
                pos = {"line": before.count("\n"), "character": len(before) - before.rfind("\n") - 1}
                out.append(completion(name, pos))
        return out
    four = [("Defs.groovy", DEFS), ("demo/hover/Hovers.groovy", HOVERS), ("Script.groovy", DEF_SCRIPT),
            ("Shapes.groovy", DEF_SHAPES)]
    # word ends of words of three letters or more, and a few two-letter prefixes: a short prefix
    # lists up to 1000 classes per answer, which makes the recording large
    s["completion.words"] = [open_(n, t) for n, t in four] + [
        r for n, t in four for r in word_points(n, t, (-1,))] + word_points("Defs.groovy", DEFS, (2,))[:5]
    s["completion.empty_prefix"] = [open_(n, t) for n, t in four] + [
        completion("Defs.groovy", at(DEFS, "def a = new", 0, 0)),
        completion("Defs.groovy", at(DEFS, "        def b", 0, 0)),
        completion("demo/hover/Hovers.groovy", at(HOVERS, "import java", 0, 7)),
        completion("demo/hover/Hovers.groovy", at(HOVERS, "extends Shape", 0, 8)),
        completion("demo/hover/Hovers.groovy", at(HOVERS, "implements Drawable", 0, 11)),
        completion("Script.groovy", at(DEF_SCRIPT, "total.toString", 0, 6)),
        completion("Defs.groovy", at(DEFS, "Item.make()", 0, 5)),
        completion("Defs.groovy", at(DEFS, "new Item(5)", 0, 4)),
    ]
    s["definition.shapes"] = [open_("Shapes.groovy", DEF_SHAPES)] + every_word("Shapes.groovy", DEF_SHAPES)
    return s


def build_widget_jar(dest):
    """Compiles jardemo.Widget into a jar with the JDK on PATH."""
    tmp = tempfile.mkdtemp()
    try:
        src = os.path.join(tmp, "jardemo")
        os.makedirs(src)
        with open(os.path.join(src, "Widget.java"), "w") as f:
            f.write(WIDGET_JAVA)
        subprocess.run(["javac", "--release", "8", "-d", os.path.join(tmp, "out"), os.path.join(src, "Widget.java")],
                       check=True, capture_output=True)
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        subprocess.run(["jar", "--create", "--date=2026-01-01T00:00:00Z", "--file", dest, "-C",
                        os.path.join(tmp, "out"), "."], check=True)
    finally:
        shutil.rmtree(tmp)


def main():
    os.makedirs(OUT, exist_ok=True)
    for old in os.listdir(OUT):
        path = os.path.join(OUT, old)
        if old.startswith("Manual."):
            shutil.rmtree(path) if os.path.isdir(path) else os.remove(path)
    for name, messages in sessions().items():
        with open(os.path.join(OUT, f"Manual.{name}.client.jsonl"), "w", encoding="utf-8") as f:
            for m in messages:
                m = {k: v for k, v in m.items() if k != "notification"}
                f.write(json.dumps(m, ensure_ascii=False) + "\n")
    disk = os.path.join(OUT, "Manual.workspace.files_on_disk.files", "src", "main", "groovy", "lib")
    os.makedirs(disk)
    with open(os.path.join(disk, "FromDisk.groovy"), "w") as f:
        f.write(ON_DISK)
    build_widget_jar(os.path.join(OUT, "Manual.config.classpath_jar.files", "lib", "widget.jar"))
    lib = os.path.join(OUT, "Manual.symbols.disk.files", "src", "main", "groovy", "lib")
    os.makedirs(lib)
    for name, text in (("Lib.groovy", LIB), ("Other.groovy", OTHER)):
        with open(os.path.join(lib, name), "w") as f:
            f.write(text)
    print(f"wrote {len(sessions())} sessions to {os.path.normpath(OUT)}")


if __name__ == "__main__":
    sys.exit(main())
