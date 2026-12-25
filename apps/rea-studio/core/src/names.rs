use std::collections::{BTreeMap, HashMap, HashSet};

use regex::Regex;

use crate::tools;

pub const LONGEST_NAME: usize = 100;

const GENERATED: [&str; 38] = [
    "lazy protocol witness table",
    "type metadata",
    "demangling cache variable",
    "outlined ",
    "assignWithCopy",
    "assignWithTake",
    "initializeWithCopy",
    "initializeWithTake",
    "initializeBufferWithCopyOfBuffer",
    "getEnumTag",
    "storeEnumTag",
    "destructiveProjectEnumData",
    "destructiveInjectEnumTag",
    "destroy for ",
    "associated type witness table",
    "associated type descriptor",
    "protocol witness for ",
    "base witness table",
    "key path ",
    "method lookup function",
    "metaclass",
    "nominal type descriptor",
    "reflection metadata",
    "full type metadata",
    "instantiation function",
    "ObjC resilient class stub",
    "symbolic reference",
    "coroutine continuation",
    "block_copy_helper",
    "block_destroy_helper",
    "_block_copy_helper",
    "_block_destroy_helper",
    "__swift_",
    "___swift_",
    "__clang_call_terminate",
    "__os_log_helper",
    "_objc_msgSend$",
    "init_have_lse_atomics",
];

const WRAPPERS: [&str; 9] = [
    "partial apply forwarder for ",
    "partial apply for ",
    "specialized ",
    "merged ",
    "@objc ",
    "@nonobjc ",
    "dispatch thunk of ",
    "thunk for ",
    "async function pointer to ",
];

const LIBRARY_ROOTS: [&str; 12] = [
    "std",
    "boost",
    "__gnu_cxx",
    "__cxxabiv1",
    "fmt",
    "absl",
    "google",
    "core",
    "alloc",
    "tokio",
    "runtime",
    "__cxx11",
];

pub struct Names {
    readable: HashMap<String, String>,
    handlers: HashSet<String>,
}

pub struct Parsed {
    pub canonical: String,
    pub owner: String,
    pub generated: bool,
    pub thunk: bool,
}

impl Names {
    pub fn build(symbols: impl Iterator<Item = String>) -> Self {
        let mut unique: Vec<String> = symbols.filter(|s| is_swift(s)).collect::<HashSet<_>>().into_iter().collect();
        unique.sort();
        let readable: HashMap<String, String> = tools::swift_demangle(&unique, true)
            .map(|names| unique.into_iter().zip(names).map(mark_shared).collect())
            .unwrap_or_default();
        let closures: Vec<String> = readable
            .iter()
            .filter(|(_, name)| name.contains("closure #"))
            .map(|(symbol, _)| symbol.clone())
            .collect();
        let handlers = tools::swift_demangle(&closures, false)
            .map(|full| {
                closures
                    .into_iter()
                    .zip(full)
                    .filter(|(_, name)| returns_nothing(name))
                    .map(|(symbol, _)| symbol)
                    .collect()
            })
            .unwrap_or_default();
        Names { readable, handlers }
    }

    pub fn is_handler(&self, symbol: &str) -> bool {
        self.handlers.contains(symbol)
    }

    pub fn readable(&self, symbol: &str) -> String {
        self.readable.get(symbol).cloned().unwrap_or_else(|| symbol.to_string())
    }
}

fn mark_shared((symbol, name): (String, String)) -> (String, String) {
    if symbol.ends_with("Tm") && !name.starts_with("merged ") {
        let name = format!("merged {name}");
        return (symbol, name);
    }
    (symbol, name)
}

fn returns_nothing(full: &str) -> bool {
    let Some(at) = full.find("closure #") else {
        return false;
    };
    let head = full[at..].split(" in ").next().unwrap_or("");
    head.ends_with("-> ()")
}

pub fn readable_symbol(names: &Names, symbol: &str) -> String {
    if is_swift(symbol) {
        names.readable(symbol)
    } else {
        symbol.to_string()
    }
}

pub fn is_swift(symbol: &str) -> bool {
    let bare = symbol.trim_start_matches('_');
    bare.starts_with("$s") || bare.starts_with("$S")
}

pub fn swift_module(symbol: &str) -> Option<String> {
    let bare = symbol.trim_start_matches('_').strip_prefix("$s")?;
    let digits: String = bare.chars().take_while(char::is_ascii_digit).collect();
    let length: usize = digits.parse().ok()?;
    bare.get(digits.len()..digits.len() + length).map(String::from)
}

