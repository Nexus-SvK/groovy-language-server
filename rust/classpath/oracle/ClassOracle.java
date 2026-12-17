// Oracle for rust/classpath (unit 3). Dumps, as JSON, the class facts the Java server's providers
// read through ClassNode / MethodNode / FieldNode, and the ClassGraph index the server builds.
//
// It resolves classes the way the server does: a GroovyClassLoader whose parent is the platform
// loader (CompilationUnitFactory.java:74) and a compilation unit compiled to CANONICALIZATION,
// so each class is whatever ResolveVisitor gives a field declared with that type. The ClassGraph
// scan is the one in GroovyServices.java:426-428.
//
// Usage (Temurin 21 only, ADR-014):
//   java -cp <server-all.jar>:<classes dir> ClassOracle classes <out.json> <jar>... -- <class>...
//   java -cp <server-all.jar>:<classes dir> ClassOracle index <out.json> [<jar>...]
import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import groovy.lang.GroovyClassLoader;
import io.github.classgraph.ClassGraph;
import io.github.classgraph.ClassInfo;
import io.github.classgraph.PackageInfo;
import io.github.classgraph.ScanResult;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import org.codehaus.groovy.ast.ClassNode;
import org.codehaus.groovy.ast.ConstructorNode;
import org.codehaus.groovy.ast.FieldNode;
import org.codehaus.groovy.ast.MethodNode;
import org.codehaus.groovy.ast.Parameter;
import org.codehaus.groovy.ast.PropertyNode;
import org.codehaus.groovy.control.CompilationUnit;
import org.codehaus.groovy.control.CompilerConfiguration;
import org.codehaus.groovy.control.Phases;

public class ClassOracle {
    public static void main(String[] args) throws Exception {
        String mode = args[0];
        String out = args[1];
        List<String> jars = new ArrayList<>();
        List<String> classes = new ArrayList<>();
        boolean afterDashes = false;
        for (int i = 2; i < args.length; i++) {
            if (args[i].equals("--")) {
                afterDashes = true;
            } else if (afterDashes) {
                classes.add(args[i]);
            } else {
                jars.add(args[i]);
            }
        }
        CompilerConfiguration config = new CompilerConfiguration();
        config.setClasspathList(jars);
        GroovyClassLoader loader = new GroovyClassLoader(ClassLoader.getSystemClassLoader().getParent(), config, true);
        JsonObject root = new JsonObject();
        root.addProperty("java.version", System.getProperty("java.version"));
        root.addProperty("java.home", System.getProperty("java.home"));
        if (mode.equals("classes")) {
            root.add("classes", dumpClasses(config, loader, classes));
        } else {
            root.add("index", dumpIndex(loader));
        }
        Gson gson = new GsonBuilder().disableHtmlEscaping().setPrettyPrinting().serializeNulls().create();
        try (Writer w = Files.newBufferedWriter(Paths.get(out), StandardCharsets.UTF_8)) {
            gson.toJson(root, w);
        }
    }

    // Each class becomes the type of a field of a probe class; resolution happens in
    // ResolveVisitor during semantic analysis, as for any source the server compiles. One compile
    // per class, so that a class Groovy cannot resolve is reported instead of failing the run.
    static JsonArray dumpClasses(CompilerConfiguration config, GroovyClassLoader loader, List<String> classes) {
        JsonArray result = new JsonArray();
        for (String name : classes) {
            String src = "class Probe__ {\n  " + name.replace('$', '.') + " f\n}\n";
            CompilationUnit unit = new CompilationUnit(config, null, loader);
            unit.addSource("Probe__.groovy", src);
            try {
                unit.compile(Phases.CANONICALIZATION);
            } catch (Exception e) {
                JsonObject o = new JsonObject();
                o.addProperty("requested", name);
                o.addProperty("unresolved", true);
                result.add(o);
                continue;
            }
            ClassNode probe = unit.getAST().getClasses().stream().filter(c -> c.getName().equals("Probe__"))
                    .findFirst().orElseThrow();
            result.add(classJson(name, probe.getField("f").getType()));
        }
        return result;
    }

