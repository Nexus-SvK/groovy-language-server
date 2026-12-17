import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;
import java.util.stream.Collectors;
import java.util.stream.Stream;

import org.codehaus.groovy.ast.ASTNode;
import org.codehaus.groovy.ast.AnnotatedNode;
import org.codehaus.groovy.ast.ClassNode;
import org.codehaus.groovy.ast.DynamicVariable;
import org.codehaus.groovy.ast.FieldNode;
import org.codehaus.groovy.ast.ImportNode;
import org.codehaus.groovy.ast.MethodNode;
import org.codehaus.groovy.ast.Parameter;
import org.codehaus.groovy.ast.PropertyNode;
import org.codehaus.groovy.ast.Variable;
import org.codehaus.groovy.ast.VariableScope;
import org.codehaus.groovy.ast.expr.BinaryExpression;
import org.codehaus.groovy.ast.expr.CastExpression;
import org.codehaus.groovy.ast.expr.ClassExpression;
import org.codehaus.groovy.ast.expr.ConstantExpression;
import org.codehaus.groovy.ast.expr.ConstructorCallExpression;
import org.codehaus.groovy.ast.expr.Expression;
import org.codehaus.groovy.ast.expr.MethodCallExpression;
import org.codehaus.groovy.ast.expr.PropertyExpression;
import org.codehaus.groovy.ast.expr.StaticMethodCallExpression;
import org.codehaus.groovy.ast.expr.VariableExpression;
import org.codehaus.groovy.ast.stmt.BlockStatement;
import org.codehaus.groovy.control.CompilationFailedException;
import org.codehaus.groovy.control.Phases;
import org.codehaus.groovy.control.SourceUnit;
import org.codehaus.groovy.control.messages.ExceptionMessage;
import org.codehaus.groovy.control.messages.Message;
import org.codehaus.groovy.control.messages.SimpleMessage;
import org.codehaus.groovy.control.messages.SyntaxErrorMessage;
import org.codehaus.groovy.syntax.SyntaxException;
import org.eclipse.lsp4j.DidOpenTextDocumentParams;
import org.eclipse.lsp4j.TextDocumentItem;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;

import net.prominic.groovyls.compiler.ast.ASTNodeVisitor;
import net.prominic.groovyls.compiler.control.GroovyLSCompilationUnit;
import net.prominic.groovyls.config.CompilationUnitFactory;
import net.prominic.groovyls.util.FileContentsTracker;

/**
 * Resolution oracle for unit 4: builds a workspace the way the Java server does (its own
 * CompilationUnitFactory and FileContentsTracker), compiles it to CANONICALIZATION like
 * GroovyServices.compile(), indexes it with the server's ASTNodeVisitor, and prints, for every
 * source unit in compilation order, every indexed node with the facts the providers read after
 * resolution (research/groovy-resolution.md section 3.2), plus every error the compiler collected.
 *
 * A case is a folder: open/ holds the documents opened in the order listed in open.txt (one
 * relative path per line), disk/ holds files that are only on disk, classpath.txt optional
 * entries for groovy.classpath (relative to the case folder).
 *
 * Usage: java -cp groovy-language-server-all.jar:. ResolveDump <case folder> <workspace folder>
 */
