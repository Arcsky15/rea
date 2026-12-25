//@category REA.Studio
import java.io.BufferedWriter;
import java.io.File;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileOptions;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.decompiler.parallel.DecompileConfigurer;
import ghidra.app.decompiler.parallel.DecompilerCallback;
import ghidra.app.decompiler.parallel.ParallelDecompiler;
import ghidra.app.util.headless.HeadlessScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Data;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.Program;
import ghidra.program.model.mem.MemoryBlock;
import ghidra.program.model.symbol.Reference;
import ghidra.program.model.symbol.SourceType;
import ghidra.util.task.TaskMonitor;

public class ReaStudioExport extends HeadlessScript {
	private static final int MAX_STRING = 2000;
	private static final Pattern LITERAL = Pattern.compile("\"((?:[^\"\\\\\n]|\\\\.)*)\"");
	private static final Pattern ASSIGNED =
		Pattern.compile("\\b(\\w+) = \"((?:[^\"\\\\\n]|\\\\.)*)\"");
	private static final Pattern CONSTANT = Pattern.compile("\\b(?:0x[0-9a-f]{2,16}|[0-9]{2,19})\\b");

	private BufferedWriter out;
	private final Set<String> referencedStrings = new HashSet<>();
	private boolean swift;
	private int decompiled;
	private int failed;

	@Override
	protected void run() throws Exception {
		String[] args = getScriptArgs();
		File dir = new File(args[0]);
		int limit = Integer.parseInt(args[1]);
		int timeout = Integer.parseInt(args[2]);

		for (MemoryBlock block : currentProgram.getMemory().getBlocks()) {
			swift |= block.getName().contains("swift5");
		}
		List<Function> own = new ArrayList<>();
		int external = 0;
		int thunks = 0;
		for (Function f : currentProgram.getFunctionManager().getFunctions(true)) {
			if (f.isExternal()) {
				external++;
			}
			else if (f.isThunk() || inStubs(f)) {
				thunks++;
			}
			else {
				own.add(f);
			}
		}
		own.sort(Comparator.comparingInt(ReaStudioExport::priority)
				.thenComparing(Function::getEntryPoint));
		List<Function> chosen = own.size() > limit ? own.subList(0, limit) : own;
		Set<Address> selected = new LinkedHashSet<>();
		for (Function f : chosen) {
			selected.add(f.getEntryPoint());
		}
		println("REA_STUDIO total=" + chosen.size());

		File file = new File(dir, "functions.jsonl");
		out = Files.newBufferedWriter(file.toPath(), StandardCharsets.UTF_8);
		try {
			decompileAll(chosen, timeout);
			for (Function f : own) {
				if (!selected.contains(f.getEntryPoint())) {
					write(f, null, "melebihi batas jumlah fungsi");
				}
			}
		}
		finally {
			out.close();
		}
		writeDataStrings(dir);
		writeMeta(dir, own.size(), chosen.size(), external, thunks);
	}

	private static int priority(Function f) {
		return f.getSymbol().getSource() == SourceType.DEFAULT ? 1 : 0;
	}

	private boolean inStubs(Function f) {
		MemoryBlock block = currentProgram.getMemory().getBlock(f.getEntryPoint());
		if (block == null) {
			return false;
		}
		String name = block.getName();
		return name.contains("stubs") || name.equals(".plt") || name.equals(".plt.sec");
	}

	private void decompileAll(List<Function> functions, int timeout) throws Exception {
		AtomicInteger done = new AtomicInteger();
		int total = functions.size();
		DecompileConfigurer configurer = (DecompInterface ifc) -> {
			ifc.setOptions(new DecompileOptions());
			ifc.toggleCCode(true);
			ifc.toggleSyntaxTree(false);
			ifc.setSimplificationStyle("decompile");
		};
		DecompilerCallback<Boolean> callback =
			new DecompilerCallback<>(currentProgram, configurer) {
				@Override
				public Boolean process(DecompileResults results, TaskMonitor m) throws Exception {
					Function f = results.getFunction();
					String code = results.decompileCompleted() && results.getDecompiledFunction() != null
							? results.getDecompiledFunction().getC()
							: null;
					String error = code == null ? String.valueOf(results.getErrorMessage()).trim() : null;
					write(f, code, error);
					int n = done.incrementAndGet();
					if (n % 100 == 0 || n == total) {
						println("REA_STUDIO done=" + n);
					}
					return Boolean.TRUE;
				}
			};
		callback.setTimeout(timeout);
		try {
			ParallelDecompiler.decompileFunctions(callback, functions, monitor);
		}
		finally {
			callback.dispose();
		}
	}

