// Decompile every function whose name matches a regex, one .c file per function.
// Args: <regex> <output dir>
import java.io.File;
import java.io.PrintWriter;
import java.util.regex.Pattern;

import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.script.GhidraScript;
import ghidra.program.model.listing.Function;

public class DecompileMatching extends GhidraScript {
	@Override
	protected void run() throws Exception {
		String[] args = getScriptArgs();
		Pattern pattern = Pattern.compile(args[0]);
		File outDir = new File(args[1]);
		outDir.mkdirs();

		DecompInterface decomp = new DecompInterface();
		decomp.openProgram(currentProgram);

		java.util.Set<String> seen = new java.util.HashSet<>();
		int count = 0;
		for (Function f : currentProgram.getFunctionManager().getFunctions(true)) {
			if (monitor.isCancelled()) {
				break;
			}
			String name = f.getName();
			if (!pattern.matcher(name).find()) {
				continue;
			}
			DecompileResults res = decomp.decompileFunction(f, 120, monitor);
			File out = new File(outDir, name + ".c");
			if (!seen.add(name)) {
				out = new File(outDir, name + "@" + f.getEntryPoint() + ".c");
			}
			try (PrintWriter w = new PrintWriter(out)) {
				w.println("// " + name + " @ " + f.getEntryPoint());
				if (res.decompileCompleted()) {
					w.print(res.getDecompiledFunction().getC());
				} else {
					w.println("// decompile failed: " + res.getErrorMessage());
				}
			}
			count++;
		}
		decomp.dispose();
		println("Decompiled " + count + " functions into " + outDir);
	}
}
