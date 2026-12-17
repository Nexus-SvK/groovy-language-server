import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.BitSet;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;

import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;

import groovyjarjarantlr4.v4.runtime.atn.*;
import groovyjarjarantlr4.v4.runtime.misc.IntervalSet;

/**
 * Milestone 5b oracle (ADR-018): dumps Groovy 4.0.26's lexer and parser ATNs as the bundled
 * ANTLR fork deserialized them (`GroovyLexer._ATN`, `GroovyParser._ATN`, default options, so
 * optimized): every state with its flags, its transitions and optimized transitions (with an
 * identity number per transition object, since some are shared), rules, modes, decisions and
 * lexer actions. The Rust deserializer must print the same.
 *
 * Usage: java -cp groovy-language-server-all.jar:. AtnStructure <out.json>
 */
public class AtnStructure {
	public static void main(String[] args) throws Exception {
		JsonObject out = new JsonObject();
		out.add("lexer", dump((ATN) Class.forName("org.apache.groovy.parser.antlr4.GroovyLexer").getField("_ATN").get(null)));
		out.add("parser", dump((ATN) Class.forName("org.apache.groovy.parser.antlr4.GroovyParser").getField("_ATN").get(null)));
		Files.write(Paths.get(args[0]), new GsonBuilder().create().toJson(out).getBytes());
	}

	static Object field(Object o, String name) throws Exception {
		Class<?> c = o.getClass();
		while (c != null) {
			try {
				Field f = c.getDeclaredField(name);
				f.setAccessible(true);
				return f.get(o);
			} catch (NoSuchFieldException e) {
				c = c.getSuperclass();
			}
		}
		throw new NoSuchFieldException(name);
	}

	static int num(ATNState s) {
		return s == null ? -1 : s.stateNumber;
	}

	static JsonObject dump(ATN atn) throws Exception {
		Map<Transition, Integer> ids = new IdentityHashMap<>();
		JsonObject o = new JsonObject();
		o.addProperty("grammarType", atn.grammarType.ordinal());
		o.addProperty("maxTokenType", atn.maxTokenType);
		o.addProperty("hasUnicodeSMP", atn.hasUnicodeSMPTransitions());
		JsonArray states = new JsonArray();
		for (ATNState s : atn.states) {
			if (s == null) {
				states.add((JsonObject) null);
				continue;
			}
			JsonObject j = new JsonObject();
			j.addProperty("n", s.stateNumber);
			j.addProperty("type", s.getStateType());
			j.addProperty("rule", s.ruleIndex);
			j.addProperty("eps", s.onlyHasEpsilonTransitions());
			if (s instanceof DecisionState) {
				DecisionState d = (DecisionState) s;
				j.addProperty("decision", d.decision);
				j.addProperty("nonGreedy", d.nonGreedy);
				j.addProperty("sll", d.sll);
			}
			if (s instanceof BlockStartState) {
				j.addProperty("end", num(((BlockStartState) s).endState));
			}
			if (s instanceof BlockEndState) {
				j.addProperty("start", num(((BlockEndState) s).startState));
			}
			if (s instanceof LoopEndState) {
				j.addProperty("loopBack", num(((LoopEndState) s).loopBackState));
			}
			if (s instanceof PlusBlockStartState) {
				j.addProperty("loopBack", num(((PlusBlockStartState) s).loopBackState));
			}
			if (s instanceof StarLoopEntryState) {
				StarLoopEntryState e = (StarLoopEntryState) s;
				j.addProperty("loopBack", num(e.loopBackState));
				j.addProperty("precedenceDecision", e.precedenceRuleDecision);
				if (e.precedenceLoopbackStates != null) {
					JsonArray bits = new JsonArray();
					BitSet b = e.precedenceLoopbackStates;
					for (int i = b.nextSetBit(0); i >= 0; i = b.nextSetBit(i + 1)) {
						bits.add(i);
					}
					j.add("precedenceLoopbacks", bits);
				}
			}
			if (s instanceof RuleStartState) {
				RuleStartState r = (RuleStartState) s;
				j.addProperty("stop", num(r.stopState));
				j.addProperty("precedenceRule", r.isPrecedenceRule);
				j.addProperty("leftFactored", r.leftFactored);
			}
			@SuppressWarnings("unchecked")
			List<Transition> ts = (List<Transition>) field(s, "transitions");
			@SuppressWarnings("unchecked")
			List<Transition> opt = (List<Transition>) field(s, "optimizedTransitions");
			j.add("t", transitions(ts, ids));
			j.add("opt", opt == ts ? null : transitions(opt, ids));
			states.add(j);
		}
		o.add("states", states);
		JsonArray rules = new JsonArray();
		for (int i = 0; i < atn.ruleToStartState.length; i++) {
			JsonObject r = new JsonObject();
			r.addProperty("start", num(atn.ruleToStartState[i]));
			r.addProperty("stop", num(atn.ruleToStopState[i]));
			if (atn.ruleToTokenType != null) {
				r.addProperty("tokenType", atn.ruleToTokenType[i]);
			}
			rules.add(r);
		}
		o.add("rules", rules);
		JsonArray modes = new JsonArray();
		for (TokensStartState m : atn.modeToStartState) {
			modes.add(num(m));
		}
		o.add("modes", modes);
		JsonArray decisions = new JsonArray();
		for (DecisionState d : atn.decisionToState) {
			decisions.add(num(d));
		}
		o.add("decisions", decisions);
		JsonArray actions = new JsonArray();
		if (atn.lexerActions != null) {
			for (LexerAction a : atn.lexerActions) {
				String text = a instanceof LexerCustomAction
					? "custom(" + ((LexerCustomAction) a).getRuleIndex() + "," + ((LexerCustomAction) a).getActionIndex() + ")"
					: a.toString();
				actions.add(a.getActionType().ordinal() + ":" + text);
			}
		}
		o.add("lexerActions", actions);
		return o;
	}

