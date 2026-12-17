import java.lang.reflect.Field;
import java.nio.file.*;
import java.util.*;
import com.google.gson.*;
public class AtnDump {
  public static void main(String[] a) throws Exception {
    JsonObject out = new JsonObject();
    for (String cls : new String[]{"org.apache.groovy.parser.antlr4.GroovyLexer", "org.apache.groovy.parser.antlr4.GroovyParser"}) {
      Class<?> c = Class.forName(cls);
      JsonObject o = new JsonObject();
      Field f = c.getField("_serializedATN"); Object v = f.get(null);
      JsonArray atn = new JsonArray();
      if (v instanceof String) { for (char ch : ((String) v).toCharArray()) atn.add((int) ch); }
      else if (v instanceof int[]) { for (int x : (int[]) v) atn.add(x); }
      o.add("atn", atn);
      o.addProperty("atnKind", v.getClass().getSimpleName());
      for (String n : new String[]{"ruleNames", "modeNames", "channelNames"}) {
        try { Field g = c.getField(n); o.add(n, new Gson().toJsonTree(g.get(null))); } catch (NoSuchFieldException e) {}
      }
      Object vocab = c.getField("VOCABULARY").get(null);
      int max = (int) vocab.getClass().getMethod("getMaxTokenType").invoke(vocab);
      JsonArray lit = new JsonArray(), sym = new JsonArray();
      for (int i = 0; i <= max; i++) {
        lit.add(String.valueOf(vocab.getClass().getMethod("getLiteralName", int.class).invoke(vocab, i)));
        sym.add(String.valueOf(vocab.getClass().getMethod("getSymbolicName", int.class).invoke(vocab, i)));
      }
      o.add("literalNames", lit); o.add("symbolicNames", sym);
      out.add(c.getSimpleName(), o);
    }
    Class<?> rt = null;

    Files.write(Paths.get(a[0]), new GsonBuilder().create().toJson(out).getBytes());
  }
}
