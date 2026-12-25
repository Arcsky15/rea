use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::ghidra::{self, Limits, Progress};
use crate::model::{Component, Dossier, Role};
use crate::tools::{self, Tools, CANCELLED};
use crate::{android, apple, flows, js, native, ui, writer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Cepat,
    Standar,
    Lengkap,
}

impl Mode {
    fn limits(self) -> Limits {
        match self {
            Mode::Lengkap => Limits {
                functions: 200_000,
                seconds_per_function: 120,
                analysis_seconds: 4 * 3600,
            },
            _ => Limits {
                functions: 15_000,
                seconds_per_function: 45,
                analysis_seconds: 1200,
            },
        }
    }

    fn largest(self) -> u64 {
        if self == Mode::Lengkap {
            u64::MAX
        } else {
            80 << 20
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub stage: String,
    pub detail: String,
    pub done: usize,
    pub total: usize,
}

pub struct Job<'a> {
    pub mode: Mode,
    pub output: PathBuf,
    pub cancel: &'a AtomicBool,
    pub report: &'a mut dyn FnMut(Event),
}

struct Run<'a, 'b> {
    job: &'a mut Job<'b>,
    tools: Tools,
    work: PathBuf,
    dossier: Dossier,
    evidence: Vec<(String, String)>,
}

pub fn default_output() -> PathBuf {
    dirs::home_dir().unwrap_or_else(std::env::temp_dir).join("REA Studio")
}

pub fn analyze(path: &Path, job: &mut Job) -> Result<PathBuf, String> {
    let path = path.canonicalize().map_err(|_| format!("Tidak ditemukan: {}", path.display()))?;
    let work = tools::data_dir()
        .join("work")
        .join(format!("job-{}-{}", std::process::id(), chrono::Local::now().timestamp_millis()));
    sweep(&tools::data_dir().join("work"));
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let mut run = Run {
        tools: Tools::detect(),
        job,
        work: work.clone(),
        dossier: Dossier::default(),
        evidence: Vec::new(),
    };
    let result = run.start(&path);
    let _ = fs::remove_dir_all(&work);
    result
}

fn owner(name: &str) -> Option<i32> {
    name.strip_prefix("job-")
        .unwrap_or(name)
        .split('-')
        .next()?
        .parse()
        .ok()
        .filter(|pid| *pid > 0)
}

fn sweep(work: &Path) {
    for entry in fs::read_dir(work).into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(owner) else {
            continue;
        };
        let alive = unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !alive {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn starts_as_zip(path: &Path) -> bool {
    let mut head = [0; 4];
    File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == *b"PK\x03\x04"
}

fn complaint(text: &str) -> &str {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("at ") && !l.starts_with("..."));
    lines.next().unwrap_or("tidak ada keterangan")
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(hex::encode(hash.finalize()));
        }
        hash.update(&buffer[..n]);
    }
}

fn is_program(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok()
        && (magic.starts_with(b"\x7fELF")
            || magic.starts_with(b"MZ")
            || matches!(
                u32::from_be_bytes(magic),
                0xfeedface | 0xfeedfacf | 0xcefaedfe | 0xcffaedfe | 0xcafebabe | 0xcafebabf
            ))
}

pub fn printable(path: &Path, shortest: usize) -> Vec<String> {
    let data = fs::read(path).unwrap_or_default();
    let mut found = std::collections::BTreeSet::new();
    for chunk in data.split(|b| *b < 0x20 && *b != b'\n' && *b != b'\t') {
        if chunk.len() < shortest {
            continue;
        }
        if let Ok(text) = std::str::from_utf8(chunk) {
            let text = text.trim();
            let letters = text.chars().filter(|c| c.is_alphabetic()).count();
            if text.chars().count() >= shortest && text.chars().count() < 2000 && letters * 2 > text.chars().count() {
                found.insert(text.to_string());
            }
        }
    }
    found.into_iter().collect()
}

impl Run<'_, '_> {
    fn say(&mut self, stage: &str, detail: impl Into<String>) {
        (self.job.report)(Event {
            stage: stage.into(),
            detail: detail.into(),
            done: 0,
            total: 0,
        });
    }

    fn stopped(&self) -> Result<(), String> {
        if self.job.cancel.load(Ordering::Relaxed) {
            Err(CANCELLED.into())
        } else {
            Ok(())
        }
    }