	private void write(Function f, String code, String error) throws Exception {
		Set<String> calls = new LinkedHashSet<>();
		Set<String> uses = new LinkedHashSet<>();
		Map<String, String> strings = new LinkedHashMap<>();
		Set<Address> references = new LinkedHashSet<>();
		for (Instruction ins : currentProgram.getListing().getInstructions(f.getBody(), true)) {
			for (Reference ref : ins.getReferencesFrom()) {
				references.add(ref.getToAddress());
				collect(f, ref, calls, uses, strings, ins.getMnemonicString().equals("sub"));
			}
		}
		if (swift && code != null) {
			code = undoBias(code, references);
		}
		TreeMap<Integer, String> decoded = new TreeMap<>();
		Map<String, String> ordered = orderByCode(code == null ? "" : code, strings, decoded);
		synchronized (this) {
			referencedStrings.addAll(ordered.keySet());
		}
		StringBuilder b = new StringBuilder(1024);
		b.append("{\"addr\":").append(q(f.getEntryPoint().toString()));
		b.append(",\"name\":").append(q(f.getName(true)));
		b.append(",\"symbol\":").append(q(rawSymbol(f)));
		b.append(",\"default_name\":").append(f.getSymbol().getSource() == SourceType.DEFAULT);
		b.append(",\"signature\":").append(q(f.getPrototypeString(false, false)));
		b.append(",\"size\":").append(f.getBody().getNumAddresses());
		b.append(",\"calls\":[").append(String.join(",", calls)).append(']');
		b.append(",\"uses\":[").append(String.join(",", uses)).append(']');
		b.append(",\"strings\":[");
		boolean first = true;
		for (Map.Entry<String, String> e : ordered.entrySet()) {
			if (!first) {
				b.append(',');
			}
			first = false;
			b.append("{\"addr\":").append(q(e.getValue())).append(",\"value\":").append(q(e.getKey()))
					.append('}');
		}
		b.append("],\"code\":").append(code == null ? "null" : q(annotate(code, decoded).strip()));
		b.append(",\"error\":").append(error == null ? "null" : q(error)).append('}');
		synchronized (this) {
			out.write(b.toString());
			out.newLine();
			if (code == null) {
				failed++;
			}
			else {
				decompiled++;
			}
		}
	}

	private void collect(Function owner, Reference ref, Set<String> calls, Set<String> uses,
			Map<String, String> strings, boolean subtracts) {
		Address to = ref.getToAddress();
		Function target = currentProgram.getFunctionManager().getFunctionAt(to);
		if (target != null) {
			boolean isStub = target.isThunk();
			Function real = isStub ? target.getThunkedFunction(true) : target;
			if (real.equals(owner)) {
				return;
			}
			String item = "{\"addr\":" + q(real.getEntryPoint().toString()) + ",\"name\":" +
				q(real.getName(true)) + ",\"external\":" + (real.isExternal() || inStubs(real)) + "}";
			if (ref.getReferenceType().isCall() || ref.getReferenceType().isJump()) {
				calls.add(item);
			}
			else {
				uses.add(item);
			}
			return;
		}
		if (!to.isMemoryAddress()) {
			return;
		}
		if (swift && putBiasedSwift(to, strings, subtracts)) {
			return;
		}
		Data data = currentProgram.getListing().getDataContaining(to);
		if (data == null) {
			return;
		}
		if (data.hasStringValue()) {
			putString(strings, data);
			return;
		}
		if (data.isPointer() || data.getNumComponents() > 0) {
			for (Reference next : data.getReferencesFrom()) {
				Data inner = currentProgram.getListing().getDataAt(next.getToAddress());
				if (inner != null && inner.hasStringValue()) {
					putString(strings, inner);
				}
			}
		}
	}

	private Map<String, String> orderByCode(String code, Map<String, String> referenced,
			TreeMap<Integer, String> decoded) {
		TreeMap<Integer, String> found = new TreeMap<>();
		Matcher literal = LITERAL.matcher(code);
		while (literal.find()) {
			String text = unescape(literal.group(1));
			if (!text.isBlank()) {
				found.put(literal.start(), text);
			}
		}
		if (swift) {
			decodeSwiftStrings(code, found, decoded);
		}
		Map<String, String> addresses = new LinkedHashMap<>();
		referenced.forEach((address, text) -> addresses.putIfAbsent(text, address));
		Map<String, String> ordered = new LinkedHashMap<>();
		for (String text : found.values()) {
			ordered.putIfAbsent(text, addresses.getOrDefault(text, ""));
		}
		addresses.forEach(ordered::putIfAbsent);
		return ordered;
	}

