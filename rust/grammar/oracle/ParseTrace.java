import java.io.BufferedReader;
import java.io.StringReader;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;

import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;

import groovyjarjarantlr4.v4.runtime.ANTLRErrorListener;
import groovyjarjarantlr4.v4.runtime.CharStream;
import groovyjarjarantlr4.v4.runtime.CharStreams;
import groovyjarjarantlr4.v4.runtime.CommonTokenStream;
import groovyjarjarantlr4.v4.runtime.FailedPredicateException;
import groovyjarjarantlr4.v4.runtime.NoViableAltException;
import groovyjarjarantlr4.v4.runtime.Parser;
import groovyjarjarantlr4.v4.runtime.ParserRuleContext;
import groovyjarjarantlr4.v4.runtime.RecognitionException;
import groovyjarjarantlr4.v4.runtime.Recognizer;
import groovyjarjarantlr4.v4.runtime.Token;
import groovyjarjarantlr4.v4.runtime.TokenStream;
import groovyjarjarantlr4.v4.runtime.atn.ATN;
import groovyjarjarantlr4.v4.runtime.atn.ParserATNSimulator;
import groovyjarjarantlr4.v4.runtime.atn.PredictionMode;
import groovyjarjarantlr4.v4.runtime.misc.ParseCancellationException;
import groovyjarjarantlr4.v4.runtime.tree.ParseTree;
import groovyjarjarantlr4.v4.runtime.tree.TerminalNode;

import org.apache.groovy.parser.antlr4.GroovyLangLexer;
import org.apache.groovy.parser.antlr4.GroovyLangParser;
import org.apache.groovy.parser.antlr4.GroovyParser;
import org.apache.groovy.parser.antlr4.GroovySyntaxError;
import org.apache.groovy.parser.antlr4.internal.DescriptiveErrorStrategy;

/**
 * Milestone 5d oracle (ADR-018): runs Groovy 4.0.26's parser the way `AstBuilder.buildCST`
 * does (SLL with no listeners, then on failure LL with Groovy's listener) and records, for each
 * phase, every `adaptivePredict` call the generated parser makes (decision, token index,
 * predicted alternative or the error), how the phase ended, the errors the listeners got, and
 * the parse tree of a successful parse (context class names and token indexes).
 *
 * With `fresh`, the shared DFA cache is cleared before each file.
 *
 * Usage: java -cp groovy-language-server-all.jar:. ParseTrace <out.json> <fresh|shared> <base dir> <file>...
 */
public class ParseTrace {
	static class Tracing extends ParserATNSimulator {
		JsonArray trace;

		Tracing(Parser parser, ATN atn) {
			super(parser, atn);
		}

		@Override
		public int adaptivePredict(TokenStream input, int decision, ParserRuleContext outerContext) {
			int index = input.index();
			try {
				int alt = super.adaptivePredict(input, decision, outerContext);
				trace.add(decision + ":" + index + ":" + alt);
				return alt;
			} catch (NoViableAltException e) {
				trace.add(decision + ":" + index + ":E" + e.getStartToken().getTokenIndex() + "-" + e.getOffendingToken().getTokenIndex());
				throw e;
			} catch (RuntimeException | Error e) {
				trace.add(decision + ":" + index + ":X");
				throw e;
			}
		}
	}

	public static void main(String[] args) throws Exception {
		boolean fresh = "fresh".equals(args[1]);
		Path base = Paths.get(args[2]);
		JsonObject out = new JsonObject();
		for (int i = 3; i < args.length; i++) {
			String text = new String(Files.readAllBytes(base.resolve(args[i])), StandardCharsets.UTF_8);
			if (fresh) {
				GroovyLangParser._ATN.clearDFA();
				GroovyLangLexer._ATN.clearDFA();
			}
			out.add(args[i], parse(text));
		}
		Files.write(Paths.get(args[0]), new GsonBuilder().serializeNulls().create().toJson(out).getBytes(StandardCharsets.UTF_8));
	}

	@SuppressWarnings({"rawtypes", "unchecked"})
	static ANTLRErrorListener listener(JsonArray errors, String source) {
		return new ANTLRErrorListener() {
			@Override
			public void syntaxError(Recognizer recognizer, Object offendingSymbol, int line, int charPositionInLine, String msg, RecognitionException e) {
				JsonArray err = new JsonArray();
				err.add(source);
				err.add(line);
				err.add(charPositionInLine + 1);
				err.add(msg);
				errors.add(err);
			}
		};
	}