public class ResolveDump {
	public static void main(String[] args) throws Exception {
		if (args[0].equals("--errors")) {
			// Batch mode for the diagnostics oracle: each file of a folder alone in a workspace,
			// compiled like the server; prints its syntax errors (the published diagnostics).
			Gson gson = new GsonBuilder().disableHtmlEscaping().serializeNulls().create();
			Path dir = Paths.get(args[1]).toAbsolutePath();
			Path wsRoot = Paths.get(args[2]).toAbsolutePath();
			List<Path> files;
			try (Stream<Path> s = Files.list(dir)) {
				files = s.filter(p -> p.toString().endsWith(".groovy")).sorted().collect(Collectors.toList());
			}
			for (Path f : files) {
				String name = f.getFileName().toString();
				Path root = wsRoot.resolve(name.substring(0, name.length() - 7));
				Files.createDirectories(root);
				FileContentsTracker tracker = new FileContentsTracker();
				String text = new String(Files.readAllBytes(f), StandardCharsets.UTF_8);
				URI uri = root.resolve(name).toUri();
				tracker.didOpen(new DidOpenTextDocumentParams(new TextDocumentItem(uri.toString(), "groovy", 1, text)));
				GroovyLSCompilationUnit unit = new CompilationUnitFactory().create(root, tracker);
				try {
					unit.compile(Phases.CANONICALIZATION);
				} catch (Throwable e) {
					// as GroovyServices.compile()
				}
				JsonObject out = new JsonObject();
				out.addProperty("file", name);
				JsonArray errs = new JsonArray();
				for (com.google.gson.JsonElement e : errors(unit, root)) {
					if (e.getAsJsonObject().get("kind").getAsString().equals("syntax")) {
						errs.add(e);
					}
				}
				out.add("errors", errs);
				System.out.println(gson.toJson(out));
			}
			return;
		}
		Path caseDir = Paths.get(args[0]).toAbsolutePath();
		Path root = Paths.get(args[1]).toAbsolutePath();
		Gson gson = new GsonBuilder().disableHtmlEscaping().serializeNulls().create();
		System.out.println(gson.toJson(dump(caseDir, root)));
	}

	static JsonObject dump(Path caseDir, Path root) throws Exception {
		Files.createDirectories(root);
		Path disk = caseDir.resolve("disk");
		if (Files.isDirectory(disk)) {
			try (Stream<Path> files = Files.walk(disk)) {
				for (Path p : files.filter(Files::isRegularFile).collect(Collectors.toList())) {
					Path target = root.resolve(disk.relativize(p).toString());
					Files.createDirectories(target.getParent());
					Files.copy(p, target);
				}
			}
		}
		FileContentsTracker tracker = new FileContentsTracker();
		Path openList = caseDir.resolve("open.txt");
		if (Files.exists(openList)) {
			for (String rel : Files.readAllLines(openList)) {
				if (rel.trim().isEmpty()) {
					continue;
				}
				String text = new String(Files.readAllBytes(caseDir.resolve("open").resolve(rel)), StandardCharsets.UTF_8);
				URI uri = root.resolve(rel).toUri();
				tracker.didOpen(new DidOpenTextDocumentParams(new TextDocumentItem(uri.toString(), "groovy", 1, text)));
			}
		}
		CompilationUnitFactory factory = new CompilationUnitFactory();
		Path cp = caseDir.resolve("classpath.txt");
		if (Files.exists(cp)) {
			List<String> entries = new ArrayList<>();
			for (String line : Files.readAllLines(cp)) {
				if (!line.trim().isEmpty()) {
					entries.add(caseDir.resolve(line.trim()).toString());
				}
			}
			factory.setAdditionalClasspathList(entries);
		}
		GroovyLSCompilationUnit unit = factory.create(root, tracker);
		JsonObject out = new JsonObject();
		// The workspace root as a URI: open files enter the compilation unit in the iteration
		// order of a HashMap keyed by their URIs, which depends on it.
		out.addProperty("root", root.toUri().toString());
		String crash = null;
		try {
			unit.compile(Phases.CANONICALIZATION);
		} catch (CompilationFailedException e) {
			// ignored, as GroovyServices.compile() does
		} catch (Throwable e) {
			crash = e.getClass().getSimpleName() + ": " + e.getMessage();
		}
		out.addProperty("crash", crash);
		out.add("errors", errors(unit, root));

		ASTNodeVisitor visitor = new ASTNodeVisitor();
		visitor.visitCompilationUnit(unit);
		JsonArray files = new JsonArray();
		unit.iterator().forEachRemaining(source -> files.add(file(source, visitor, root)));
		out.add("files", files);
		return out;
	}

	static String rel(Path root, URI uri) {
		return root.relativize(Paths.get(uri)).toString();
	}