pub fn split_library(name: &str) -> (String, &str) {
    match name.rfind("::") {
        Some(at) if name.starts_with('/') || name.contains(".dylib::") || name.contains(".framework/") => {
            let library = name[..at].rsplit('/').next().unwrap_or("");
            (library.trim_end_matches(".dylib").into(), &name[at + 2..])
        }
        _ => match name.split_once("::") {
            Some((space, rest)) if space.starts_with('<') || space.contains(".so") || space.to_lowercase().ends_with(".dll") => {
                (space.trim_matches(['<', '>']).into(), rest)
            }
            _ => (String::new(), name),
        },
    }
}

pub fn parse(readable: &str) -> Parsed {
    let mut rest = readable.trim();
    let mut thunk = false;
    let mut merged = false;
    if rest.starts_with('(') {
        if let Some((_, tail)) = rest.split_once("resume partial function for ") {
            rest = tail;
            thunk = true;
        }
    }
    loop {
        let before = rest;
        for wrapper in &WRAPPERS {
            if let Some(tail) = rest.strip_prefix(*wrapper) {
                rest = tail;
                thunk = true;
                merged |= *wrapper == "merged ";
            }
        }
        if rest == before {
            break;
        }
    }
    let generated = GENERATED.iter().any(|g| rest.starts_with(g)) || rest.contains(".__derived_");
    let canonical = if merged && !generated {
        format!("merged {rest}")
    } else {
        rest.to_string()
    };
    let mut subject = rest;
    while let Some(at) = subject.find(" in ") {
        let head = &subject[..at];
        if !(head.contains("closure #") || head.contains("implicit closure") || head.contains("defer #")) {
            break;
        }
        subject = &subject[at + 4..];
    }
    for prefix in [
        "static ",
        "one-time initialization function for ",
        "one-time initialization token for ",
        "variable initialization expression of ",
        "default argument ",
        "property wrapper backing initializer of ",
        "class ",
    ] {
        subject = subject.strip_prefix(prefix).unwrap_or(subject);
    }
    Parsed {
        owner: owner_of(subject),
        canonical,
        generated,
        thunk,
    }
}

fn owner_of(subject: &str) -> String {
    if let Some(rest) = subject.strip_prefix("-[").or_else(|| subject.strip_prefix("+[")) {
        return rest.split([' ', '(']).next().unwrap_or("").to_string();
    }
    let mut depth = 0i32;
    let mut dots = Vec::new();
    let mut colons = Vec::new();
    let mut end = subject.len();
    let bytes = subject.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'(' if depth == 0 && i > 0 => {
                end = i;
                break;
            }
            b'<' | b'(' | b'[' => depth += 1,
            b'>' | b')' | b']' => depth -= 1,
            b'.' if depth == 0 => dots.push(i),
            b':' if depth == 0 && bytes.get(i + 1) == Some(&b':') => colons.push(i),
            _ => {}
        }
    }
    if let Some(&at) = colons.last() {
        return subject[..at].to_string();
    }
    let tail = &subject[..end];
    let accessor = [".getter", ".setter", ".modify", ".read", ".didset", ".willset"]
        .iter()
        .any(|a| tail.ends_with(a));
    if accessor {
        dots.pop();
    }
    match dots.last() {
        Some(&at) if at > 0 => subject[..at].to_string(),
        _ => String::new(),
    }
}

pub fn member_of(canonical: &str) -> String {
    let mut subject = canonical;
    while let Some(at) = subject.find(" in ") {
        if !subject[..at].contains('#') {
            break;
        }
        subject = &subject[at + 4..];
    }
    subject.to_string()
}

pub fn is_library_owner(owner: &str) -> bool {
    let root = owner.split("::").next().unwrap_or("").trim_start_matches('<');
    owner.contains("::") && LIBRARY_ROOTS.contains(&root) || LIBRARY_ROOTS.contains(&owner)
}