    fn start(&mut self, path: &Path) -> Result<PathBuf, String> {
        self.say("Mengenali", path.file_name().unwrap_or_default().to_string_lossy());
        let o = &mut self.dossier.overview;
        o.name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        o.path = path.display().to_string();
        o.size = size(path);
        if !self.tools.can_decompile() && self.job.mode != Mode::Cepat {
            for note in self.tools.notes.clone() {
                self.dossier.gap("Alat", note, "");
            }
        }
        if path.is_dir() {
            if path.join("Contents/Info.plist").is_file() || path.join("Info.plist").is_file() {
                self.bundle(path)?;
            } else {
                self.folder(path)?;
            }
        } else {
            match extension(path).as_str() {
                "apk" => self.apk(path, None)?,
                "xapk" | "apkm" | "apks" => self.split_apk(path)?,
                "ipa" => self.ipa(path)?,
                "asar" => {
                    self.dossier.overview.kind = "Paket Electron".into();
                    self.dossier.overview.sha256 = sha256(path)?;
                    js::read_asar(path, &mut self.dossier)?;
                }
                "dmg" | "pkg" | "iso" => return Err("Ini berkas pemasang. Buka dulu, lalu pilih aplikasi (.app) di dalamnya.".into()),
                _ if is_program(path) => {
                    self.dossier.overview.kind = "Program atau pustaka native".into();
                    self.dossier.overview.sha256 = sha256(path)?;
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    self.program(&name, path, "program utama")?;
                }
                other => {
                    return Err(format!(
                        "Jenis berkas .{other} belum didukung. Pilih .app, .apk, .xapk, .ipa, .asar, .exe, .dll, .so, atau .dylib."
                    ))
                }
            }
        }
        self.finish()
    }

    fn finish(&mut self) -> Result<PathBuf, String> {
        self.stopped()?;
        self.say("Menyusun", "Menyambungkan layar, aksi, dan alur");
        let mut screens = ui::from_code(&mut self.dossier.functions);
        if let Some(result) = self
            .evidence
            .iter()
            .find(|e| e.0 == "antarmuka.json")
            .and_then(|e| serde_json::from_str::<Value>(&e.1).ok())
        {
            let body = result.get("summary").unwrap_or(&result);
            screens.extend(ui::from_interface_builder(&body["normalized_result"], &self.dossier.functions));
        }
        self.dossier.screens.append(&mut screens);
        let mut built = flows::build(&self.dossier.functions, &self.dossier.screens);
        self.dossier.flows.append(&mut built);
        self.dossier.loose_strings.retain(|t| !is_symbol(t));
        self.dossier.loose_strings.sort();
        self.dossier.loose_strings.dedup();
        for text in self
            .dossier
            .functions
            .iter()
            .filter(|f| f.role != Role::Library)
            .flat_map(|f| f.strings.clone())
            .chain(self.dossier.loose_strings.clone())
            .collect::<Vec<_>>()
        {
            if (text.starts_with("https://") || text.starts_with("http://")) && !text.contains("schemas.android.com") && !text.contains("www.w3.org")
            {
                self.dossier.fact("Alamat internet di kode", text.split_whitespace().next().unwrap_or(""));
            }
        }
        if self.dossier.functions.iter().all(|f| f.role == Role::Library || f.role == Role::Unnamed) && !self.dossier.functions.is_empty() {
            self.dossier.gap(
                "Nama fungsi",
                "Nama fungsi sudah dihapus dari aplikasi ini.",
                "Kenali fungsi dari baris teks, panggilan, dan efeknya.",
            );
        }
        self.say("Menulis", "Membuat paket untuk AI");
        let folder: String = self
            .dossier
            .overview
            .name
            .chars()
            .map(|c| if "/:\\\0".contains(c) { '_' } else { c })
            .collect();
        let parent = self.job.output.join(folder.trim_matches(['.', ' ']));
        fs::create_dir_all(&parent).map_err(|e| format!("Folder hasil tidak bisa dibuat: {e}"))?;
        let stamp = chrono::Local::now().format("%Y-%m-%d %H.%M.%S").to_string();
        let temporary = parent.join(format!(".{stamp}"));
        let written = writer::write(&mut self.dossier, &self.evidence, &temporary).and_then(|()| {
            let mut target = parent.join(&stamp);
            let mut n = 2;
            while target.exists() {
                target = parent.join(format!("{stamp} ({n})"));
                n += 1;
            }
            fs::rename(&temporary, &target).map_err(|e| e.to_string())?;
            Ok(target)
        });
        if written.is_err() {
            let _ = fs::remove_dir_all(&temporary);
        }
        written
    }