	private static String unescape(String text) {
		return text.replace("\\n", "\n").replace("\\t", "\t").replace("\\r", "\r")
				.replace("\\\"", "\"").replace("\\\\", "\\");
	}

	private void decodeSwiftStrings(String code, Map<Integer, String> found,
			Map<Integer, String> decoded) {
		List<Long> words = new ArrayList<>();
		List<Integer> positions = new ArrayList<>();
		Matcher m = CONSTANT.matcher(code);
		while (m.find()) {
			String text = m.group();
			try {
				words.add(text.startsWith("0x") ? Long.parseUnsignedLong(text.substring(2), 16)
						: Long.parseLong(text));
				positions.add(m.start());
			}
			catch (NumberFormatException e) {
				continue;
			}
		}
		List<Integer> firsts = new ArrayList<>();
		List<Integer> seconds = new ArrayList<>();
		for (int i = 0; i < words.size(); i++) {
			long w = words.get(i);
			int top = (int) (w >>> 56);
			if (top == 0x80) {
				Map<String, String> large = new LinkedHashMap<>();
				putLargeSwift(w, large);
				for (String text : large.values()) {
					decoded.put(positions.get(i), text);
				}
			}
			else if (top >= 0xe2 && top <= 0xef) {
				seconds.add(i);
			}
			else if (textLength(w) > 1) {
				firsts.add(i);
			}
		}
		pair(words, positions, firsts, seconds, decoded);
		found.putAll(decoded);
	}

	private static String annotate(String code, TreeMap<Integer, String> decoded) {
		StringBuilder b = new StringBuilder(code);
		for (Map.Entry<Integer, String> e : decoded.descendingMap().entrySet()) {
			Matcher m = CONSTANT.matcher(code);
			if (m.find(e.getKey()) && m.start() == e.getKey()) {
				b.insert(m.end(), "/*" + q(e.getValue().replace("*/", "* /")) + "*/");
			}
		}
		return b.toString();
	}

	private static void pair(List<Long> words, List<Integer> positions, List<Integer> firsts,
			List<Integer> seconds, Map<Integer, String> decoded) {
		int n = firsts.size();
		int m = seconds.size();
		if ((long) n * m > 4_000_000L) {
			return;
		}
		int[][] best = new int[n + 1][m + 1];
		for (int i = n - 1; i >= 0; i--) {
			for (int j = m - 1; j >= 0; j--) {
				int score = score(words, firsts.get(i), seconds.get(j));
				best[i][j] = Math.max(best[i + 1][j], best[i][j + 1]);
				if (score > 0) {
					best[i][j] = Math.max(best[i][j], best[i + 1][j + 1] + score);
				}
			}
		}
		int i = 0;
		int j = 0;
		while (i < n && j < m) {
			int f = firsts.get(i);
			int s = seconds.get(j);
			int score = score(words, f, s);
			if (score > 0 && best[i][j] == best[i + 1][j + 1] + score) {
				decoded.put(positions.get(f), smallSwift(words.get(f), words.get(s)));
				i++;
				j++;
			}
			else if (best[i][j] == best[i + 1][j]) {
				i++;
			}
			else {
				j++;
			}
		}
		for (int f : firsts) {
			for (int s : seconds) {
				if (!decoded.containsKey(positions.get(f)) && isComplete(words.get(s)) &&
					smallSwift(words.get(f), words.get(s)) != null) {
					decoded.put(positions.get(f), smallSwift(words.get(f), words.get(s)));
				}
			}
		}
	}

	private static boolean isComplete(long second) {
		return (int) (second >>> 56 & 0xf) <= 8;
	}

	private static int score(List<Long> words, int first, int second) {
		int distance = Math.abs(first - second);
		if (distance > (isComplete(words.get(second)) ? 40 : 14) ||
			smallSwift(words.get(first), words.get(second)) == null) {
			return 0;
		}
		return 1000 - distance;
	}

