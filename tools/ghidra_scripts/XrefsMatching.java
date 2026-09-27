// List functions referencing symbols (functions or data labels) or strings matching a regex.
// Args: <regex> <output file>
import java.io.File;
import java.io.PrintWriter;
import java.util.LinkedHashSet;
import java.util.Set;
import java.util.regex.Pattern;

import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.data.StringDataInstance;
import ghidra.program.model.listing.Data;
import ghidra.program.model.listing.DataIterator;
import ghidra.program.model.listing.Function;
import ghidra.program.model.symbol.Reference;
import ghidra.program.model.symbol.Symbol;
import ghidra.program.model.symbol.SymbolIterator;

public class XrefsMatching extends GhidraScript {
	@Override
	protected void run() throws Exception {
		String[] args = getScriptArgs();
		Pattern pattern = Pattern.compile(args[0]);
		try (PrintWriter w = new PrintWriter(new File(args[1]))) {
			SymbolIterator si = currentProgram.getSymbolTable().getAllSymbols(true);
			while (si.hasNext()) {
				Symbol s = si.next();
				if (!pattern.matcher(s.getName()).find()) {
					continue;
				}
				dump(w, "sym " + s.getName(), s.getAddress());
			}
			DataIterator it = currentProgram.getListing().getDefinedData(true);
			while (it.hasNext()) {
				Data d = it.next();
				if (!StringDataInstance.isString(d)) {
					continue;
				}
				String v = StringDataInstance.getStringDataInstance(d).getStringValue();
				if (v == null || !pattern.matcher(v).find()) {
					continue;
				}
				dump(w, "str \"" + v.trim() + "\"", d.getAddress());
			}
		}
	}

	private void dump(PrintWriter w, String what, Address a) {
		Set<String> users = new LinkedHashSet<>();
		for (Reference r : getReferencesTo(a)) {
			Function f = getFunctionContaining(r.getFromAddress());
			users.add(f != null ? f.getName() : r.getFromAddress().toString());
		}
		w.println(what + " @ " + a + " <- " + String.join(", ", users));
	}
}