    fn rea(&mut self, name: &str, args: &[&str], path: &Path, seconds: u64) {
        let Some(rea) = self.tools.rea.clone() else { return };
        self.say("Mengumpulkan bukti", format!("rea {}", args.join(" ")));
        let mut command = Command::new(rea);
        command.args(args).arg(path).arg("--json").envs(self.tools.environment());
        match tools::run(command, Duration::from_secs(seconds), self.job.cancel, |_| {}) {
            Ok(output) if output.success => self.evidence.push((name.into(), output.stdout)),
            Ok(output) => {
                let reason = serde_json::from_str::<Value>(&output.stdout)
                    .ok()
                    .and_then(|v| v["message"].as_str().map(String::from))
                    .unwrap_or_default();
                self.dossier.gap(
                    "Bukti REA",
                    format!("`rea {}` gagal. {}", args.join(" "), reason.chars().take(200).collect::<String>()),
                    "",
                );
            }
            Err(e) => self.dossier.gap("Bukti REA", format!("`rea {}`: {e}", args.join(" ")), ""),
        }
    }

    fn program(&mut self, name: &str, path: &Path, kind: &str) -> Result<(), String> {
        self.stopped()?;
        let mut component = Component {
            name: name.into(),
            path: path.display().to_string(),
            kind: kind.into(),
            size: size(path),
            ..Component::default()
        };
        let work = self.work.join(format!("thin-{}", self.dossier.components.len()));
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let binary = apple::thin(path, &work);
        component.sha256 = sha256(&binary)?;
        let bytes = size(&binary);
        let refusal = if apple::encrypted(&binary) {
            Some("Program ini terenkripsi oleh App Store. Kodenya tidak bisa dibaca dari berkas ini.".to_string())
        } else if self.job.mode == Mode::Cepat {
            Some("Mode Cepat tidak membongkar kode mesin.".into())
        } else if !self.tools.can_decompile() {
            Some("Ghidra atau Java belum siap.".into())
        } else if bytes > self.job.mode.largest() {
            Some(format!(
                "Ukurannya {} MB. Mode Lengkap akan membongkarnya, tetapi bisa makan waktu berjam-jam.",
                bytes >> 20
            ))
        } else {
            None
        };
        if let Some(reason) = refusal {
            self.dossier.gap(name, reason.clone(), "");
            self.dossier.loose_strings.extend(printable(&binary, 6));
            component.note = reason;
            self.dossier.components.push(component);
            return Ok(());
        }
        let limits = self.job.mode.limits();
        let report = &mut *self.job.report;
        let result = ghidra::export(&self.tools, &binary, &component.sha256, &limits, self.job.cancel, |p| {
            report(match p {
                Progress::Analyzing => Event {
                    stage: "Membongkar kode".into(),
                    detail: format!("{name}: mempelajari program"),
                    done: 0,
                    total: 0,
                },
                Progress::Decompiling { done, total } => Event {
                    stage: "Membongkar kode".into(),
                    detail: format!("{name}: menulis ulang fungsi"),
                    done,
                    total,
                },
            });
        });
        match result {
            Ok(export) => {
                let meta = export.meta.clone();
                if meta.selected < meta.functions {
                    self.dossier.gap(
                        name,
                        format!(
                            "{} dari {} fungsi tidak dibongkar karena batas mode ini.",
                            meta.functions - meta.selected,
                            meta.functions
                        ),
                        "Pakai mode Lengkap. Fungsi yang punya nama selalu didahulukan.",
                    );
                }
                if meta.analysis_timed_out {
                    self.dossier.gap(
                        name,
                        "Waktu analisis habis, jadi sebagian fungsi mungkin tidak ditemukan.",
                        "Pakai mode Lengkap.",
                    );
                }
                component.note = format!(
                    "{} fungsi, {} berhasil, {} gagal, {}",
                    meta.functions, meta.decompiled, meta.failed, meta.language
                );
                component.analyzed = true;
                let mut program = native::build(name, export);
                self.dossier.functions.append(&mut program.functions);
                self.dossier.loose_strings.append(&mut program.loose_strings);
            }
            Err(e) if e == CANCELLED => return Err(e),
            Err(e) => {
                self.dossier.gap(name, format!("Kode tidak berhasil dibongkar: {e}"), "");
                self.dossier.loose_strings.extend(printable(&binary, 6));
                component.note = "gagal dibongkar".into();
            }
        }
        self.dossier.components.push(component);
        Ok(())
    }