	private Address locate(String text, Set<Address> references) throws Exception {
		byte[] raw = (text + "\0").getBytes(StandardCharsets.UTF_8);
		Address only = null;
		int hits = 0;
		for (MemoryBlock block : currentProgram.getMemory().getBlocks()) {
			if (!block.isInitialized() || !block.getName().contains("cstring")) {
				continue;
			}
			Address at = block.getStart();
			while (at != null && hits < 20) {
				at = currentProgram.getMemory().findBytes(at, block.getEnd(), raw, null, true, monitor);
				if (at == null) {
					break;
				}
				if (references.contains(at)) {
					return at;
				}
				only = at;
				hits++;
				at = at.equals(block.getEnd()) ? null : at.next();
			}
		}
		return hits == 1 ? only : null;
	}

	private String undoBias(String code, Set<Address> references) throws Exception {
		Matcher m = ASSIGNED.matcher(code);
		StringBuilder b = new StringBuilder();
		while (m.find()) {
			String variable = m.group(1);
			Address start = locate(unescape(m.group(2)), references);
			String real = null;
			if (start != null && !code.contains(variable + " + -0x20") &&
				Pattern.compile("\\b" + variable + " \\| 0x8000000000000000").matcher(code).find()) {
				real = readUtf8(start.add(0x20));
			}
			m.appendReplacement(b, Matcher.quoteReplacement(
				real == null ? m.group() : variable + " = " + q(real)));
		}
		return m.appendTail(b).toString();
	}

	private static int textLength(long word) {
		int n = 0;
		while (n < 8 && ((word >>> (8 * n)) & 0xff) != 0) {
			int c = (int) (word >>> (8 * n)) & 0xff;
			if (c < 0x20 || c == 0x7f) {
				return 0;
			}
			n++;
		}
		return n == 8 || word >>> (8 * n) == 0 ? n : 0;
	}

	private void putLargeSwift(long word, Map<String, String> strings) {
		try {
			Address a = currentProgram.getAddressFactory().getDefaultAddressSpace()
					.getAddress((word & 0x00ffffffffffffffL) + 0x20);
			if (!currentProgram.getMemory().contains(a)) {
				return;
			}
			String text = readUtf8(a);
			if (text != null) {
				strings.putIfAbsent(a.toString(), text);
			}
		}
		catch (Exception e) {
			return;
		}
	}

	private boolean putBiasedSwift(Address to, Map<String, String> strings,
			boolean subtracts) {
		try {
			MemoryBlock target = currentProgram.getMemory().getBlock(to.add(0x20));
			if (target == null || !target.getName().contains("cstring")) {
				return false;
			}
			boolean startsHere = target.contains(to) &&
				(to.equals(target.getStart()) || getByte(to.subtract(1)) == 0) && getByte(to) != 0;
			boolean startsAfter = to.add(0x20).equals(target.getStart()) ||
				getByte(to.add(0x1f)) == 0;
			if ((startsHere && !subtracts) || !startsAfter) {
				return false;
			}
			String text = readUtf8(to.add(0x20));
			if (text == null) {
				return false;
			}
			strings.putIfAbsent(to.add(0x20).toString(), text);
			return true;
		}
		catch (Exception e) {
			return false;
		}
	}

	private String readUtf8(Address a) throws Exception {
		byte[] raw = new byte[MAX_STRING];
		int n = currentProgram.getMemory().getBytes(a, raw);
		int end = 0;
		while (end < n && raw[end] != 0) {
			end++;
		}
		return printable(raw, end);
	}

	private static String smallSwift(long first, long second) {
		int length = (int) (second >>> 56) & 0xf;
		byte[] raw = new byte[16];
		for (int i = 0; i < 8; i++) {
			raw[i] = (byte) (first >>> (8 * i));
			raw[8 + i] = i == 7 ? 0 : (byte) (second >>> (8 * i));
		}
		for (int i = length; i < 15; i++) {
			if (raw[i] != 0) {
				return null;
			}
		}
		return printable(raw, length);
	}

