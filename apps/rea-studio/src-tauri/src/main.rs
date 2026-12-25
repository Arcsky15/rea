use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use objc2_foundation::{NSFileManager, NSString, NSURL};
use rea_studio_core::package::{self, Code, Entry, Hit, Package, View};
use rea_studio_core::pipeline::{self, Event, Job, Mode};
use rea_studio_core::tools::{self, Tools};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};

#[derive(Default)]
struct Studio {
    running: AtomicBool,
    cancel: AtomicBool,
    package: Mutex<Option<Package>>,
    handed: Mutex<Option<PathBuf>>,
    trashed: Mutex<Vec<(PathBuf, PathBuf)>>,
}

impl Studio {
    fn with<T>(&self, act: impl FnOnce(&Package) -> Result<T, String>) -> Result<T, String> {
        let guard = self.package.lock().map_err(|_| "Hasil sedang tidak bisa dibaca.".to_string())?;
        act(guard.as_ref().ok_or("Belum ada hasil yang dibuka.")?)
    }
}

#[tauri::command(async)]
fn alat() -> Value {
    let found = Tools::detect();
    json!({ "siap": found.can_decompile(), "rincian": found })
}

#[tauri::command(async)]
fn riwayat() -> Vec<Entry> {
    package::history(&pipeline::default_output())
}

#[tauri::command]
fn mulai(app: AppHandle, studio: State<Studio>, berkas: PathBuf, mode: Mode) -> Result<(), String> {
    if !berkas.exists() {
        return Err(format!("Tidak ditemukan: {}", berkas.display()));
    }
    if studio.running.swap(true, Ordering::SeqCst) {
        return Err("Masih ada pembongkaran yang berjalan.".into());
    }
    studio.cancel.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        let studio = app.state::<Studio>();
        let mut shown = (String::new(), Instant::now());
        let mut report = |event: Event| {
            let fresh = event.stage != shown.0;
            if fresh || event.done == event.total || shown.1.elapsed() > Duration::from_millis(120) {
                shown = (event.stage.clone(), Instant::now());
                let _ = app.emit("kemajuan", event);
            }
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut job = Job {
                mode,
                output: pipeline::default_output(),
                cancel: &studio.cancel,
                report: &mut report,
            };
            pipeline::analyze(&berkas, &mut job)
        }))
        .unwrap_or_else(|_| Err("Terjadi kesalahan di dalam REA Studio. Berkas ini belum bisa dibongkar.".into()));
        studio.running.store(false, Ordering::SeqCst);
        let _ = match result {
            Ok(folder) => app.emit("selesai", folder),
            Err(e) if e == tools::CANCELLED => app.emit("dibatalkan", ()),
            Err(e) => app.emit("gagal", e),
        };
    });
    Ok(())
}

#[tauri::command]
fn titipan(studio: State<Studio>) -> Option<PathBuf> {
    studio.handed.lock().ok()?.take()
}

#[tauri::command]
fn batalkan(studio: State<Studio>) {
    studio.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command(async)]
fn buka(studio: State<Studio>, folder: PathBuf) -> Result<View, String> {
    let (package, view) = Package::open(&pipeline::default_output(), &folder)?;
    *studio.package.lock().map_err(|_| "Hasil sedang tidak bisa dibaca.".to_string())? = Some(package);
    Ok(view)
}

fn to_trash(path: &Path) -> Result<PathBuf, String> {
    let text = path.to_str().ok_or("Nama folder ini tidak bisa dibaca.")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(text));
    let mut landed = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut landed))
        .map_err(|e| format!("Tidak bisa dipindahkan ke Trash: {}", e.localizedDescription()))?;
    landed
        .and_then(|url| url.path())
        .map(|p| PathBuf::from(p.to_string()))
        .ok_or("Sudah masuk Trash, tapi letaknya tidak diketahui.".into())
}

#[tauri::command(async)]
fn hapus(studio: State<Studio>, folder: PathBuf) -> Result<(), String> {
    let root = pipeline::default_output();
    let items = package::removable(&root, &folder)?;
    let mut trashed = studio.trashed.lock().map_err(|_| "Hasil sedang tidak bisa dihapus.".to_string())?;
    trashed.clear();
    for item in &items {
        let landed = to_trash(item)?;
        trashed.push((item.clone(), landed));
    }
    package::drop_empty(&root, &items[0]);
    if let Ok(mut open) = studio.package.lock() {
        if open.as_ref().is_some_and(|p| p.folder == items[0]) {
            *open = None;
        }
    }
    Ok(())
}

#[tauri::command(async)]
fn urungkan(studio: State<Studio>) -> Result<(), String> {
    let mut trashed = studio.trashed.lock().map_err(|_| "Hasil sedang tidak bisa dikembalikan.".to_string())?;
    if trashed.is_empty() {
        return Err("Tidak ada yang bisa dikembalikan.".into());
    }
    if trashed.iter().any(|(home, landed)| home.exists() || !landed.exists()) {
        return Err("Hasil ini sudah tidak ada di Trash.".into());
    }
    for (home, landed) in trashed.drain(..) {
        if let Some(parent) = home.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&landed, &home).map_err(|e| format!("Tidak bisa dikembalikan, tapi masih ada di Trash: {e}"))?;
    }
    Ok(())
}

