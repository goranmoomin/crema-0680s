// Decompile every function that references a string matching a regex.
// Args: <regex> <output file>
import java.io.File;
import java.io.PrintWriter;
import java.util.LinkedHashSet;
import java.util.Set;
import java.util.regex.Pattern;

import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.script.GhidraScript;
import ghidra.program.model.data.StringDataInstance;
import ghidra.program.model.listing.Data;
import ghidra.program.model.listing.DataIterator;
import ghidra.program.model.listing.Function;
import ghidra.program.model.symbol.Reference;

public class DecompileByString extends GhidraScript {
	@Override
	protected void run() throws Exception {
		String[] args = getScriptArgs();
		Pattern pattern = Pattern.compile(args[0]);
		Set<Function> funcs = new LinkedHashSet<>();
		DataIterator it = currentProgram.getListing().getDefinedData(true);
		while (it.hasNext()) {
			Data d = it.next();
			if (!StringDataInstance.isString(d)) {
				continue;
			}
			String s = StringDataInstance.getStringDataInstance(d).getStringValue();
			if (s == null || !pattern.matcher(s).find()) {
				continue;
			}
			for (Reference r : getReferencesTo(d.getAddress())) {
				Function f = getFunctionContaining(r.getFromAddress());
				if (f != null) {
					funcs.add(f);
				}
			}
		}
		DecompInterface decomp = new DecompInterface();
		decomp.openProgram(currentProgram);
		try (PrintWriter w = new PrintWriter(new File(args[1]))) {
			for (Function f : funcs) {
				DecompileResults res = decomp.decompileFunction(f, 120, monitor);
				w.println("// ===== " + f.getName() + " @ " + f.getEntryPoint());
				if (res.decompileCompleted()) {
					w.println(res.getDecompiledFunction().getC());
				}
			}
		}
		decomp.dispose();
		println("Decompiled " + funcs.size() + " functions into " + args[1]);
	}
}