    fn bundle(&mut self, path: &Path) -> Result<(), String> {
        let programs = apple::read(path, self.job.mode == Mode::Lengkap, &mut self.dossier)?;
        self.dossier.overview.sha256 = sha256(&programs[0].path)?;
        let resources = if path.join("Contents/Resources").is_dir() {
            path.join("Contents/Resources")
        } else {
            path.to_path_buf()
        };
        let archive = resources.join("app.asar");
        if archive.is_file() {
            self.say("Membaca JavaScript", "app.asar");
            js::read_asar(&archive, &mut self.dossier)?;
        } else if resources.join("app/package.json").is_file() {
            self.web(&resources.join("app"));
        }
        if resources.join("main.jsbundle").is_file() {
            self.react_native(&resources.join("main.jsbundle"));
        }
        if self.dossier.overview.technology.iter().any(|t| t == "Flutter") {
            self.dossier.gap(
                "Kode Dart",
                "Kode Dart sudah menjadi kode mesin tanpa nama. Hanya teksnya yang terbaca.",
                "Lihat `data/teks-lepas.json`.",
            );
            for candidate in [
                path.join("Contents/Frameworks/App.framework/App"),
                path.join("Frameworks/App.framework/App"),
            ] {
                self.dossier.loose_strings.extend(printable(&candidate, 5));
            }
        }
        let has_nib = WalkDir::new(path)
            .into_iter()
            .flatten()
            .any(|e| matches!(extension(e.path()).as_str(), "nib" | "storyboardc"));
        if has_nib {
            self.rea("antarmuka.json", &["decode-interface-builder"], path, 300);
        }
        if programs[0].wanted {
            self.rea("kelas-native.json", &["inspect-native-dispatch-metadata"], &programs[0].path, 120);
        }
        for p in programs {
            if p.wanted {
                self.program(&p.name, &p.path, p.kind)?;
            } else {
                self.dossier.components.push(Component {
                    size: size(&p.path),
                    path: p.path.display().to_string(),
                    name: p.name,
                    kind: p.kind.into(),
                    note: p.note,
                    ..Component::default()
                });
            }
        }
        Ok(())
    }

    fn folder(&mut self, path: &Path) -> Result<(), String> {
        if !path.join("package.json").is_file() && !path.join("index.html").is_file() {
            return Err("Folder ini bukan aplikasi. Pilih .app, APK, atau folder web yang punya package.json atau index.html.".into());
        }
        self.dossier.overview.kind = "Aplikasi web".into();
        self.web(path);
        Ok(())
    }

    fn web(&mut self, root: &Path) {
        self.say("Membaca JavaScript", root.file_name().unwrap_or_default().to_string_lossy());
        let mut files = Vec::new();
        for entry in WalkDir::new(root)
            .into_iter()
            .filter_entry(|e| e.file_name() != "node_modules" && e.file_name() != ".git")
            .flatten()
        {
            let kind = extension(entry.path());
            if matches!(
                kind.as_str(),
                "js" | "mjs" | "cjs" | "html" | "map" | "ts" | "tsx" | "jsx" | "vue" | "svelte"
            ) && size(entry.path()) < 40 << 20
            {
                if let Ok(raw) = fs::read(entry.path()) {
                    let name = entry.path().strip_prefix(root).unwrap_or(entry.path()).to_string_lossy().into_owned();
                    files.push((name, String::from_utf8_lossy(&raw).into_owned()));
                }
            }
        }
        js::read_files(files, &mut self.dossier);
    }

    fn react_native(&mut self, bundle: &Path) {
        let raw = fs::read(bundle).unwrap_or_default();
        self.dossier.overview.technology.push("React Native".into());
        if raw.starts_with(&[0xc6, 0x1f, 0xbc, 0x03]) {
            self.dossier.gap(
                "JavaScript",
                "Bundel React Native sudah menjadi bytecode Hermes. Hanya teksnya yang terbaca.",
                "Lihat `data/teks-lepas.json`.",
            );
            self.dossier.loose_strings.extend(printable(bundle, 5));
        } else {
            js::read_files(
                vec![("index.bundle.js".into(), String::from_utf8_lossy(&raw).into_owned())],
                &mut self.dossier,
            );
        }
    }