#[tauri::command(async)]
fn cari(studio: State<Studio>, kata: String) -> Result<Vec<Hit>, String> {
    studio.with(|p| Ok(p.find(&kata, 300)))
}

#[tauri::command(async)]
fn kode(studio: State<Studio>, id: String) -> Result<Code, String> {
    studio.with(|p| p.code(&id))
}

fn copy(text: &str) -> Result<(), String> {
    let mut child = Command::new("/usr/bin/pbcopy")
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut input = child.stdin.take().ok_or("Papan klip tidak bisa dipakai.")?;
    input.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    drop(input);
    let status = child.wait().map_err(|e| e.to_string())?;
    status.success().then_some(()).ok_or("Papan klip tidak bisa dipakai.".into())
}

#[tauri::command(async)]
fn salin(teks: String) -> Result<(), String> {
    copy(&teks)
}

#[tauri::command(async)]
fn serahkan(studio: State<Studio>, cara: String) -> Result<String, String> {
    match cara.as_str() {
        "perintah" => {
            copy(&studio.with(|p| Ok(p.prompt()))?)?;
            Ok("Perintah tersalin. Tempel di Claude Code atau AI lain yang bisa membuka folder di Mac ini.".into())
        }
        "isi" => {
            let text = studio.with(|p| p.digest())?;
            copy(&text)?;
            Ok(format!(
                "Ringkasan, tampilan, dan alur tersalin (±{} ribu token). Tempel di obrolan AI mana pun.",
                (text.len() / 4).div_ceil(1000)
            ))
        }
        "zip" => {
            let folder = studio.with(|p| Ok(p.folder.clone()))?;
            let mut zip = folder.clone().into_os_string();
            zip.push(".zip");
            let zip = PathBuf::from(zip);
            let done = Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--norsrc", "--keepParent"])
                .arg(&folder)
                .arg(&zip)
                .status();
            if !done.is_ok_and(|s| s.success()) {
                return Err("Berkas ZIP gagal dibuat. Periksa sisa ruang penyimpanan.".into());
            }
            reveal(&zip)?;
            Ok("Berkas ZIP dibuat di samping folder hasil. Seret ke obrolan AI.".into())
        }
        _ => Err("Cara ini tidak dikenal.".into()),
    }
}

fn reveal(path: &Path) -> Result<(), String> {
    let status = Command::new("/usr/bin/open").arg("-R").arg(path).status().map_err(|e| e.to_string())?;
    status.success().then_some(()).ok_or("Finder tidak bisa membuka folder ini.".into())
}

#[tauri::command(async)]
fn tampilkan(studio: State<Studio>) -> Result<(), String> {
    reveal(&studio.with(|p| Ok(p.folder.join("MULAI_DI_SINI.md")))?)
}

fn icon_file(app: &Path) -> Option<PathBuf> {
    let info: HashMap<String, plist::Value> = plist::from_file(app.join("Contents/Info.plist")).ok()?;
    let name = info.get("CFBundleIconFile")?.as_string()?;
    let mut path = app.join("Contents/Resources").join(Path::new(name).file_name()?);
    if path.extension().is_none_or(|e| e != "icns") {
        path = PathBuf::from(format!("{}.icns", path.display()));
    }
    path.is_file().then_some(path)
}

#[tauri::command(async)]
fn ikon(berkas: PathBuf) -> Option<Vec<u8>> {
    let source = icon_file(&berkas)?;
    let folder = tools::data_dir().join("ikon");
    std::fs::create_dir_all(&folder).ok()?;
    let target = folder.join(format!("{}.png", pipeline::sha256(&source).ok()?));
    if !target.is_file() {
        let done = Command::new("/usr/bin/sips")
            .args(["-s", "format", "png", "-Z", "96"])
            .arg(&source)
            .arg("--out")
            .arg(&target)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !done.is_ok_and(|s| s.success()) {
            return None;
        }
    }
    std::fs::read(target).ok()
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Studio::default())
        .invoke_handler(tauri::generate_handler![
            alat, riwayat, mulai, titipan, batalkan, buka, hapus, urungkan, cari, kode, salin, serahkan, tampilkan, ikon
        ])
        .build(tauri::generate_context!())
        .expect("REA Studio tidak bisa dibuka");
    app.run(|handle, event| match event {
        RunEvent::Opened { urls } => {
            let Some(path) = urls.iter().rev().find_map(|u| u.to_file_path().ok()) else {
                return;
            };
            if let Ok(mut handed) = handle.state::<Studio>().handed.lock() {
                *handed = Some(path);
            }
            let _ = handle.emit("titipan", ());
        }
        RunEvent::Exit => {
            let studio = handle.state::<Studio>();
            studio.cancel.store(true, Ordering::SeqCst);
            let started = Instant::now();
            while studio.running.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(6) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        _ => {}
    });
}
