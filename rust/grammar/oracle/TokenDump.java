import java.io.BufferedReader;
import java.io.StringReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;

import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;

import groovyjarjarantlr4.v4.runtime.ANTLRErrorListener;
import groovyjarjarantlr4.v4.runtime.CharStreams;
import groovyjarjarantlr4.v4.runtime.RecognitionException;
import groovyjarjarantlr4.v4.runtime.Recognizer;
import groovyjarjarantlr4.v4.runtime.Token;

import org.apache.groovy.parser.antlr4.GroovyLangLexer;
import org.apache.groovy.parser.antlr4.GroovySyntaxError;

/**
 * Milestone 5c oracle (ADR-018): the token stream Groovy 4.0.26's lexer (`GroovyLangLexer`, as
 * `AstBuilder` creates it) gives for each file, with the errors its listener reports (attached
 * as in LL mode) and the exception that stops it, if any.
 *
 * Usage: java -cp groovy-language-server-all.jar:. TokenDump <out.json> <base dir> <file>...
 */
public class TokenDump {
	public static void main(String[] args) throws Exception {
		Path base = Paths.get(args[1]);
		JsonObject out = new JsonObject();
		for (int i = 2; i < args.length; i++) {
			String text = new String(Files.readAllBytes(base.resolve(args[i])), StandardCharsets.UTF_8);
			out.add(args[i], lex(text));
		}
		Files.write(Paths.get(args[0]), new GsonBuilder().serializeNulls().create().toJson(out).getBytes(StandardCharsets.UTF_8));
	}

	/** As `AstBuilder.createANTLRErrorListener` (a raw listener): line and column + 1, message. */
	@SuppressWarnings({"rawtypes", "unchecked"})
	static ANTLRErrorListener listener(JsonArray errors) {
		return new ANTLRErrorListener() {
			@Override
			public void syntaxError(Recognizer recognizer, Object offendingSymbol, int line, int charPositionInLine, String msg, RecognitionException e) {
				JsonArray err = new JsonArray();
				err.add(line);
				err.add(charPositionInLine + 1);
				err.add(msg);
				errors.add(err);
			}
		};
	}

	@SuppressWarnings("unchecked")
	static JsonObject lex(String text) throws Exception {
		JsonArray tokens = new JsonArray();
		JsonArray errors = new JsonArray();
		JsonObject result = new JsonObject();
		GroovyLangLexer lexer = new GroovyLangLexer(CharStreams.fromReader(new BufferedReader(new StringReader(text)), "x.groovy"));
		lexer.removeErrorListeners();
		lexer.addErrorListener(listener(errors));
		try {
			while (true) {
				Token t = lexer.nextToken();
				JsonArray j = new JsonArray();
				j.add(t.getType());
				j.add(t.getChannel());
				j.add(t.getStartIndex());
				j.add(t.getStopIndex());
				j.add(t.getLine());
				j.add(t.getCharPositionInLine());
				j.add(t.getText());
				tokens.add(j);
				if (t.getType() == Token.EOF) {
					break;
				}
				if (tokens.size() > 100000) {
					throw new IllegalStateException("too many tokens");
				}
			}
		} catch (Throwable e) {
			JsonObject ex = new JsonObject();
			ex.addProperty("kind", e.getClass().getSimpleName());
			ex.addProperty("message", e.getMessage());
			if (e instanceof GroovySyntaxError) {
				ex.addProperty("line", ((GroovySyntaxError) e).getLine());
				ex.addProperty("column", ((GroovySyntaxError) e).getColumn());
			}
			result.add("exception", ex);
		}
		result.add("tokens", tokens);
		result.add("errors", errors);
		return result;
	}
}