    static JsonObject classJson(String requested, ClassNode node) {
        JsonObject o = new JsonObject();
        o.addProperty("requested", requested);
        ClassNode r = node.redirect();
        o.addProperty("node", r.getClass().getSimpleName());
        o.addProperty("name", node.getName());
        o.addProperty("nameWithoutPackage", node.getNameWithoutPackage());
        o.addProperty("packageName", node.getPackageName());
        o.addProperty("modifiers", node.getModifiers());
        o.addProperty("isInterface", node.isInterface());
        o.addProperty("isEnum", node.isEnum());
        o.addProperty("isAbstract", node.isAbstract());
        o.addProperty("isSyntheticPublic", node.isSyntheticPublic());
        ClassNode sup = node.getSuperClass();
        o.add("superClass", sup == null ? null : typeJson(sup));
        JsonArray ifaces = new JsonArray();
        for (ClassNode i : node.getInterfaces()) {
            ifaces.add(typeJson(i));
        }
        o.add("interfaces", ifaces);
        JsonArray fields = new JsonArray();
        for (FieldNode f : node.getFields()) {
            JsonObject fo = new JsonObject();
            fo.addProperty("name", f.getName());
            fo.addProperty("modifiers", f.getModifiers());
            fo.add("type", typeJson(f.getType()));
            fields.add(fo);
        }
        o.add("fields", fields);
        JsonArray props = new JsonArray();
        for (PropertyNode p : node.getProperties()) {
            props.add(p.getName());
        }
        o.add("properties", props);
        JsonArray methods = new JsonArray();
        for (MethodNode m : node.getMethods()) {
            methods.add(methodJson(m));
        }
        o.add("methods", methods);
        JsonArray ctors = new JsonArray();
        for (ConstructorNode c : node.getDeclaredConstructors()) {
            ctors.add(methodJson(c));
        }
        o.add("constructors", ctors);
        return o;
    }

    static JsonObject methodJson(MethodNode m) {
        JsonObject o = new JsonObject();
        o.addProperty("name", m.getName());
        o.addProperty("modifiers", m.getModifiers());
        if (!(m instanceof ConstructorNode)) {
            o.add("returnType", typeJson(m.getReturnType()));
        }
        JsonArray params = new JsonArray();
        for (Parameter p : m.getParameters()) {
            JsonObject po = new JsonObject();
            po.addProperty("name", p.getName());
            po.add("type", typeJson(p.getType()));
            params.add(po);
        }
        o.add("parameters", params);
        return o;
    }

    // What providers read from a type: getName(), getNameWithoutPackage(), isArray() and
    // getComponentType(); placeholders show whether a type variable stayed a type variable.
    static JsonObject typeJson(ClassNode t) {
        JsonObject o = new JsonObject();
        o.addProperty("name", t.getName());
        o.addProperty("nameWithoutPackage", t.getNameWithoutPackage());
        if (t.isGenericsPlaceHolder()) {
            o.addProperty("placeholder", true);
        }
        if (t.isArray()) {
            o.add("componentType", typeJson(t.getComponentType()));
        }
        return o;
    }

    static JsonObject dumpIndex(GroovyClassLoader loader) {
        JsonObject o = new JsonObject();
        try (ScanResult scan = new ClassGraph().overrideClassLoaders(loader).enableClassInfo()
                .enableSystemJarsAndModules().scan()) {
            Map<String, JsonObject> classes = new TreeMap<>();
            for (ClassInfo c : scan.getAllClasses()) {
                JsonObject co = new JsonObject();
                co.addProperty("simpleName", c.getSimpleName());
                co.addProperty("packageName", c.getPackageName());
                co.addProperty("isInterface", c.isInterface());
                co.addProperty("isEnum", c.isEnum());
                classes.put(c.getName(), co);
            }
            JsonObject cj = new JsonObject();
            classes.forEach(cj::add);
            o.add("classes", cj);
            List<String> packages = new ArrayList<>();
            for (PackageInfo p : scan.getPackageInfo()) {
                packages.add(p.getName());
            }
            packages.sort(null);
            JsonArray pj = new JsonArray();
            packages.forEach(pj::add);
            o.add("packages", pj);
        }
        // Which class loader each JDK module belongs to: Groovy resolves through the platform
        // loader, so modules of the application loader are not visible to resolution.
        JsonObject modules = new JsonObject();
        Map<String, String> sorted = new TreeMap<>();
        for (Module m : ModuleLayer.boot().modules()) {
            ClassLoader l = m.getClassLoader();
            sorted.put(m.getName(), l == null ? "boot" : l == ClassLoader.getPlatformClassLoader() ? "platform" : "app");
        }
        sorted.forEach(modules::addProperty);
        o.add("bootLayerModules", modules);
        return o;
    }
}