	static JsonArray transitions(List<Transition> ts, Map<Transition, Integer> ids) {
		JsonArray a = new JsonArray();
		for (Transition t : ts) {
			Integer id = ids.get(t);
			if (id == null) {
				id = ids.size();
				ids.put(t, id);
			}
			a.add(id + "|" + describe(t));
		}
		return a;
	}

	static String set(IntervalSet s) {
		return s.toString();
	}

	static String describe(Transition t) {
		String base = t.getSerializationType() + ">" + t.target.stateNumber;
		switch (t.getSerializationType()) {
		case Transition.EPSILON:
			return base + ":" + ((EpsilonTransition) t).outermostPrecedenceReturn();
		case Transition.RANGE:
			return base + ":" + ((RangeTransition) t).from + "," + ((RangeTransition) t).to;
		case Transition.RULE: {
			RuleTransition r = (RuleTransition) t;
			return base + ":" + r.ruleIndex + "," + r.precedence + "," + r.followState.stateNumber + "," + r.tailCall + "," + r.optimizedTailCall;
		}
		case Transition.PREDICATE: {
			PredicateTransition p = (PredicateTransition) t;
			return base + ":" + p.ruleIndex + "," + p.predIndex + "," + p.isCtxDependent;
		}
		case Transition.ATOM:
			return base + ":" + ((AtomTransition) t).label;
		case Transition.ACTION: {
			ActionTransition p = (ActionTransition) t;
			return base + ":" + p.ruleIndex + "," + p.actionIndex + "," + p.isCtxDependent;
		}
		case Transition.SET:
		case Transition.NOT_SET:
			return base + ":" + set(t.label());
		case Transition.PRECEDENCE:
			return base + ":" + ((PrecedencePredicateTransition) t).precedence;
		default:
			return base;
		}
	}
}