	static JsonArray errors(GroovyLSCompilationUnit unit, Path root) {
		JsonArray out = new JsonArray();
		List<? extends Message> list = unit.getErrorCollector().getErrors();
		if (list == null) {
			return out;
		}
		for (Message m : list) {
			JsonObject e = new JsonObject();
			if (m instanceof SyntaxErrorMessage) {
				SyntaxException c = ((SyntaxErrorMessage) m).getCause();
				e.addProperty("kind", "syntax");
				e.addProperty("source", c.getSourceLocator());
				e.addProperty("line", c.getStartLine());
				e.addProperty("column", c.getStartColumn());
				e.addProperty("lastLine", c.getEndLine());
				e.addProperty("lastColumn", c.getEndColumn());
				e.addProperty("fatal", c.isFatal());
				e.addProperty("message", c.getMessage());
			} else if (m instanceof ExceptionMessage) {
				e.addProperty("kind", "exception");
				e.addProperty("message", String.valueOf(((ExceptionMessage) m).getCause()));
			} else if (m instanceof SimpleMessage) {
				e.addProperty("kind", "simple");
				e.addProperty("message", ((SimpleMessage) m).getMessage());
			} else {
				e.addProperty("kind", m.getClass().getSimpleName());
			}
			out.add(e);
		}
		return out;
	}

	static JsonObject file(SourceUnit source, ASTNodeVisitor visitor, Path root) {
		URI uri = source.getSource().getURI();
		JsonObject f = new JsonObject();
		f.addProperty("file", rel(root, uri));
		List<ASTNode> nodes = visitor.getNodes(uri);
		Map<ASTNode, Integer> index = new IdentityHashMap<>();
		JsonArray array = new JsonArray();
		if (nodes != null) {
			for (int i = 0; i < nodes.size(); i++) {
				index.put(nodes.get(i), i);
			}
			for (ASTNode node : nodes) {
				array.add(node(node, visitor, index, root));
			}
		}
		f.add("nodes", array);
		return f;
	}

	static JsonObject node(ASTNode node, ASTNodeVisitor visitor, Map<ASTNode, Integer> index, Path root) {
		JsonObject n = new JsonObject();
		n.addProperty("kind", node.getClass().getSimpleName());
		n.addProperty("line", node.getLineNumber());
		n.addProperty("column", node.getColumnNumber());
		n.addProperty("lastLine", node.getLastLineNumber());
		n.addProperty("lastColumn", node.getLastColumnNumber());
		ASTNode parent = visitor.getParent(node);
		if (parent == null) {
			n.addProperty("parent", -1);
		} else if (index.containsKey(parent)) {
			n.addProperty("parent", index.get(parent));
		} else {
			n.addProperty("parent", "synthetic " + parent.getClass().getSimpleName());
		}
		String name = name(node);
		if (name != null) {
			n.addProperty("name", name);
		}
		facts(node, n);
		return n;
	}

