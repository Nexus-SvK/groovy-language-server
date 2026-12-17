import java.nio.file.Files;
import java.nio.file.Paths;

import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;

/**
 * Milestone 5c (ADR-018): the `java.lang.Character` classes Groovy's lexer predicates use, as
 * code point ranges from the oracle JDK (Temurin 21, ADR-014), so the Rust lexer classifies
 * characters exactly as Java 21 does.
 *
 * Usage: java -cp groovy-language-server-all.jar:. CharTables <out.json>
 */
public class CharTables {
	interface Test {
		boolean test(int cp);
	}

	static JsonArray ranges(Test t) {
		JsonArray a = new JsonArray();
		int start = -1;
		for (int cp = 0; cp <= Character.MAX_CODE_POINT + 1; cp++) {
			boolean in = cp <= Character.MAX_CODE_POINT && t.test(cp);
			if (in && start < 0) {
				start = cp;
			} else if (!in && start >= 0) {
				JsonArray r = new JsonArray();
				r.add(start);
				r.add(cp - 1);
				a.add(r);
				start = -1;
			}
		}
		return a;
	}

	public static void main(String[] args) throws Exception {
		JsonObject o = new JsonObject();
		o.addProperty("javaVersion", System.getProperty("java.version"));
		o.add("javaIdentifierStart", ranges(Character::isJavaIdentifierStart));
		o.add("javaIdentifierPart", ranges(Character::isJavaIdentifierPart));
		o.add("identifierIgnorable", ranges(Character::isIdentifierIgnorable));
		o.add("upperCase", ranges(Character::isUpperCase));
		Files.write(Paths.get(args[0]), new GsonBuilder().create().toJson(o).getBytes());
	}
}