    fn unzip(&mut self, archive: &Path, keep: impl Fn(&str) -> bool) -> Result<PathBuf, String> {
        let root = self.work.join("isi");
        let broken = |e: String| format!("Arsip tidak terbaca: {e}");
        let mut zip = zip::ZipArchive::new(File::open(archive).map_err(|e| broken(e.to_string()))?).map_err(|e| broken(e.to_string()))?;
        for i in 0..zip.len() {
            self.stopped()?;
            let mut entry = zip.by_index(i).map_err(|e| broken(e.to_string()))?;
            let Some(name) = entry.enclosed_name() else { continue };
            if entry.is_dir() || !keep(&name.to_string_lossy()) {
                continue;
            }
            let target = root.join(name);
            fs::create_dir_all(target.parent().unwrap_or(&root)).map_err(|e| e.to_string())?;
            let mut file = File::create(&target).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut file).map_err(|e| broken(e.to_string()))?;
            file.flush().map_err(|e| e.to_string())?;
        }
        Ok(root)
    }

    fn ipa(&mut self, path: &Path) -> Result<(), String> {
        self.say("Membuka", "IPA");
        let root = self.unzip(path, |n| n.starts_with("Payload/"))?;
        let app = fs::read_dir(root.join("Payload"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| extension(p) == "app")
            .ok_or("IPA ini tidak berisi aplikasi.")?;
        self.bundle(&app)
    }

    fn split_apk(&mut self, path: &Path) -> Result<(), String> {
        self.say("Membuka", "Paket APK terpisah");
        let root = self.unzip(path, |n| n.ends_with(".apk"))?;
        let mut parts: Vec<PathBuf> = WalkDir::new(&root)
            .into_iter()
            .flatten()
            .map(|e| e.into_path())
            .filter(|p| extension(p) == "apk")
            .collect();
        parts.sort_by_key(|p| (p.file_name().is_none_or(|n| n != "base.apk"), std::cmp::Reverse(size(p))));
        let base = parts.first().cloned().ok_or("Tidak ada APK di dalam paket ini.")?;
        let native = parts.iter().find(|p| p.to_string_lossy().contains("arm64")).cloned();
        self.apk(&base, native.as_deref())
    }

    fn apk(&mut self, path: &Path, split: Option<&Path>) -> Result<(), String> {
        self.dossier.overview.kind = "Aplikasi Android".into();
        self.dossier.overview.sha256 = sha256(path)?;
        let apktool = self.tools.apktool.clone().ok_or("apktool belum terpasang, jadi APK belum bisa dibaca.")?;
        if !starts_as_zip(path) {
            return Err("Berkas ini bukan APK yang utuh. Unduhannya mungkin terputus, coba ambil lagi.".into());
        }
        self.say("Membuka APK", "Mengurai kode, manifest, dan tata letak");
        let root = self.work.join("apk");
        let mut command = Command::new(apktool);
        command.args(["d", "-q", "-f", "-o"]).arg(&root).arg(path).envs(self.tools.environment());
        let output = tools::run(command, Duration::from_secs(900), self.job.cancel, |_| {})?;
        if !root.join("AndroidManifest.xml").is_file() {
            return Err(format!(
                "APK ini rusak atau dilindungi, jadi isinya tidak bisa dibaca. Kata apktool: {}",
                complaint(&output.stderr)
            ));
        }
        if !output.success {
            self.dossier.gap(
                "APK",
                format!("apktool melaporkan masalah: {}", complaint(&output.stderr)),
                "Sebagian isi mungkin hilang.",
            );
        }
        self.say("Membaca kode Android", "Kelas, layar, dan alur");
        android::read(&root, &mut self.dossier)?;
        let mut libraries = root.join("lib/arm64-v8a");
        if let Some(split) = split {
            let extracted = self.unzip(split, |n| n.starts_with("lib/"))?;
            libraries = extracted.join("lib/arm64-v8a");
        }
        if !libraries.is_dir() {
            libraries = fs::read_dir(root.join("lib"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .next()
                .unwrap_or(libraries);
        }
        let bundle = root.join("assets/index.android.bundle");
        if bundle.is_file() {
            self.react_native(&bundle);
        }
        for folder in ["assets/public", "assets/www"] {
            if root.join(folder).is_dir() {
                self.dossier.overview.technology.push("Aplikasi web di dalam APK".into());
                self.web(&root.join(folder));
            }
        }
        let mut found: Vec<PathBuf> = fs::read_dir(&libraries)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| extension(p) == "so")
            .collect();
        found.sort();
        let metadata = root.join("assets/bin/Data/Managed/Metadata/global-metadata.dat");
        if metadata.is_file() {
            self.dossier.overview.technology.push("Unity (IL2CPP)".into());
            self.rea("il2cpp.json", &["inspect-il2cpp-metadata"], &metadata, 300);
            self.dossier.gap(
                "Kode C# Unity",
                "Nama kelas dan metode ada di `bukti/il2cpp.json`, tetapi belum disambungkan ke pseudocode libil2cpp.so.",
                "",
            );
        }
        for library in found {
            let name = library.file_name().unwrap_or_default().to_string_lossy().into_owned();
            match name.as_str() {
                "libapp.so" => {
                    self.dossier.overview.technology.push("Flutter".into());
                    self.dossier.gap(
                        "Kode Dart",
                        "Kode Dart sudah menjadi kode mesin tanpa nama. Hanya teksnya yang terbaca.",
                        "Lihat `data/teks-lepas.json`.",
                    );
                    self.dossier.loose_strings.extend(printable(&library, 5));
                }
                _ if known_library(&name) && self.job.mode != Mode::Lengkap => {
                    self.dossier.components.push(Component {
                        size: size(&library),
                        name,
                        kind: "pustaka native".into(),
                        note: "Pustaka umum, dilewati.".into(),
                        ..Component::default()
                    });
                }
                _ => self.program(&name, &library, "pustaka native")?,
            }
        }
        if self.dossier.overview.technology.is_empty() {
            self.dossier.overview.technology.push("Android (Java/Kotlin)".into());
        }
        Ok(())
    }
}

fn is_symbol(text: &str) -> bool {
    text.contains("$s")
        || text.starts_with("_symbolic")
        || text.starts_with("_OBJC_")
        || text.starts_with("__")
        || !text.contains(' ') && (text.len() > 120 || text.starts_with("_swift_") || text.starts_with("_objc_"))
}

fn known_library(name: &str) -> bool {
    [
        "libc++_shared",
        "libffmpeg",
        "libgav1",
        "libav",
        "libsw",
        "libflutter",
        "libunity",
        "libil2cpp",
        "libmain.so",
        "libhermes",
        "libjsc",
        "libreact",
        "libfbjni",
        "libssl",
        "libcrypto",
        "libsqlite",
        "libopus",
        "libvpx",
        "libwebp",
        "libpng",
        "libjpeg",
        "libcrashlytics",
        "libdatastore",
        "libandroidx",
        "libpdfium",
        "libtensorflow",
        "libmmkv",
        "libexoplayer",
        "libimagepipeline",
        "libglog",
        "libfolly",
        "libyoga",
        "libwebrtc",
        "libjingle",
        "libvlc",
    ]
    .iter()
    .any(|k| name.starts_with(k))
}

fn size(path: &Path) -> u64 {
    if path.is_file() {
        return path.metadata().map_or(0, |m| m.len());
    }
    WalkDir::new(path)
        .into_iter()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftovers_of_dead_runs_are_swept() {
        let work = std::env::temp_dir().join(format!("rea-sweep-{}", std::process::id()));
        let mine = work.join(format!("job-{}-1", std::process::id()));
        let dead = work.join("job-2147483646-1");
        let other = work.join("catatan");
        for folder in [&mine, &dead, &other] {
            fs::create_dir_all(folder).unwrap();
        }
        sweep(&work);
        assert!(mine.exists() && other.exists() && !dead.exists());
        fs::remove_dir_all(work).unwrap();
    }

    #[test]
    fn complaints_skip_the_stack_trace() {
        assert_eq!(complaint("\n  Error: rusak\n\tat brut.apktool.Main\n"), "Error: rusak");
        assert_eq!(complaint(""), "tidak ada keterangan");
    }
}
