use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

pub const CANCELLED: &str = "Dibatalkan.";
pub const MINIMUM_JAVA: u32 = 25;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Tools {
    pub ghidra: Option<PathBuf>,
    pub java_home: Option<PathBuf>,
    pub java_version: Option<u32>,
    pub node: Option<PathBuf>,
    pub rea: Option<PathBuf>,
    pub apktool: Option<PathBuf>,
    pub swift_demangle: bool,
    pub notes: Vec<String>,
}

pub fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("dev.rea.studio")
}

fn search_path() -> String {
    let mut parts: Vec<String> = [
        "/opt/homebrew/opt/node@24/bin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ]
    .map(String::from)
    .to_vec();
    for part in std::env::var("PATH").unwrap_or_default().split(':') {
        if !part.is_empty() && !parts.iter().any(|p| p == part) {
            parts.push(part.into());
        }
    }
    parts.join(":")
}

fn which(name: &str) -> Option<PathBuf> {
    search_path().split(':').map(|dir| Path::new(dir).join(name)).find(|p| p.is_file())
}

fn java_major(home: &Path) -> Option<u32> {
    let release = fs::read_to_string(home.join("release")).ok()?;
    let line = release.lines().find(|l| l.starts_with("JAVA_VERSION="))?;
    line.split('"').nth(1)?.split('.').next()?.parse().ok()
}

fn java_homes() -> Vec<PathBuf> {
    let mut homes: Vec<PathBuf> = std::env::var_os("JAVA_HOME").map(PathBuf::from).into_iter().collect();
    for root in [Path::new("/opt/homebrew/opt"), Path::new("/usr/local/opt")] {
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("openjdk") {
                homes.push(entry.path().join("libexec/openjdk.jdk/Contents/Home"));
            }
        }
    }
    let mut roots = vec![PathBuf::from("/Library/Java/JavaVirtualMachines")];
    roots.extend(dirs::home_dir().map(|h| h.join("Library/Java/JavaVirtualMachines")));
    for root in roots {
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            homes.push(entry.path().join("Contents/Home"));
        }
    }
    homes
}

fn ghidra_installs() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::env::var_os("GHIDRA_INSTALL_DIR").map(PathBuf::from).into_iter().collect();
    let mut roots = vec![
        data_dir().join("tools"),
        PathBuf::from("/Applications"),
        PathBuf::from("/opt/homebrew/opt/ghidra/libexec"),
    ];
    roots.extend(dirs::home_dir().map(|h| h.join("Applications")));
    for root in roots {
        found.push(root.clone());
        let mut inside: Vec<PathBuf> = fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().to_lowercase().contains("ghidra"))
            .map(|e| e.path())
            .collect();
        inside.sort();
        inside.reverse();
        found.extend(inside);
    }
    found.retain(|p| p.join("support/analyzeHeadless").is_file());
    found
}

impl Tools {
    pub fn detect() -> Self {
        let mut tools = Tools {
            ghidra: ghidra_installs().into_iter().next(),
            node: which("node"),
            rea: which("rea"),
            apktool: which("apktool"),
            ..Tools::default()
        };
        let best = java_homes()
            .into_iter()
            .filter(|h| h.join("bin/java").is_file())
            .filter_map(|h| java_major(&h).map(|v| (v, h)))
            .max_by_key(|(v, _)| *v);
        if let Some((version, home)) = best {
            tools.java_version = Some(version);
            if version >= MINIMUM_JAVA {
                tools.java_home = Some(home);
            }
        }
        tools.swift_demangle = Command::new("/usr/bin/xcrun")
            .args(["--find", "swift-demangle"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if tools.ghidra.is_none() {
            tools.notes.push("Ghidra belum ada. Kode mesin tidak bisa dibongkar tanpa ini.".into());
        }
        if tools.java_home.is_none() {
            tools.notes.push(match tools.java_version {
                Some(v) => {
                    format!("Java {v} terlalu lama. Ghidra butuh Java {MINIMUM_JAVA} atau lebih baru.")
                }
                None => format!("Java {MINIMUM_JAVA} atau lebih baru belum terpasang."),
            });
        }
        if tools.apktool.is_none() {
            tools.notes.push("apktool belum ada. APK tidak bisa dibaca tanpa ini.".into());
        }
        if tools.rea.is_none() {
            tools.notes.push("Perintah rea belum ada. Bukti tambahan akan dilewati.".into());
        }
        tools
    }

    pub fn can_decompile(&self) -> bool {
        self.ghidra.is_some() && self.java_home.is_some()
    }

    pub fn environment(&self) -> HashMap<String, String> {
        let mut env = HashMap::new();
        let mut path = search_path();
        if let Some(java) = &self.java_home {
            env.insert("JAVA_HOME".into(), java.display().to_string());
            path = format!("{}/bin:{path}", java.display());
        }
        if let Some(ghidra) = &self.ghidra {
            env.insert("GHIDRA_INSTALL_DIR".into(), ghidra.display().to_string());
        }
        env.insert("PATH".into(), path);
        env
    }
}

struct Group(Child);

impl Group {
    fn stop(&mut self) {
        let pid = self.0.id() as i32;
        unsafe {
            libc::killpg(pid, libc::SIGTERM);
        }
        for _ in 0..20 {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        unsafe {
            libc::killpg(pid, libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

pub fn run(mut command: Command, timeout: Duration, cancel: &AtomicBool, mut on_line: impl FnMut(&str)) -> Result<Output, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let program = command.get_program().to_string_lossy().to_string();
    let mut child = Group(command.spawn().map_err(|e| format!("Gagal menjalankan {program}: {e}"))?);
    let stdout = child.0.stdout.take().ok_or("stdout tidak tersedia")?;
    let mut stderr = child.0.stderr.take().ok_or("stderr tidak tersedia")?;
    let (sender, lines) = mpsc::channel::<String>();
    let reader = thread::spawn(move || {
        let mut input = BufReader::new(stdout);
        let mut raw = Vec::new();
        while input.read_until(b'\n', &mut raw).is_ok_and(|n| n > 0) {
            if sender.send(String::from_utf8_lossy(&raw).into_owned()).is_err() {
                break;
            }
            raw.clear();
        }
    });
    let errors = thread::spawn(move || {
        let mut raw = Vec::new();
        let _ = stderr.read_to_end(&mut raw);
        String::from_utf8_lossy(&raw).into_owned()
    });
    let started = Instant::now();
    let mut collected = String::new();
    loop {
        match lines.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                on_line(line.trim_end());
                collected.push_str(&line);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if cancel.load(Ordering::Relaxed) {
            child.stop();
            return Err(CANCELLED.into());
        }
        if started.elapsed() > timeout {
            child.stop();
            return Err(format!("{program} melewati batas {} detik.", timeout.as_secs()));
        }
    }
    let _ = reader.join();
    let status = child.0.wait().map_err(|e| e.to_string())?;
    Ok(Output {
        success: status.success(),
        stdout: collected,
        stderr: errors.join().unwrap_or_default(),
    })
}

pub fn swift_demangle(symbols: &[String], simplified: bool) -> Option<Vec<String>> {
    let mut child = Command::new("/usr/bin/xcrun")
        .arg("swift-demangle")
        .args(simplified.then_some("-simplified"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let body = symbols.join("\n") + "\n";
    let writer = thread::spawn(move || input.write_all(body.as_bytes()));
    let output = child.wait_with_output().ok()?;
    let _ = writer.join();
    let lines: Vec<String> = String::from_utf8_lossy(&output.stdout).lines().map(String::from).collect();
    (lines.len() == symbols.len()).then_some(lines)
}
