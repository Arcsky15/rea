use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::tools::{self, Tools};

const EXPORT: &str = include_str!("../ghidra/ReaStudioExport.java");
const OPTIONS: &str = include_str!("../ghidra/ReaStudioOptions.java");
const SLOW_ANALYZERS: [&str; 1] = ["Demangler Swift"];

#[derive(Debug, Clone, Deserialize)]
pub struct RawLink {
    pub addr: String,
    pub name: String,
    pub external: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawString {
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawFunction {
    pub addr: String,
    pub name: String,
    pub symbol: String,
    pub default_name: bool,
    pub signature: String,
    pub size: u64,
    pub calls: Vec<RawLink>,
    pub uses: Vec<RawLink>,
    pub strings: Vec<RawString>,
    pub code: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Meta {
    pub language: String,
    pub functions: usize,
    pub selected: usize,
    pub decompiled: usize,
    pub failed: usize,
    pub analysis_timed_out: bool,
}

pub struct Export {
    pub meta: Meta,
    pub functions: Vec<RawFunction>,
    pub loose_strings: Vec<String>,
    pub cached: bool,
}

pub struct Limits {
    pub functions: usize,
    pub seconds_per_function: u64,
    pub analysis_seconds: u64,
}

pub enum Progress {
    Analyzing,
    Decompiling { done: usize, total: usize },
}

fn cache_key(sha256: &str, limits: &Limits) -> String {
    let mut hash = Sha256::new();
    for part in [sha256, EXPORT, OPTIONS] {
        hash.update(part.as_bytes());
    }
    hash.update(format!(
        "{}/{}/{}",
        limits.functions, limits.seconds_per_function, limits.analysis_seconds
    ));
    hex::encode(hash.finalize())[..32].to_string()
}

pub fn export(
    tools: &Tools,
    binary: &Path,
    sha256: &str,
    limits: &Limits,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<Export, String> {
    let cache = tools::data_dir().join("cache").join(cache_key(sha256, limits));
    if cache.join("meta.json").is_file() {
        return read(&cache, true);
    }
    let ghidra = tools.ghidra.as_ref().ok_or("Ghidra belum terpasang.")?;
    let work = tools::data_dir().join("work").join(format!("{}-{}", std::process::id(), &sha256[..12]));
    let result = analyze(tools, ghidra, binary, &work, limits, cancel, &mut progress).and_then(|out| {
        fs::create_dir_all(cache.parent().unwrap_or(&cache)).map_err(|e| e.to_string())?;
        if !cache.exists() {
            fs::rename(&out, &cache).map_err(|e| e.to_string())?;
        }
        read(&cache, false)
    });
    let _ = fs::remove_dir_all(&work);
    result
}

fn analyze(
    tools: &Tools,
    ghidra: &Path,
    binary: &Path,
    work: &Path,
    limits: &Limits,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(Progress),
) -> Result<PathBuf, String> {
    let (scripts, project, out) = (work.join("scripts"), work.join("project"), work.join("out"));
    for dir in [&scripts, &project, &out] {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::write(scripts.join("ReaStudioExport.java"), EXPORT).map_err(|e| e.to_string())?;
    fs::write(scripts.join("ReaStudioOptions.java"), OPTIONS).map_err(|e| e.to_string())?;
    let mut command = Command::new(ghidra.join("support/analyzeHeadless"));
    command
        .arg(&project)
        .arg("studio")
        .arg("-import")
        .arg(binary)
        .arg("-scriptPath")
        .arg(&scripts)
        .arg("-preScript")
        .arg("ReaStudioOptions.java")
        .args(SLOW_ANALYZERS)
        .arg("-postScript")
        .arg("ReaStudioExport.java")
        .arg(&out)
        .arg(limits.functions.to_string())
        .arg(limits.seconds_per_function.to_string())
        .arg("-analysisTimeoutPerFile")
        .arg(limits.analysis_seconds.to_string())
        .arg("-deleteProject")
        .envs(tools.environment());
    progress(Progress::Analyzing);
    let mut total = 0;
    let mut problem = String::new();
    let output = tools::run(command, Duration::from_secs(limits.analysis_seconds + 7200), cancel, |line| {
        if let Some(n) = number_after(line, "REA_STUDIO total=") {
            total = n;
            progress(Progress::Decompiling { done: 0, total });
        } else if let Some(done) = number_after(line, "REA_STUDIO done=") {
            progress(Progress::Decompiling { done, total });
        } else if line.contains("SCRIPT ERROR") || line.contains("Import failed") {
            problem = line.chars().take(400).collect();
        }
    })?;
    if out.join("meta.json").is_file() {
        return Ok(out);
    }
    if problem.is_empty() {
        problem = output
            .stderr
            .lines()
            .chain(output.stdout.lines())
            .rfind(|l| l.contains("ERROR") || l.contains("Exception"))
            .unwrap_or("Ghidra berhenti tanpa hasil.")
            .chars()
            .take(400)
            .collect();
    }
    Err(problem)
}

fn number_after(line: &str, marker: &str) -> Option<usize> {
    let rest = line.split(marker).nth(1)?;
    rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}

fn read(dir: &Path, cached: bool) -> Result<Export, String> {
    let meta = fs::read_to_string(dir.join("meta.json")).map_err(|e| e.to_string())?;
    let mut functions = Vec::new();
    let file = fs::File::open(dir.join("functions.jsonl")).map_err(|e| e.to_string())?;
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|e| e.to_string())?;
        functions.push(serde_json::from_str(&line).map_err(|e| format!("Hasil Ghidra rusak: {e}"))?);
    }
    let loose_strings = fs::read_to_string(dir.join("data-strings.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<RawString>(l).ok())
        .map(|s| s.value)
        .collect();
    Ok(Export {
        meta: serde_json::from_str(&meta).map_err(|e| e.to_string())?,
        functions,
        loose_strings,
        cached,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ghidra_scripts_compile() {
        let tools = Tools::detect();
        let (Some(ghidra), Some(java)) = (&tools.ghidra, &tools.java_home) else {
            eprintln!("dilewati: Ghidra atau Java belum terpasang");
            return;
        };
        let jars: Vec<String> = walkdir::WalkDir::new(ghidra.join("Ghidra"))
            .into_iter()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "jar"))
            .map(|e| e.path().display().to_string())
            .collect();
        let out = std::env::temp_dir().join(format!("rea-studio-javac-{}", std::process::id()));
        let result = Command::new(java.join("bin/javac"))
            .args(["-nowarn", "-proc:none", "-d"])
            .arg(&out)
            .args(["-cp", &jars.join(":")])
            .args(["ReaStudioExport.java", "ReaStudioOptions.java"])
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/ghidra"))
            .output()
            .unwrap();
        let _ = fs::remove_dir_all(&out);
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    }
}
