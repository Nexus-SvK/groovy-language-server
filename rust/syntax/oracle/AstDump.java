import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;

import org.codehaus.groovy.ast.ASTNode;
import org.codehaus.groovy.ast.ClassNode;
import org.codehaus.groovy.ast.FieldNode;
import org.codehaus.groovy.ast.ImportNode;
import org.codehaus.groovy.ast.MethodNode;
import org.codehaus.groovy.ast.Parameter;
import org.codehaus.groovy.ast.PropertyNode;
import org.codehaus.groovy.ast.Variable;
import org.codehaus.groovy.ast.expr.BinaryExpression;
import org.codehaus.groovy.ast.expr.CastExpression;
import org.codehaus.groovy.ast.expr.ClassExpression;
import org.codehaus.groovy.ast.expr.ConstantExpression;
import org.codehaus.groovy.ast.expr.ConstructorCallExpression;
import org.codehaus.groovy.ast.expr.MethodCallExpression;
import org.codehaus.groovy.ast.expr.PropertyExpression;
import org.codehaus.groovy.ast.expr.StaticMethodCallExpression;
import org.codehaus.groovy.ast.expr.Expression;
import org.codehaus.groovy.control.CompilationFailedException;
import org.codehaus.groovy.control.CompilationUnit;
import org.codehaus.groovy.control.CompilerConfiguration;
import org.codehaus.groovy.control.Phases;
import org.codehaus.groovy.control.SourceUnit;
import org.codehaus.groovy.control.messages.Message;
import org.codehaus.groovy.control.messages.SyntaxErrorMessage;
import org.codehaus.groovy.syntax.SyntaxException;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;

import net.prominic.groovyls.compiler.ast.ASTNodeVisitor;
import net.prominic.groovyls.compiler.control.io.StringReaderSourceWithURI;

/**
 * Parser oracle for unit 2 (ADR-009): parses each Groovy file alone with the Groovy 4.0.26
 * compiler to the end of CONVERSION (syntax only, no resolution), indexes it with the server's own
 * ASTNodeVisitor, and prints one JSON object per file: the first syntax error, or every indexed node
 * with its kind, Groovy's raw 1-based positions, its parent and its name.
 *
 * Usage: java -cp groovy-language-server-all.jar:. AstDump <file.groovy>...
 */
public class AstDump {
	public static void main(String[] args) throws Exception {
		Gson gson = new GsonBuilder().disableHtmlEscaping().serializeNulls().create();
		for (String arg : args) {
			System.out.println(gson.toJson(dump(Paths.get(arg))));
		}
	}

	static JsonObject dump(Path path) throws Exception {
		String text = new String(Files.readAllBytes(path), StandardCharsets.UTF_8);
		URI uri = URI.create("file:///corpus/" + path.getFileName());
		CompilerConfiguration config = new CompilerConfiguration();
		CompilationUnit unit = new CompilationUnit(config);
		SourceUnit source = new SourceUnit(uri.toString(), new StringReaderSourceWithURI(text, uri, config), config,
				unit.getClassLoader(), unit.getErrorCollector());
		unit.addSource(source);
		JsonObject out = new JsonObject();
		out.addProperty("file", path.getFileName().toString());
		try {
			unit.compile(Phases.CONVERSION);
		} catch (CompilationFailedException e) {
			// reported below from the error collector, as the server does
		}
		JsonObject error = null;
		List<? extends Message> errors = unit.getErrorCollector().getErrors();
		if (errors != null) {
			for (Message m : errors) {
				if (m instanceof SyntaxErrorMessage) {
					SyntaxException cause = ((SyntaxErrorMessage) m).getCause();
					error = new JsonObject();
					error.addProperty("line", cause.getStartLine());
					error.addProperty("column", cause.getStartColumn());
					error.addProperty("lastLine", cause.getEndLine());
					error.addProperty("lastColumn", cause.getEndColumn());
					error.addProperty("fatal", cause.isFatal());
					error.addProperty("message", cause.getOriginalMessage());
					break;
				}
			}
		}
		out.add("error", error);
		// Every syntax error, duplicates included (the diagnostics publish each one).
		JsonArray all = new JsonArray();
		if (errors != null) {
			for (Message m : errors) {
				if (m instanceof SyntaxErrorMessage) {
					SyntaxException c = ((SyntaxErrorMessage) m).getCause();
					JsonObject e = new JsonObject();
					e.addProperty("line", c.getStartLine());
					e.addProperty("column", c.getStartColumn());
					e.addProperty("lastLine", c.getEndLine());
					e.addProperty("lastColumn", c.getEndColumn());
					e.addProperty("fatal", c.isFatal());
					e.addProperty("message", c.getMessage());
					all.add(e);
				}
			}
		}
		out.add("errors", all);

		ASTNodeVisitor visitor = new ASTNodeVisitor();
		visitor.visitCompilationUnit(unit);
		List<ASTNode> nodes = visitor.getNodes(uri);
		Map<ASTNode, Integer> index = new IdentityHashMap<>();
		JsonArray array = new JsonArray();
		if (nodes != null) {
			for (int i = 0; i < nodes.size(); i++) {
				index.put(nodes.get(i), i);
			}
			for (ASTNode node : nodes) {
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
					// a synthetic node the visitor does not index, e.g. a property's backing field
					n.addProperty("parent", "synthetic " + parent.getClass().getSimpleName());
				}
				String name = name(node);
				if (name != null) {
					n.addProperty("name", name);
				}
				array.add(n);
			}
		}
		out.add("nodes", array);
		return out;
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
			ImportNode i = (ImportNode) node;
			return i.getText();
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