	/** The resolution facts the providers read (research/groovy-resolution.md section 3.2). */
	static void facts(ASTNode node, JsonObject n) {
		if (node instanceof Expression) {
			n.addProperty("type", typeName(((Expression) node).getType()));
		}
		if (node instanceof VariableExpression) {
			VariableExpression v = (VariableExpression) node;
			n.addProperty("originType", typeName(v.getOriginType()));
			n.addProperty("dynamic", v.isDynamicTyped());
			n.addProperty("accessed", describe(v.getAccessedVariable()));
		}
		if (node instanceof ClassNode) {
			ClassNode c = (ClassNode) node;
			n.addProperty("resolved", c.redirect().getName());
			n.addProperty("isResolved", c.isResolved());
			n.addProperty("modifiers", c.getModifiers());
			n.addProperty("super", c.getSuperClass() == null ? null : c.getSuperClass().getName());
			n.addProperty("interfaces", names(c.getInterfaces()));
		}
		if (node instanceof MethodNode) {
			MethodNode m = (MethodNode) node;
			n.addProperty("returnType", typeName(m.getReturnType()));
			n.addProperty("modifiers", m.getModifiers());
			n.addProperty("syntheticPublic", m.isSyntheticPublic());
			n.addProperty("scope", scope(m.getVariableScope()));
		}
		if (node instanceof FieldNode) {
			FieldNode f = (FieldNode) node;
			n.addProperty("fieldType", typeName(f.getType()));
			n.addProperty("originType", typeName(f.getOriginType()));
			n.addProperty("modifiers", f.getModifiers());
		}
		if (node instanceof PropertyNode) {
			PropertyNode p = (PropertyNode) node;
			n.addProperty("fieldType", typeName(p.getType()));
			n.addProperty("originType", typeName(p.getOriginType()));
			n.addProperty("modifiers", p.getModifiers());
		}
		if (node instanceof Parameter) {
			Parameter p = (Parameter) node;
			n.addProperty("paramType", typeName(p.getType()));
			n.addProperty("originType", typeName(p.getOriginType()));
			n.addProperty("dynamic", p.isDynamicTyped());
		}
		if (node instanceof ImportNode) {
			ImportNode i = (ImportNode) node;
			n.addProperty("importType", i.getType() == null ? null : i.getType().getName());
			n.addProperty("className", i.getClassName());
		}
		if (node instanceof BlockStatement) {
			n.addProperty("scope", scope(((BlockStatement) node).getVariableScope()));
		}
		if (node instanceof AnnotatedNode && ((AnnotatedNode) node).getGroovydoc() != null
				&& ((AnnotatedNode) node).getGroovydoc().isPresent()) {
			n.addProperty("doc", ((AnnotatedNode) node).getGroovydoc().getContent());
		}
	}

	static String typeName(ClassNode c) {
		return c == null ? null : c.getName();
	}

	static String names(ClassNode[] list) {
		if (list == null) {
			return null;
		}
		StringBuilder b = new StringBuilder();
		for (ClassNode c : list) {
			if (b.length() > 0) {
				b.append(",");
			}
			b.append(c.getName());
		}
		return b.toString();
	}

	static String scope(VariableScope s) {
		if (s == null) {
			return null;
		}
		return String.join(",", s.getDeclaredVariables().keySet());
	}

	/** The variable a VariableExpression refers to: its kind, name and declaring position. */
	static String describe(Variable v) {
		if (v == null) {
			return null;
		}
		String kind = v instanceof DynamicVariable ? "dynamic" : v.getClass().getSimpleName();
		String where = "";
		if (v instanceof ASTNode && ((ASTNode) v).getLineNumber() != -1) {
			ASTNode a = (ASTNode) v;
			where = "@" + a.getLineNumber() + ":" + a.getColumnNumber();
		}
		return kind + " " + v.getName() + where;
	}

	static String name(ASTNode node) {
		if (node instanceof ClassNode) {
			return ((ClassNode) node).getName();
		}
		if (node instanceof MethodNode) {
			return ((MethodNode) node).getName();
		}
		if (node instanceof FieldNode) {
			return ((FieldNode) node).getName();
		}
		if (node instanceof PropertyNode) {
			return ((PropertyNode) node).getName();
		}
		if (node instanceof Parameter) {
			return ((Parameter) node).getName();
		}
		if (node instanceof ImportNode) {
			return ((ImportNode) node).getText();
		}
		if (node instanceof ConstantExpression) {
			Object v = ((ConstantExpression) node).getValue();
			return v == null ? "null" : v.getClass().getSimpleName() + ":" + v;
		}
		if (node instanceof Variable) {
			return ((Variable) node).getName();
		}
		if (node instanceof MethodCallExpression) {
			return ((MethodCallExpression) node).getMethodAsString();
		}
		if (node instanceof StaticMethodCallExpression) {
			return ((StaticMethodCallExpression) node).getMethod();
		}
		if (node instanceof PropertyExpression) {
			return ((PropertyExpression) node).getPropertyAsString();
		}
		if (node instanceof ConstructorCallExpression) {
			return ((ConstructorCallExpression) node).getType().getName();
		}
		if (node instanceof ClassExpression || node instanceof CastExpression) {
			return ((Expression) node).getType().getName();
		}
		if (node instanceof BinaryExpression) {
			return ((BinaryExpression) node).getOperation().getText();
		}
		return null;
	}
}