	@SuppressWarnings("unchecked")
	static JsonObject parse(String text) throws Exception {
		CharStream chars = CharStreams.fromReader(new BufferedReader(new StringReader(text)), "x.groovy");
		GroovyLangLexer lexer = new GroovyLangLexer(chars);
		CommonTokenStream tokens = new CommonTokenStream(lexer);
		GroovyLangParser parser = new GroovyLangParser(tokens);
		parser.setErrorHandler(new DescriptiveErrorStrategy(chars));
		Tracing sim = new Tracing(parser, parser.getATN());
		parser.setInterpreter(sim);

		JsonObject result = new JsonObject();
		JsonArray phases = new JsonArray();
		JsonArray errors = new JsonArray();
		result.add("phases", phases);
		result.add("errors", errors);

		// SLL: no listeners
		JsonObject sll = new JsonObject();
		sll.addProperty("mode", "SLL");
		sim.trace = new JsonArray();
		sll.add("trace", sim.trace);
		phases.add(sll);
		sim.setPredictionMode(PredictionMode.SLL);
		lexer.removeErrorListeners();
		parser.removeErrorListeners();
		ParserRuleContext tree = null;
		try {
			tree = parser.compilationUnit();
			sll.addProperty("outcome", "ok");
		} catch (Throwable t) {
			sll.add("outcome", describe(t));
			if (t instanceof GroovySyntaxError && GroovySyntaxError.LEXER == ((GroovySyntaxError) t).getSource()) {
				result.addProperty("tokens", tokens.size());
				return result;
			}
			tokens.seek(0);
			JsonObject ll = new JsonObject();
			ll.addProperty("mode", "LL");
			sim.trace = new JsonArray();
			ll.add("trace", sim.trace);
			phases.add(ll);
			sim.setPredictionMode(PredictionMode.LL);
			lexer.removeErrorListeners();
			lexer.addErrorListener(listener(errors, "lexer"));
			parser.removeErrorListeners();
			parser.addErrorListener(listener(errors, "parser"));
			try {
				tree = parser.compilationUnit();
				ll.addProperty("outcome", "ok");
			} catch (Throwable t2) {
				ll.add("outcome", describe(t2));
			}
		}
		result.addProperty("tokens", tokens.size());
		if (tree != null) {
			StringBuilder sb = new StringBuilder();
			dump(tree, sb);
			result.addProperty("tree", sb.toString());
		}
		return result;
	}

	static JsonObject describe(Throwable t) {
		JsonObject o = new JsonObject();
		Throwable e = t instanceof ParseCancellationException && t.getCause() != null ? t.getCause() : t;
		o.addProperty("kind", e.getClass().getSimpleName());
		o.addProperty("cancelled", t instanceof ParseCancellationException);
		o.addProperty("message", e.getMessage());
		if (e instanceof RecognitionException) {
			RecognitionException r = (RecognitionException) e;
			Token off = r.getOffendingToken();
			o.addProperty("offending", off == null ? -2 : off.getTokenIndex());
			o.addProperty("state", r.getOffendingState());
			if (r.getContext() != null) {
				o.addProperty("rule", r.getContext().getRuleIndex());
			}
			if (e instanceof NoViableAltException) {
				o.addProperty("start", ((NoViableAltException) e).getStartToken().getTokenIndex());
			}
			if (e instanceof FailedPredicateException) {
				o.addProperty("predicate", ((FailedPredicateException) e).getPredicate());
			}
		}
		if (e instanceof GroovySyntaxError) {
			o.addProperty("line", ((GroovySyntaxError) e).getLine());
			o.addProperty("column", ((GroovySyntaxError) e).getColumn());
			o.addProperty("source", ((GroovySyntaxError) e).getSource());
		}
		return o;
	}

	static void dump(ParseTree node, StringBuilder sb) {
		if (node instanceof TerminalNode) {
			sb.append(((TerminalNode) node).getSymbol().getTokenIndex());
			return;
		}
		ParserRuleContext ctx = (ParserRuleContext) node;
		String name = ctx.getClass().getSimpleName();
		if (name.endsWith("Context")) {
			name = name.substring(0, name.length() - "Context".length());
		}
		sb.append('(').append(name);
		Integer t = intField(ctx, "t");
		if (t != null) {
			sb.append(" t=").append(t);
		}
		for (int i = 0; i < ctx.getChildCount(); i++) {
			sb.append(' ');
			dump(ctx.getChild(i), sb);
		}
		sb.append(')');
	}

	static Integer intField(Object o, String name) {
		try {
			Field f = o.getClass().getField(name);
			if (f.getType() == int.class) {
				return f.getInt(o);
			}
		} catch (ReflectiveOperationException e) {
			// no such field
		}
		return null;
	}
}
