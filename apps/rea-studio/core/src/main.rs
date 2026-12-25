use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use rea_studio_core::pipeline::{self, Job, Mode};
use rea_studio_core::tools::Tools;

const HELP: &str = "rea-studio: membongkar aplikasi menjadi paket yang mudah dibaca AI

Pemakaian:
  rea-studio <berkas atau .app> [--mode cepat|standar|lengkap] [--out FOLDER]
  rea-studio --periksa

Hasil: baris terakhir di stdout adalah folder paket. Mulai dari MULAI_DI_SINI.md.
Kemajuan ditulis ke stderr. Aplikasi yang dibongkar tidak pernah dijalankan.
";

static CANCEL: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupt(_: libc::c_int) {
    CANCEL.store(true, Ordering::Relaxed);
}

fn main() -> ExitCode {
    match run() {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Gagal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<String, String> {
    let mut target: Option<PathBuf> = None;
    let mut mode = Mode::Standar;
    let mut output = pipeline::default_output();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(HELP.trim_end().into()),
            "--periksa" => return serde_json::to_string_pretty(&Tools::detect()).map_err(|e| e.to_string()),
            "--mode" => {
                mode = match args.next().as_deref() {
                    Some("cepat") => Mode::Cepat,
                    Some("standar") => Mode::Standar,
                    Some("lengkap") => Mode::Lengkap,
                    _ => return Err("--mode harus cepat, standar, atau lengkap.".into()),
                }
            }
            "--out" => output = args.next().map(PathBuf::from).ok_or("--out butuh nama folder.")?,
            other if other.starts_with("--") => return Err(format!("Pilihan {other} tidak dikenal.\n\n{HELP}")),
            other if target.is_none() => target = Some(other.into()),
            other => return Err(format!("Terlalu banyak berkas: {other}")),
        }
    }
    let target = target.ok_or(HELP)?;
    let handler: extern "C" fn(libc::c_int) = interrupt;
    unsafe {
        libc::signal(libc::SIGINT, handler as libc::sighandler_t);
        libc::signal(libc::SIGTERM, handler as libc::sighandler_t);
    }
    let live = std::io::stderr().is_terminal();
    let mut last = String::new();
    let mut report = |e: pipeline::Event| {
        let text = if e.total > 0 {
            format!("{}: {} ({}/{})", e.stage, e.detail, e.done, e.total)
        } else {
            format!("{}: {}", e.stage, e.detail)
        };
        let key = format!("{}{}", e.stage, e.detail);
        if live || key != last {
            eprintln!("{text}");
        }
        last = key;
    };
    let mut job = Job {
        mode,
        output,
        cancel: &CANCEL,
        report: &mut report,
    };
    pipeline::analyze(&target, &mut job).map(|p| p.display().to_string())
}
