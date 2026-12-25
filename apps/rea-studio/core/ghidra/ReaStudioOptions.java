//@category REA.Studio
import java.util.Map;

import ghidra.app.script.GhidraScript;

public class ReaStudioOptions extends GhidraScript {
	@Override
	protected void run() throws Exception {
		Map<String, String> options = getCurrentAnalysisOptionsAndValues(currentProgram);
		for (String name : getScriptArgs()) {
			if (options.containsKey(name)) {
				setAnalysisOption(currentProgram, name, "false");
				println("REA_STUDIO disabled=" + name);
			}
		}
	}
}