	private static String printable(byte[] raw, int length) {
		if (length == 0) {
			return null;
		}
		String text;
		try {
			text = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(raw, 0, length))
					.toString();
		}
		catch (CharacterCodingException e) {
			return null;
		}
		boolean valid = text.codePoints().allMatch(
			c -> c == '\n' || c == '\t' || (c >= 0x20 && c != 0x7f && Character.isDefined(c)));
		return valid && !text.isBlank() ? text : null;
	}

	private static void putString(Map<String, String> strings, Data data) {
		Object value = data.getValue();
		if (value == null) {
			return;
		}
		String text = value.toString();
		if (text.isBlank()) {
			return;
		}
		strings.put(data.getAddress().toString(),
			text.length() > MAX_STRING ? text.substring(0, MAX_STRING) : text);
	}

	private String rawSymbol(Function f) {
		for (var s : currentProgram.getSymbolTable().getSymbols(f.getEntryPoint())) {
			String n = s.getName();
			if (n.startsWith("_$s") || n.startsWith("$s") || n.startsWith("_Z") || n.startsWith("__Z") ||
				n.startsWith("_R") || n.startsWith("__R")) {
				return n;
			}
		}
		return f.getName();
	}

	private void writeUnreferenced(BufferedWriter w) throws IOException {
		for (Data data : currentProgram.getListing().getDefinedData(true)) {
			if (!data.hasStringValue() || data.getValue() == null) {
				continue;
			}
			MemoryBlock block = currentProgram.getMemory().getBlock(data.getAddress());
			String text = data.getValue().toString();
			if (block == null || block.getName().contains("swift5") ||
				block.getName().contains("objc_") || text.strip().length() < 3 ||
				!referencedStrings.add(text)) {
				continue;
			}
			w.write("{\"addr\":" + q(data.getAddress().toString()) +
				",\"symbol\":null,\"value\":" +
				q(text.length() > MAX_STRING ? text.substring(0, MAX_STRING) : text) + "}");
			w.newLine();
		}
	}

	private void writeDataStrings(File dir) throws Exception {
		try (BufferedWriter w = Files.newBufferedWriter(
			new File(dir, "data-strings.jsonl").toPath(), StandardCharsets.UTF_8)) {
			writeUnreferenced(w);
			for (MemoryBlock block : currentProgram.getMemory().getBlocks()) {
				if (!swift || !block.isInitialized() || block.isExecute() ||
					!block.getName().contains("const") && !block.getName().contains("data")) {
					continue;
				}
				for (Address a = block.getStart(); block.getEnd().subtract(a) >= 15; a =
					a.add(8)) {
					long second = currentProgram.getMemory().getLong(a.add(8));
					int top = (int) (second >>> 56);
					String text = null;
					if (top >= 0xe2 && top <= 0xef) {
						text = smallSwift(currentProgram.getMemory().getLong(a), second);
					}
					else if (top == 0x80 || top == 0x90) {
						Map<String, String> found = new LinkedHashMap<>();
						putLargeSwift(second, found);
						text = found.values().stream().findFirst().orElse(null);
					}
					if (text != null) {
						var symbol = currentProgram.getSymbolTable().getPrimarySymbol(a);
						w.write("{\"addr\":" + q(a.toString()) + ",\"symbol\":" +
							(symbol == null ? "null" : q(symbol.getName())) + ",\"value\":" + q(text) +
							"}");
						w.newLine();
					}
				}
			}
		}
	}

	private void writeMeta(File dir, int functions, int selected, int external, int thunks)
			throws IOException {
		Program p = currentProgram;
		String json = "{\"program\":" + q(p.getName()) + ",\"language\":" +
			q(p.getLanguageID().toString()) + ",\"compiler\":" +
			q(p.getCompilerSpec().getCompilerSpecID().toString()) + ",\"image_base\":" +
			q(p.getImageBase().toString()) + ",\"functions\":" + functions + ",\"selected\":" +
			selected + ",\"decompiled\":" + decompiled + ",\"failed\":" + failed + ",\"external\":" +
			external + ",\"thunks\":" + thunks + ",\"analysis_timed_out\":" + analysisTimeoutOccurred() +
			"}";
		Files.writeString(new File(dir, "meta.json").toPath(), json, StandardCharsets.UTF_8);
	}

	private static String q(String s) {
		StringBuilder b = new StringBuilder(s.length() + 16).append('"');
		for (int i = 0; i < s.length(); i++) {
			char c = s.charAt(i);
			switch (c) {
				case '"' -> b.append("\\\"");
				case '\\' -> b.append("\\\\");
				case '\n' -> b.append("\\n");
				case '\r' -> b.append("\\r");
				case '\t' -> b.append("\\t");
				default -> {
					if (c < 0x20 || Character.isSurrogate(c) || c == 0xfffe || c == 0xffff) {
						b.append(String.format("\\u%04x", (int) c));
					}
					else {
						b.append(c);
					}
				}
			}
		}
		return b.append('"').toString();
	}
}
