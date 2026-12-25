use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use plist::Value;
use walkdir::WalkDir;

use crate::model::Dossier;

pub struct Program {
    pub name: String,
    pub path: PathBuf,
    pub kind: &'static str,
    pub wanted: bool,
    pub note: String,
}

fn command(program: &str, args: &[&str], path: &Path) -> String {
    Command::new(program)
        .args(args)
        .arg(path)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn info_path(bundle: &Path) -> PathBuf {
    [
        bundle.join("Contents/Info.plist"),
        bundle.join("Info.plist"),
        bundle.join("Resources/Info.plist"),
        bundle.join("Versions/Current/Resources/Info.plist"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .unwrap_or_else(|| bundle.join("Contents/Info.plist"))
}

fn text(info: &plist::Dictionary, key: &str) -> String {
    info.get(key).and_then(Value::as_string).unwrap_or("").into()
}

fn executable(bundle: &Path) -> Option<(String, PathBuf, String)> {
    let info = Value::from_file(info_path(bundle)).ok()?;
    let info = info.as_dictionary()?;
    let name = text(info, "CFBundleExecutable");
    let path = [
        bundle.join("Contents/MacOS").join(&name),
        bundle.join(&name),
        bundle.join("Versions/Current").join(&name),
    ]
    .into_iter()
    .find(|p| p.is_file())?;
    Some((name, path, text(info, "CFBundleIdentifier")))
}

pub fn read(bundle: &Path, everything: bool, dossier: &mut Dossier) -> Result<Vec<Program>, String> {
    let info = Value::from_file(info_path(bundle)).map_err(|e| format!("Info.plist tidak terbaca: {e}"))?;
    let info = info.as_dictionary().ok_or("Info.plist kosong.")?;
    let (name, main, identifier) = executable(bundle).ok_or("Program utama di dalam aplikasi tidak ditemukan.")?;
    let o = &mut dossier.overview;
    o.name = [text(info, "CFBundleDisplayName"), text(info, "CFBundleName"), name.clone()]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or_default();
    o.identifier = identifier.clone();
    o.version = text(info, "CFBundleShortVersionString");
    let ios = info.contains_key("UIDeviceFamily") && !bundle.join("Contents").is_dir();
    o.kind = if ios { "Aplikasi iOS" } else { "Aplikasi macOS" }.into();
    for (key, label) in [
        ("LSMinimumSystemVersion", "macOS minimum"),
        ("MinimumOSVersion", "iOS minimum"),
        ("LSApplicationCategoryType", "Kategori"),
    ] {
        dossier.fact(label, text(info, key));
    }
    if info
        .get("LSUIElement")
        .is_some_and(|v| v.as_boolean() == Some(true) || v.as_string() == Some("1"))
    {
        dossier.fact("Perilaku", "Berjalan tanpa ikon Dock, biasanya di bilah menu");
    }
    for (key, value) in info {
        if key.ends_with("UsageDescription") {
            dossier.fact("Izin yang diminta", format!("{key}: {}", value.as_string().unwrap_or("")));
        }
    }
    for entry in info.get("CFBundleURLTypes").and_then(Value::as_array).into_iter().flatten() {
        let schemes = entry.as_dictionary().and_then(|d| d.get("CFBundleURLSchemes")).and_then(Value::as_array);
        for scheme in schemes.into_iter().flatten().filter_map(Value::as_string) {
            dossier.fact("Skema tautan yang dibuka", format!("{scheme}://"));
        }
    }
    for entry in info.get("CFBundleDocumentTypes").and_then(Value::as_array).into_iter().flatten() {
        if let Some(name) = entry.as_dictionary().map(|d| text(d, "CFBundleTypeName")) {
            dossier.fact("Jenis berkas yang dibuka", name);
        }
    }
    let rights = command("/usr/bin/codesign", &["-d", "--entitlements", "-", "--xml"], bundle);
    if let Ok(Value::Dictionary(rights)) = Value::from_reader_xml(rights.as_bytes()) {
        for (key, value) in rights {
            let shown = match value {
                Value::Boolean(b) => b.to_string(),
                Value::String(s) => s,
                Value::Array(a) => a.iter().filter_map(Value::as_string).collect::<Vec<_>>().join(", "),
                _ => String::new(),
            };
            dossier.fact("Hak akses (entitlement)", format!("{key} = {shown}"));
        }
    }
    let linked = command("/usr/bin/otool", &["-L"], &main);
    for line in linked.lines().skip(1) {
        let path = line.trim().split(" (").next().unwrap_or("");
        let library = path.rsplit('/').next().unwrap_or(path);
        if path.contains(".framework/") {
            dossier.fact("Framework yang dipakai", library);
        }
    }
    let frameworks = bundle.join(if ios { "Frameworks" } else { "Contents/Frameworks" });
    let has = |name: &str| frameworks.join(name).exists();
    let links = |name: &str| linked.contains(&format!("/{name}.framework/"));
    let mut runtime = "";
    for (found, label, note) in [
        (
            has("Electron Framework.framework"),
            "Electron",
            "Program ini hanya mesin Electron. Kode aplikasinya ada di JavaScript.",
        ),
        (has("FlutterMacOS.framework") || has("Flutter.framework"), "Flutter", ""),
        (
            has("UnityPlayer.dylib") || has("UnityFramework.framework") || frameworks.join("GameAssembly.dylib").exists(),
            "Unity",
            "",
        ),
        (has("QtCore.framework"), "Qt", ""),
        (links("SwiftUI") || links("SwiftUICore"), "SwiftUI", ""),
        (links("AppKit") || links("Cocoa"), "AppKit", ""),
        (links("UIKit"), "UIKit", ""),
        (linked.contains("libswiftCore"), "Swift", ""),
    ] {
        if found {
            dossier.overview.technology.push(label.into());
            if !note.is_empty() {
                runtime = note;
            }
        }
    }
    let mut programs = vec![Program {
        name,
        path: main,
        kind: "program utama",
        wanted: runtime.is_empty(),
        note: runtime.into(),
    }];
    let family = identifier.split('.').take(2).collect::<Vec<_>>().join(".");
    let contents = if ios { bundle.to_path_buf() } else { bundle.join("Contents") };
    for entry in WalkDir::new(&contents).max_depth(5).follow_links(false).into_iter().flatten() {
        let path = entry.path();
        let kind = match path.extension().and_then(|e| e.to_str()) {
            Some("appex") => "ekstensi",
            Some("xpc") => "layanan latar belakang",
            Some("app") => "aplikasi pembantu",
            Some("framework") => "framework",
            _ => continue,
        };
        let Some((name, program, id)) = executable(path) else { continue };
        if programs.iter().any(|p| p.path == program) {
            continue;
        }
        let own = !family.is_empty() && id.starts_with(&family);
        let wanted = runtime.is_empty() && (kind == "ekstensi" || own || everything);
        let note = if wanted {
            String::new()
        } else if !runtime.is_empty() {
            "Bagian dari mesin Electron.".into()
        } else {
            "Milik pihak lain, dilewati. Mode Lengkap akan membongkarnya.".into()
        };
        programs.push(Program {
            name,
            path: program,
            kind,
            wanted,
            note,
        });
    }
    localized(&contents, dossier);
    Ok(programs)
}

fn localized(contents: &Path, dossier: &mut Dossier) {
    let root = if contents.join("Resources").is_dir() {
        contents.join("Resources")
    } else {
        contents.to_path_buf()
    };
    for language in ["id", "en", "Base", "en-US", "en-GB", "English"] {
        let folder = root.join(format!("{language}.lproj"));
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if !file.ends_with(".strings") {
                continue;
            }
            let json = command("/usr/bin/plutil", &["-convert", "json", "-r", "-o", "-"], &entry.path());
            if json.starts_with('{') {
                dossier.sources.push((format!("teks/{language}/{file}.json"), json));
            }
        }
    }
    let table = root.join("Localizable.loctable");
    if table.is_file() {
        let json = command("/usr/bin/plutil", &["-convert", "json", "-r", "-o", "-"], &table);
        if json.starts_with('{') {
            dossier.sources.push(("teks/Localizable.loctable.json".into(), json));
        }
    }
}

pub fn thin(path: &Path, work: &Path) -> PathBuf {
    let archs = command("/usr/bin/lipo", &["-archs"], path);
    let archs: Vec<&str> = archs.split_whitespace().collect();
    if archs.len() < 2 {
        return path.to_path_buf();
    }
    let arch = ["arm64", "arm64e", "x86_64"].into_iter().find(|a| archs.contains(a)).unwrap_or(archs[0]);
    let target = work.join(path.file_name().unwrap_or_default());
    let done = Command::new("/usr/bin/lipo")
        .arg(path)
        .args(["-thin", arch, "-output"])
        .arg(&target)
        .status()
        .is_ok_and(|s| s.success());
    if done {
        target
    } else {
        path.to_path_buf()
    }
}

pub fn encrypted(path: &Path) -> bool {
    command("/usr/bin/otool", &["-l"], path)
        .lines()
        .any(|l| l.trim().starts_with("cryptid") && !l.trim().ends_with(" 0"))
}
