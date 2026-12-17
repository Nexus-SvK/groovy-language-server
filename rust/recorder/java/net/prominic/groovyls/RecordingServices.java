package net.prominic.groovyls;

import java.io.IOException;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.nio.file.StandardOpenOption;
import java.util.HashMap;
import java.util.List;
import java.util.concurrent.CompletableFuture;

import org.eclipse.lsp4j.CompletionItem;
import org.eclipse.lsp4j.CompletionList;
import org.eclipse.lsp4j.CompletionParams;
import org.eclipse.lsp4j.DefinitionParams;
import org.eclipse.lsp4j.DidOpenTextDocumentParams;
import org.eclipse.lsp4j.Location;
import org.eclipse.lsp4j.LocationLink;
import org.eclipse.lsp4j.SignatureHelp;
import org.eclipse.lsp4j.SignatureHelpParams;
import org.eclipse.lsp4j.TypeDefinitionParams;
import org.eclipse.lsp4j.jsonrpc.json.MessageJsonHandler;
import org.eclipse.lsp4j.jsonrpc.messages.Either;

import com.google.gson.Gson;
import com.google.gson.JsonObject;

import net.prominic.groovyls.config.ICompilationUnitFactory;

/**
 * Test-only stand-in for GroovyServices that writes every call a JUnit test makes as an LSP
 * client message, one session file per test, so the Rust rework can replay the same session
 * against any server over stdio. Lives outside src/ and is compiled only by rust/recorder/capture.sh.
 */
public class RecordingServices extends GroovyServices {
	private static final Gson GSON = new MessageJsonHandler(new HashMap<>()).getGson();
	private final Path outDir = Paths.get(System.getProperty("groovyls.recordDir"));
	private String rootUri;
	private Path sessionFile;

	public RecordingServices(ICompilationUnitFactory factory) {
		super(factory);
	}

	@Override
	public void setWorkspaceRoot(Path workspaceRoot) {
		rootUri = workspaceRoot.toUri().toString();
		super.setWorkspaceRoot(workspaceRoot);
	}

	private void write(String method, Object params) {
		if (sessionFile == null) {
			sessionFile = outDir.resolve(testName() + ".client.jsonl");
		}
		JsonObject message = new JsonObject();
		message.addProperty("method", method);
		message.add("params", GSON.toJsonTree(params));
		String line = GSON.toJson(message);
		if (rootUri != null) {
			line = line.replace(rootUri, "{root}/");
		}
		try {
			Files.createDirectories(outDir);
			Files.write(sessionFile, (line + "\n").getBytes(StandardCharsets.UTF_8), StandardOpenOption.CREATE,
					StandardOpenOption.APPEND);
		} catch (IOException e) {
			throw new UncheckedIOException(e);
		}
	}

	private static String testName() {
		for (StackTraceElement frame : Thread.currentThread().getStackTrace()) {
			String cls = frame.getClassName();
			if (cls.endsWith("Tests")) {
				return cls.substring(cls.lastIndexOf('.') + 1) + "." + frame.getMethodName();
			}
		}
		throw new IllegalStateException("no test frame on the stack");
	}

	@Override
	public void didOpen(DidOpenTextDocumentParams params) {
		write("textDocument/didOpen", params);
		super.didOpen(params);
	}

	@Override
	public CompletableFuture<Either<List<CompletionItem>, CompletionList>> completion(CompletionParams params) {
		write("textDocument/completion", params);
		return super.completion(params);
	}

	@Override
	public CompletableFuture<Either<List<? extends Location>, List<? extends LocationLink>>> definition(
			DefinitionParams params) {
		write("textDocument/definition", params);
		return super.definition(params);
	}

	@Override
	public CompletableFuture<Either<List<? extends Location>, List<? extends LocationLink>>> typeDefinition(
			TypeDefinitionParams params) {
		write("textDocument/typeDefinition", params);
		return super.typeDefinition(params);
	}

	@Override
	public CompletableFuture<SignatureHelp> signatureHelp(SignatureHelpParams params) {
		write("textDocument/signatureHelp", params);
		return super.signatureHelp(params);
	}
}