pub fn shorten(name: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for c in name.chars() {
        match c {
            '<' => {
                if depth == 0 {
                    out.push('<');
                }
                depth += 1;
            }
            '>' if depth > 0 && !out.ends_with('-') => {
                depth -= 1;
                if depth == 0 {
                    out.push_str("…>");
                }
            }
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let text = if name.chars().count() <= limit { name.to_string() } else { out };
    if text.chars().count() <= limit {
        return text;
    }
    text.chars().take(limit).chain(['…']).collect()
}

pub struct Cleaner {
    tokens: Regex,
    declaration: Regex,
    noise: Regex,
    types: Regex,
}

impl Default for Cleaner {
    fn default() -> Self {
        Cleaner {
            tokens: Regex::new(r"_{1,3}s[0-9A-Za-z][0-9A-Za-z_]{3,}|_{1,2}\$s[0-9A-Za-z_]+").unwrap(),
            declaration: Regex::new(r"^\s+[A-Za-z_][\w:<>, ]*[\s*&]+\(?\*?\s*\w+\)?(\s*\[[^\]]*\])*(\s*\([^)]*\))?;$").unwrap(),
            types: Regex::new(r"^\s*(\w+ = )?(\([\w ]+\*?\))?\s*(_+swift_instantiateConcreteTypeFromMangledName\w*|«(lazy protocol witness|type metadata|outlined |demangling cache|protocol conformance|associated type)[^»]*»)\s*\(.*\);$").unwrap(),
            noise: Regex::new(r"^\s*(_+swift_(release|retain|bridgeObjectRelease|bridgeObjectRetain|endAccess|beginAccess|unknownObjectRelease|unknownObjectRetain|release_n|retain_n|bridgeObjectRelease_n|bridgeObjectRetain_n)|_+objc_(release|retain|retain_x\d+|release_x\d+|autoreleaseReturnValue|autoreleasePoolPop)|\(\*\(code \*\)PTR_+chkstk_darwin_\w+\))\s*\(.*\);$").unwrap(),
        }
    }
}

impl Cleaner {
    pub fn symbols(&self, code: &str) -> Vec<String> {
        self.tokens.find_iter(code).map(|m| restore(m.as_str())).collect()
    }

    pub fn clean(&self, code: &str, names: &Names, hidden: &mut Vec<String>) -> String {
        let mut lines = Vec::new();
        let mut pending = String::new();
        for raw in code.lines() {
            let line = raw.trim_end();
            if line.trim().is_empty() {
                if pending.is_empty() {
                    lines.push(String::new());
                }
                continue;
            }
            if pending.is_empty() {
                pending.push_str(line);
            } else {
                if !pending.ends_with(['(', '&', '*', '!']) {
                    pending.push(' ');
                }
                pending.push_str(line.trim_start());
            }
            if pending.ends_with([';', '{', '}', ':']) || pending.trim_start().starts_with("/*") && pending.ends_with("*/") {
                lines.push(std::mem::take(&mut pending));
            }
        }
        if !pending.is_empty() {
            lines.push(pending);
        }
        let mut out = String::with_capacity(code.len() / 2);
        let mut declarations = false;
        let mut opened = false;
        for line in lines {
            if !opened && line.trim() == "{" {
                opened = true;
                declarations = true;
                out.push_str("{\n");
                continue;
            }
            if !opened && line.ends_with('{') {
                opened = true;
                declarations = true;
            } else if declarations {
                if line.is_empty() || self.declaration.is_match(&line) {
                    continue;
                }
                declarations = false;
            }
            if line.is_empty() || self.noise.is_match(&line) {
                continue;
            }
            let readable = self.tokens.replace_all(&line, |c: &regex::Captures| {
                let symbol = restore(&c[0]);
                let name = names.readable(&symbol);
                if name == symbol {
                    c[0].chars().take(LONGEST_NAME).collect()
                } else {
                    format!("«{}»", shorten(&name, LONGEST_NAME))
                }
            });
            if self.types.is_match(&readable) {
                hidden.extend(readable.split('«').skip(1).filter_map(|p| p.split('»').next()).map(String::from));
                continue;
            }
            out.push_str(&readable);
            out.push('\n');
        }
        out
    }
}

fn restore(token: &str) -> String {
    if token.contains('$') {
        return token.to_string();
    }
    let bare = token.trim_start_matches('_');
    format!("_${bare}")
}

type Table = [(&'static str, &'static [&'static str])];

const EFFECTS: &Table = &[
    (
        "mengakses jaringan",
        &[
            "URLSession",
            "NSURLConnection",
            "dataTask",
            "downloadTask",
            "uploadTask",
            "CFHTTP",
            "CFNetwork",
            "_getaddrinfo",
            "_connect",
            "_recv",
            "_sendto",
            "curl_easy",
            "NWConnection",
            "NWPathMonitor",
            "WebSocket",
            "okhttp3/",
            "java/net/URL",
            "java/net/HttpURLConnection",
            "retrofit2/",
            "WinHttp",
            "InternetOpen",
            "SSL_connect",
        ],
    ),
    (
        "membuka atau menulis berkas",
        &[
            "NSFileManager",
            "FileManager",
            "_fopen",
            "_fwrite",
            "writeToFile",
            "writeToURL",
            "Data.write(",
            "contentsOf: URL",
            "contentsOfFile",
            "createDirectory",
            "removeItem",
            "java/io/File",
            "CreateFile",
            "_unlink",
            "_rename",
        ],
    ),
    (
        "membaca atau menyimpan pengaturan",
        &[
            "NSUserDefaults",
            "UserDefaults",
            "CFPreferences",
            "AppStorage",
            "SharedPreferences",
            "RegSetValue",
            "RegQueryValue",
            "setObject:forKey:",
            "stringForKey:",
            "boolForKey:",
        ],
    ),
    (
        "memakai Keychain atau kata sandi",
        &["_SecItem", "SecKeychain", "LAContext", "android/security/keystore"],
    ),
    (
        "menjalankan program lain",
        &[
            "NSTask",
            "Process.run",
            "_posix_spawn",
            "_execv",
            "_popen",
            "_system",
            "java/lang/Runtime;->exec",
            "java/lang/ProcessBuilder",
            "CreateProcess",
            "launchAndReturnError",
        ],
    ),
    (
        "membuka tautan atau aplikasi lain",
        &[
            "openURL",
            "NSWorkspace.open",
            "OpenURLAction",
            "startActivity",
            "ShellExecute",
            "openApplication",
        ],
    ),
    (
        "memakai basis data",
        &[
            "_sqlite3_",
            "SQLite",
            "NSPersistentContainer",
            "NSManagedObjectContext",
            "ModelContext",
            "androidx/room",
        ],
    ),
    (
        "mengenkripsi atau menghitung hash",
        &[
            "_CCCrypt",
            "_CC_SHA",
            "_CC_MD5",
            "CryptoKit",
            "javax/crypto",
            "MessageDigest",
            "EVP_",
            "BCrypt",
            "CCHmac",
        ],
    ),
    (
        "mengubah data JSON",
        &["JSONDecoder", "JSONEncoder", "NSJSONSerialization", "org/json/", "com/google/gson"],
    ),
    (
        "mengirim notifikasi",
        &[
            "UNUserNotificationCenter",
            "UNMutableNotificationContent",
            "NotificationManager;->notify",
            "NSUserNotification",
        ],
    ),
    ("memakai papan klip", &["NSPasteboard", "UIPasteboard", "ClipboardManager"]),
    ("membaca lokasi", &["CLLocationManager", "android/location"]),
    (
        "memakai kamera atau mikrofon",
        &["AVCaptureDevice", "AVAudioRecorder", "android/hardware/camera", "MediaRecorder"],
    ),
    (
        "merekam layar",
        &["CGWindowListCreateImage", "SCStream", "CGDisplayStream", "MediaProjection"],
    ),
    (
        "memantau atau mengirim input",
        &[
            "CGEventTap",
            "CGEventPost",
            "addGlobalMonitorForEvents",
            "AXUIElement",
            "AccessibilityService",
        ],
    ),
    ("mengatur buka otomatis saat login", &["SMAppService", "SMLoginItem", "LSSharedFileList"]),
    ("menyegarkan widget", &["WidgetCenter", "AppWidgetManager"]),
    (
        "menjadwalkan pekerjaan",
        &[
            "NSTimer",
            "Timer.scheduledTimer",
            "scheduledTimer",
            "AlarmManager",
            "androidx/work/",
            "BGTaskScheduler",
            "Task.sleep",
            "Task<>.sleep",
        ],
    ),
    (
        "memuat kode tambahan",
        &["_dlopen", "_dlsym", "loadLibrary", "DexClassLoader", "LoadLibrary", "NSBundle.load"],
    ),
    (
        "memeriksa debugger atau lingkungan",
        &["_ptrace", "_sysctlbyname", "isDebuggerConnected", "IsDebuggerPresent", "_csops"],
    ),
    (
        "memakai pembelian dalam aplikasi",
        &["SKPaymentQueue", "StoreKit", "com/android/billingclient"],
    ),
    (
        "menampilkan iklan",
        &["GADMobileAds", "com/google/android/gms/ads", "com/unity3d/ads", "com/applovin"],
    ),
    (
        "memutar media",
        &[
            "AVPlayer",
            "AVAudioPlayer",
            "androidx/media3",
            "com/google/android/exoplayer2",
            "android/media/MediaPlayer",
        ],
    ),
    ("menampilkan halaman web", &["WKWebView", "android/webkit/WebView"]),
];

pub fn effects_of<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut found: BTreeMap<usize, &str> = BTreeMap::new();
    for name in names {
        for (i, (label, markers)) in EFFECTS.iter().enumerate() {
            if !found.contains_key(&i) && markers.iter().any(|m| name.contains(m)) {
                found.insert(i, label);
            }
        }
    }
    found.into_values().map(String::from).collect()
}

const PLUMBING: [&str; 26] = [
    "swift_",
    "objc_retain",
    "objc_release",
    "objc_alloc",
    "objc_opt_",
    "objc_auto",
    "objc_msgSend",
    "objc_store",
    "objc_load",
    "objc_destroy",
    "objc_init",
    "objc_getClass",
    "objc_sync",
    "stack_chk",
    "Block_",
    "NSConcrete",
    "os_unfair",
    "dispatch_once",
    "memcpy",
    "memset",
    "memmove",
    "bzero",
    "cxa_",
    "Unwind",
    "retainAutoreleased",
    "chkstk",
];

pub fn is_plumbing(name: &str) -> bool {
    let bare = name.trim_start_matches('_');
    ["MainActor.shared", "unownedExecutor", "_AppKit_SwiftUI"]
        .iter()
        .any(|p| name.contains(p))
        || PLUMBING.iter().any(|p| bare.starts_with(p))
        || GENERATED.iter().any(|g| name.starts_with(g))
        || matches!(
            bare,
            "free"
                | "malloc"
                | "abort"
                | "operator.new"
                | "operator.delete"
                | "gxx_personality_v0"
                | "release"
                | "retain"
                | "autorelease"
                | "init"
                | "alloc"
                | "dealloc"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_survives_closures_and_thunks() {
        let p = parse("partial apply for closure #2 in closure #1 in MenuBarPopoverView.popoverHeroButton(systemName:help:action:)");
        assert_eq!(p.owner, "MenuBarPopoverView");
        assert_eq!(
            p.canonical,
            "closure #2 in closure #1 in MenuBarPopoverView.popoverHeroButton(systemName:help:action:)"
        );
        assert!(p.thunk && !p.generated);
    }

    #[test]
    fn owner_of_accessors_nested_types_and_operators() {
        assert_eq!(parse("RegionItem.CodingKeys.stringValue.getter").owner, "RegionItem.CodingKeys");
        assert_eq!(parse("static BMKGWeatherEntry.== infix(_:_:)").owner, "BMKGWeatherEntry");
        assert_eq!(parse("ns::Widget::draw(ns::Rect)").owner, "ns::Widget");
        assert_eq!(parse("-[AppDelegate(Extra) open:]").owner, "AppDelegate");
        assert_eq!(parse("main").owner, "");
    }

    #[test]
    fn async_parts_fold_into_their_function() {
        let p = parse("(1) suspend resume partial function for closure #1 in WeatherStore.refresh(force:)");
        assert_eq!(p.canonical, "closure #1 in WeatherStore.refresh(force:)");
        assert!(p.thunk);
    }

    #[test]
    fn code_shared_by_the_compiler_stays_apart_from_its_namesake() {
        let shared = parse("merged closure #3 in Panel.body.getter");
        assert_eq!(shared.canonical, "merged closure #3 in Panel.body.getter");
        assert_eq!(shared.owner, "Panel");
        assert!(parse("merged type metadata accessor for A").generated);
    }

    #[test]
    fn compiler_generated_code_is_recognised() {
        assert!(parse("outlined destroy of String").generated);
        assert!(parse("lazy protocol witness table accessor for type A and conformance A").generated);
        assert!(!parse("WeatherStore.refresh(force:)").generated);
    }

    #[test]
    fn code_loses_declarations_and_reference_counting_only() {
        let code = "void f(long param_1)\n\n{\n  long lVar1;\n  undefined8 local_40 [4];\n  \n  lVar1 = g\n                    (param_1);\n  _swift_release(lVar1);\n  if (lVar1 == 0) {\n    h();\n  }\n  return;\n}\n";
        let names = Names::build(std::iter::empty());
        assert_eq!(
            Cleaner::default().clean(code, &names, &mut Vec::new()),
            "void f(long param_1) {\n  lVar1 = g (param_1);\n  if (lVar1 == 0) {\n    h();\n  }\n  return;\n}\n"
        );
    }

    #[test]
    fn libraries_are_split_from_symbols() {
        let (lib, name) = split_library("/System/Library/Frameworks/AppKit.framework/Versions/C/AppKit::_NSApp");
        assert_eq!((lib.as_str(), name), ("AppKit", "_NSApp"));
        assert_eq!(split_library("Foo::bar").1, "Foo::bar");
    }
}
