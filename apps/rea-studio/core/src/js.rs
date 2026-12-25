use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::elements::{self, Act, Part};
use crate::model::{Action, Dossier, Flow, Function, Role, Screen, Section, Step};
use crate::names;
use crate::ui::{classify, Kind};

const LARGEST: u64 = 40 << 20;
const TEXTS_PER_FILE: usize = 400;

static MODULE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*(?://#region |// )((?:\.{0,2}/)?[\w@./+-]+\.(?:tsx?|jsx?|mjs|cjs|mts|cts|vue|svelte))[ \t]*(?:\?\S*)?$").unwrap()
});
static UI_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b(children|label|placeholder|title|tooltip|description|"aria-label"|"aria-description"|alt|message|heading|subtitle|text)\s*:\s*(?:"((?:[^"\\\n]|\\.){2,200})"|'((?:[^'\\\n]|\\.){2,200})'|`([^`$\\]{2,200})`)"#).unwrap()
});
static HANDLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bipcMain\s*\.\s*(?:handle|on|once|handleOnce)\(\s*([^,\n]{1,120}?)\s*,"#).unwrap());
static INVOKE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bipcRenderer\s*\.\s*(?:invoke|send|sendSync|on)\(\s*([^,)\n]{1,120}?)\s*[,)]"#).unwrap());
static EXPOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"exposeInMainWorld\(\s*["'`]([^"'`]+)["'`]"#).unwrap());
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["'`](https?://[^"'`\s<>\\]{4,200})"#).unwrap());
static ROUTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\b(?:path|to|fullPath)\s*:\s*["'`](/[\w/$:.*-]{0,80})["'`]"#).unwrap());

const JS_EFFECTS: [(&str, &[&str]); 9] = [
    (
        "mengakses jaringan",
        &[
            "fetch(",
            "XMLHttpRequest",
            "new WebSocket(",
            "axios",
            "https.request",
            "http.request",
            "net.connect",
        ],
    ),
    (
        "membuka atau menulis berkas",
        &["readFile", "writeFile", "createWriteStream", "createReadStream", "unlinkSync", ".mkdir("],
    ),
    (
        "membaca atau menyimpan pengaturan",
        &["localStorage", "sessionStorage", "electron-store", "indexedDB"],
    ),
    ("menjalankan program lain", &["child_process", "execFile(", "spawn(", "utilityProcess"]),
    (
        "membuka tautan atau aplikasi lain",
        &["shell.openExternal", "shell.openPath", "window.open("],
    ),
    ("membuka jendela", &["new BrowserWindow(", "BrowserWindow("]),
    (
        "memakai papan klip",
        &["navigator.clipboard", "clipboard.writeText", "clipboard.readText"],
    ),
    ("mengirim notifikasi", &["new Notification("]),
    ("memakai Keychain atau kata sandi", &["safeStorage", "keytar"]),
];

static CONSTANT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\b(?:const|let|var)\s+([A-Z][A-Z0-9_]{3,})\s*=\s*["'`]([^"'`\n]{1,120})["'`]"#).unwrap());

pub struct Asar {
    file: File,
    base: u64,
    entries: BTreeMap<String, (u64, u64)>,
}

impl Asar {
    pub fn open(path: &Path) -> Result<Self, String> {
        let broken = |e: std::io::Error| format!("app.asar tidak terbaca: {e}");
        let mut file = File::open(path).map_err(broken)?;
        let mut head = [0u8; 16];
        file.read_exact(&mut head).map_err(broken)?;
        let word = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as u64;
        let (header, length) = (word(4), word(12));
        let total = file.metadata().map_err(broken)?.len();
        if header + 8 > total || length > header {
            return Err("app.asar rusak: ukuran header tidak masuk akal.".into());
        }
        let mut raw = vec![0u8; length as usize];
        file.read_exact(&mut raw).map_err(broken)?;
        let tree: Value = serde_json::from_slice(&raw).map_err(|e| format!("app.asar rusak: {e}"))?;
        let mut entries = BTreeMap::new();
        collect(&tree, "", &mut entries);
        Ok(Asar {
            file,
            base: header + 8,
            entries,
        })
    }

    pub fn read(&mut self, name: &str) -> Option<String> {
        let (offset, size) = *self.entries.get(name)?;
        self.file.seek(SeekFrom::Start(self.base + offset)).ok()?;
        let mut raw = Vec::new();
        self.file.by_ref().take(size).read_to_end(&mut raw).ok()?;
        Some(String::from_utf8_lossy(&raw).into_owned())
    }
}

fn collect(node: &Value, prefix: &str, out: &mut BTreeMap<String, (u64, u64)>) {
    let Some(files) = node["files"].as_object() else { return };
    for (name, child) in files {
        let path = format!("{prefix}{name}");
        if child["files"].is_object() {
            collect(child, &format!("{path}/"), out);
        } else if let Some(offset) = child["offset"].as_str().and_then(|o| o.parse().ok()) {
            out.insert(path, (offset, child["size"].as_u64().unwrap_or(0)));
        }
    }
}

fn third_party(path: &str) -> bool {
    path.contains("node_modules/") || path.contains("\0")
}

pub fn read_asar(path: &Path, dossier: &mut Dossier) -> Result<(), String> {
    let mut asar = Asar::open(path)?;
    if let Some(text) = asar.read("package.json") {
        if let Ok(package) = serde_json::from_str::<Value>(&text) {
            for (key, label) in [
                ("name", "Nama paket"),
                ("version", "Versi paket"),
                ("main", "Berkas utama Electron"),
                ("description", "Keterangan"),
            ] {
                dossier.fact(label, package[key].as_str().unwrap_or(""));
            }
            for name in package["dependencies"].as_object().into_iter().flatten() {
                dossier.fact("Pustaka JavaScript", format!("{} {}", name.0, name.1.as_str().unwrap_or("")));
            }
        }
        dossier.sources.push(("js/package.json".into(), text));
    }
    let names: Vec<(String, u64)> = asar.entries.iter().map(|(k, v)| (k.clone(), v.1)).collect();
    let mut skipped = 0;
    let mut files = Vec::new();
    for (name, size) in names {
        let kind = name.rsplit('.').next().unwrap_or("");
        if third_party(&name) || !matches!(kind, "js" | "mjs" | "cjs" | "html" | "map" | "ts" | "tsx") {
            continue;
        }
        if size > LARGEST {
            skipped += 1;
            continue;
        }
        if let Some(text) = asar.read(&name) {
            files.push((name, text));
        }
    }
    if skipped > 0 {
        dossier.gap(
            "JavaScript",
            format!("{skipped} berkas lebih besar dari 40 MB dilewati."),
            "Buka langsung dari app.asar bila perlu.",
        );
    }
    read_files(files, dossier);
    Ok(())
}

pub fn read_files(files: Vec<(String, String)>, dossier: &mut Dossier) {
    let mut minified = 0;
    let mut modules: Vec<(String, String)> = Vec::new();
    for (name, text) in files {
        if name.ends_with(".map") {
            modules.extend(originals(&text).into_iter().map(|(p, t)| (format!("asli/{p}"), t)));
        } else if name.ends_with(".html") {
            modules.push((name, text));
        } else if let Some(parts) = split_bundle(&text) {
            for (path, body) in parts {
                modules.push((format!("{name}/{path}"), body));
            }
        } else if is_minified(&text) {
            minified += 1;
            modules.push((name, format(&text)));
        } else {
            modules.push((name, text));
        }
    }
    if minified > 0 {
        dossier.gap(
            "JavaScript",
            format!("{minified} berkas sudah diperkecil: nama variabel aslinya hilang dan tidak bisa dikembalikan."),
            "Barisnya sudah dirapikan. Pahami fungsi dari teks, alamat, dan panggilan API di dalamnya.",
        );
    }
    let mut handlers: Vec<(String, String, String)> = Vec::new();
    let mut callers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut routes: Vec<(String, String)> = Vec::new();
    let mut acts: Vec<Function> = Vec::new();
    let mut clicks: Vec<Flow> = Vec::new();
    let mut shown: HashSet<String> = HashSet::new();
    let constants: BTreeMap<String, String> = modules
        .iter()
        .flat_map(|(_, text)| CONSTANT.captures_iter(text).map(|c| (c[1].to_string(), c[2].to_string())))
        .collect();
    let channel = |raw: &str| -> String {
        let raw = raw.trim();
        let plain = raw.trim_matches(['"', '\'', '`']);
        if plain != raw {
            return plain.to_string();
        }
        constants.get(raw).cloned().unwrap_or_else(|| format!("{raw} (nama dari variabel)"))
    };
    for (path, text) in &modules {
        for c in HANDLE.captures_iter(text) {
            let at = c.get(0).map_or(0, |m| m.start());
            handlers.push((channel(&c[1]), path.clone(), excerpt(text, at)));
        }
        for c in INVOKE.captures_iter(text) {
            let list = callers.entry(channel(&c[1])).or_default();
            if !list.contains(path) {
                list.push(path.clone());
            }
        }
        for c in EXPOSE.captures_iter(text) {
            dossier.fact("API yang diberikan ke tampilan", format!("window.{} ({path})", &c[1]));
        }
        for c in ADDRESS.captures_iter(text).take(200) {
            let address = c[1].trim_end_matches(['.', ',', ')']).to_string();
            if !address.contains("w3.org") && !address.contains("reactjs.org/docs") {
                dossier.fact("Alamat internet di kode", address);
            }
        }
        for c in ROUTE.captures_iter(text) {
            let entry = (c[1].to_string(), path.clone());
            if !routes.contains(&entry) {
                routes.push(entry);
            }
        }
        if let Some(screen) = screen(path, text, &modules, &mut acts) {
            for section in &screen.sections {
                for action in &section.actions {
                    let Some(f) = action.handler.as_ref().and_then(|id| acts.iter().find(|f| &f.id == id)) else {
                        continue;
                    };
                    if !action.label.is_empty()
                        && !action
                            .does
                            .iter()
                            .all(|d| ["kode ", "mengubah keadaan", "diteruskan"].iter().any(|p| d.starts_with(p)))
                    {
                        clicks.push(Flow {
                            id: String::new(),
                            kind: "aksi pengguna".into(),
                            trigger: format!("{} → {} → {}", screen.name, section.name, action.label),
                            steps: std::iter::once(Step {
                                depth: 0,
                                text: format!("menjalankan penangan {}", f.name),
                                function: Some(f.id.clone()),
                                effects: f.effects.clone(),
                            })
                            .chain(action.does.iter().filter(|d| !f.effects.contains(d)).map(|d| Step {
                                depth: 1,
                                text: d.clone(),
                                function: None,
                                effects: Vec::new(),
                            }))
                            .collect(),
                            effects: f.effects.clone(),
                            truncated: false,
                        });
                    }
                }
            }
            shown.insert(path.clone());
            dossier.screens.push(screen);
        }
    }
    routes.sort();
    for (route, path) in routes {
        dossier.fact("Rute layar", format!("{route} ({path})"));
    }
    for (name, path, body) in handlers {
        let effects = effects(&body);
        let mut steps = vec![Step {
            depth: 0,
            text: format!("proses utama menjalankan penangan di {path}"),
            function: None,
            effects: effects.clone(),
        }];
        steps.extend(callers.get(&name).into_iter().flatten().map(|c| Step {
            depth: 1,
            text: format!("dipanggil dari {c}"),
            function: None,
            effects: Vec::new(),
        }));
        dossier.flows.push(Flow {
            id: format!("J{}", dossier.flows.len() + 1),
            kind: "pesan IPC".into(),
            trigger: format!("Tampilan mengirim `{name}`"),
            steps,
            effects,
            truncated: false,
        });
    }
    for click in clicks {
        let id = format!("J{}", dossier.flows.len() + 1);
        dossier.flows.push(Flow { id, ..click });
    }
    dossier.functions.append(&mut acts);
    for (path, text) in modules {
        let role = if path.ends_with(".html") || shown.contains(&path) {
            Role::Ui
        } else {
            Role::App
        };
        dossier.functions.push(Function {
            effects: effects(&text),
            file: format!("sumber/js/{}", path.trim_start_matches(['.', '/']).replace("../", "")),
            ..script(format!("js:{path}"), &path, text.len(), role)
        });
        dossier
            .sources
            .push((format!("js/{}", path.trim_start_matches(['.', '/']).replace("../", "")), text));
    }
}

fn effects(text: &str) -> Vec<String> {
    JS_EFFECTS
        .iter()
        .filter(|(_, markers)| markers.iter().any(|m| text.contains(m)))
        .map(|(label, _)| label.to_string())
        .collect()
}

fn excerpt(text: &str, at: usize) -> String {
    let mut depth = 0i32;
    for (i, c) in text[at..].char_indices() {
        match c {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return text[at..at + i + 1].to_string();
                }
            }
            _ => {}
        }
        if i > 6000 {
            return text[at..at + i].to_string();
        }
    }
    text[at..].to_string()
}

fn screen(path: &str, text: &str, scripts: &[(String, String)], out: &mut Vec<Function>) -> Option<Screen> {
    let mut parts = elements::read(path, text);
    if parts.is_empty() {
        return None;
    }
    let file = path.rsplit('/').next().unwrap_or(path);
    let mut sections = Vec::new();
    for part in &mut parts {
        for (id, label) in std::mem::take(&mut part.loose) {
            let label = if label.is_empty() { format!("#{id}") } else { label };
            match scripts.iter().find_map(|(_, script)| elements::listener(script, &id)) {
                Some((event, body)) => part.acts.push(Act {
                    label,
                    event,
                    body,
                    ..Act::default()
                }),
                None => part.controls.push(format!("“{label}” (#{id})")),
            }
        }
        let mut actions = Vec::new();
        for act in part.acts.drain(..).collect::<Vec<_>>() {
            let code = act.code();
            let effects = effects(&code);
            let does = act.does(&effects);
            let size = code.len();
            let passed = size < 4;
            let id = format!("js:{path}#{}", out.len());
            let shown = if act.label.is_empty() { "tanpa label" } else { &act.label };
            if !passed {
                out.push(Function {
                    name: format!("{file}: {} {}", shown.replace('\n', " "), act.event),
                    owner: format!("aksi {file}"),
                    effects,
                    strings: does
                        .iter()
                        .filter_map(|d| d.strip_prefix("memakai teks "))
                        .flat_map(|d| d.trim_matches(['“', '”']).split("”, “"))
                        .map(String::from)
                        .collect(),
                    code,
                    ..script(id.clone(), path, size, Role::Ui)
                });
            }
            actions.push(Action {
                label: act.label,
                handler: (!passed).then_some(id),
                does,
            });
        }
        let name = {
            let named = Part {
                acts: actions
                    .iter()
                    .map(|a| Act {
                        label: a.label.clone(),
                        ..Act::default()
                    })
                    .collect(),
                texts: part.texts.clone(),
                owner: part.owner.clone(),
                ..Part::default()
            };
            named.title()
        };
        sections.push(Section {
            name,
            controls: std::mem::take(&mut part.controls),
            texts: std::mem::take(&mut part.texts),
            actions,
            ..Section::default()
        });
    }
    let shown: HashSet<&String> = sections.iter().flat_map(|s| &s.texts).collect();
    let mut rest: Vec<String> = Vec::new();
    for c in UI_TEXT.captures_iter(text) {
        let value = c.get(2).or(c.get(3)).or(c.get(4)).map_or("", |m| m.as_str()).trim().to_string();
        let strong = matches!(&c[1], "children" | "placeholder" | "\"aria-label\"" | "label" | "title" | "tooltip");
        let fits = strong && value.chars().next().is_some_and(char::is_uppercase) && classify(&value) == Kind::Text;
        if fits && rest.len() < TEXTS_PER_FILE && !shown.contains(&value) && !rest.contains(&value) {
            rest.push(value);
        }
    }
    if !rest.is_empty() {
        sections.push(Section {
            name: "teks lain di berkas ini".into(),
            texts: rest,
            ..Section::default()
        });
    }
    Some(Screen {
        name: names::shorten(path, 160),
        component: "JavaScript".into(),
        evidence: "berisi elemen tampilan (React, Vue, atau HTML)".into(),
        sections,
        opened_by: Vec::new(),
    })
}

fn script(id: String, path: &str, size: usize, role: Role) -> Function {
    Function {
        id,
        name: path.to_string(),
        owner: path.to_string(),
        component: "JavaScript".into(),
        role,
        addresses: Vec::new(),
        signature: path.to_string(),
        size: size as u64,
        calls: Vec::new(),
        passes: Vec::new(),
        called_by: Vec::new(),
        strings: Vec::new(),
        effects: Vec::new(),
        file: String::new(),
        error: None,
        handler: false,
        hidden: Vec::new(),
        code: String::new(),
    }
}

fn originals(map: &str) -> Vec<(String, String)> {
    let Ok(map) = serde_json::from_str::<Value>(map) else {
        return Vec::new();
    };
    let empty = Vec::new();
    let sources = map["sources"].as_array().unwrap_or(&empty);
    let contents = map["sourcesContent"].as_array().unwrap_or(&empty);
    sources
        .iter()
        .zip(contents)
        .filter_map(|(s, c)| Some((s.as_str()?.to_string(), c.as_str()?.to_string())))
        .filter(|(s, _)| !third_party(s) && !s.contains("webpack/"))
        .map(|(s, c)| (s.replace("webpack://", "").replace("../", ""), c))
        .collect()
}

fn split_bundle(text: &str) -> Option<Vec<(String, String)>> {
    let marks: Vec<(usize, String)> = MODULE
        .captures_iter(text)
        .map(|c| (c.get(0).map_or(0, |m| m.start()), c[1].to_string()))
        .collect();
    if marks.len() < 3 {
        return None;
    }
    let mut parts: BTreeMap<String, String> = BTreeMap::new();
    if marks[0].0 > 0 {
        parts.insert("_awal.js".into(), text[..marks[0].0].to_string());
    }
    for (i, (at, path)) in marks.iter().enumerate() {
        if third_party(path) {
            continue;
        }
        let end = marks.get(i + 1).map_or(text.len(), |m| m.0);
        let clean = path.trim_start_matches("./").replace("../", "");
        parts.entry(clean).or_default().push_str(&text[*at..end]);
    }
    Some(parts.into_iter().collect())
}

fn is_minified(text: &str) -> bool {
    text.len() > 2000 && text.len() / text.lines().count().max(1) > 300
}

pub fn format(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + text.len() / 5);
    let mut level = 0usize;
    let mut round = 0usize;
    let mut last = ' ';
    let mut templates: Vec<usize> = Vec::new();
    let mut braces = 0usize;
    let mut i = 0;
    let newline = |out: &mut String, level: usize| {
        while out.ends_with(' ') {
            out.pop();
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&"  ".repeat(level.min(20)));
    };
    while i < chars.len() {
        let c = chars[i];
        let template_end = c == '}' && templates.last() == Some(&braces);
        if c == '"' || c == '\'' {
            let end = literal(&chars, i, c);
            out.extend(&chars[i..end]);
            i = end;
            last = c;
            continue;
        }
        if c == '`' || template_end {
            if template_end {
                templates.pop();
            }
            out.push(c);
            i += 1;
            while i < chars.len() {
                out.push(chars[i]);
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                    out.push(chars[i]);
                } else if chars[i] == '`' {
                    i += 1;
                    break;
                } else if chars[i] == '$' && chars.get(i + 1) == Some(&'{') {
                    out.push('{');
                    i += 2;
                    templates.push(braces);
                    break;
                }
                i += 1;
            }
            last = '`';
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            out.push_str("/*");
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }
        let keyword = ["return", "typeof", "case", "in", "of", "void", "delete"]
            .iter()
            .any(|k| out.trim_end().ends_with(k));
        if c == '/' && ("(,=:[!&|?{};+-*%~^<>\n ".contains(last) && last != ' ' || keyword) {
            let mut class = false;
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != '\n' && (class || chars[i] != '/') {
                match chars[i] {
                    '\\' => i += 1,
                    '[' => class = true,
                    ']' => class = false,
                    _ => {}
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            out.extend(&chars[start..i]);
            last = '/';
            continue;
        }
        match c {
            '{' => {
                braces += 1;
                level += 1;
                out.push(c);
                if chars.get(i + 1) == Some(&'}') {
                    out.push('}');
                    braces -= 1;
                    level -= 1;
                    i += 1;
                } else {
                    newline(&mut out, level);
                }
            }
            '}' => {
                braces = braces.saturating_sub(1);
                level = level.saturating_sub(1);
                newline(&mut out, level);
                out.push(c);
                if !matches!(chars.get(i + 1), Some(',' | ';' | ')' | '.' | ']' | '(' | '?' | ':' | '`' | '}') | None) {
                    newline(&mut out, level);
                }
            }
            ';' => {
                out.push(c);
                if round == 0 || level > 0 && !in_for(&out) {
                    newline(&mut out, level);
                }
            }
            '(' => {
                round += 1;
                out.push(c);
            }
            ')' => {
                round = round.saturating_sub(1);
                out.push(c);
            }
            '\n' => newline(&mut out, level),
            _ => out.push(c),
        }
        if !c.is_whitespace() {
            last = c;
        }
        i += 1;
    }
    out
}

fn in_for(out: &str) -> bool {
    let line = out.rsplit('\n').next().unwrap_or("");
    match line.rfind("for(").or_else(|| line.rfind("for (")) {
        Some(at) => {
            let tail = &line[at..];
            tail.matches('(').count() > tail.matches(')').count()
        }
        None => false,
    }
}

fn literal(chars: &[char], start: usize, quote: char) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            c if c == quote || c == '\n' => return (i + 1).min(chars.len()),
            _ => {}
        }
        i += 1;
    }
    chars.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn squeeze(text: &str) -> String {
        text.chars().filter(|c| !c.is_whitespace()).collect()
    }

    #[test]
    fn formatting_only_changes_whitespace() {
        let source = r#"function a(b){for(let i=0;i<3;i++){c(`x${b?{a:1}:"}"} ;`)}return/[/;{]+/g.test(b)?"a;b{":'c\'}'}const d={};var e=a(1);"#;
        let result = format(source);
        assert_eq!(squeeze(&result), squeeze(source));
        assert!(result.contains("for(let i=0;i<3;i++){\n"), "{result}");
        assert!(result.contains("`x${b?"), "{result}");
        assert!(result.contains("/[/;{]+/g"), "{result}");
        assert!(result.contains("const d={};\nvar e"), "{result}");
    }

    #[test]
    fn bundles_split_back_into_own_modules() {
        let text = "var a;\n//#region ../../packages/x/src/one.ts\nlet one;\n//#endregion\n//#region node_modules/lib/index.js\nlet lib;\n//#endregion\n//#region src/two.tsx\nlet two;\n//#endregion\n";
        let parts = split_bundle(text).unwrap();
        let names: Vec<_> = parts.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(names, ["_awal.js", "packages/x/src/one.ts", "src/two.tsx"]);
        assert!(parts[1].1.contains("let one") && !parts[1].1.contains("let lib"));
    }

    #[test]
    fn ipc_messages_are_joined_with_their_senders() {
        let mut dossier = Dossier::default();
        read_files(
            vec![
                (
                    "main.js".into(),
                    "ipcMain.handle(\"save\", async (e, x) => { await writeFile(x) });\n".into(),
                ),
                (
                    "preload.js".into(),
                    "contextBridge.exposeInMainWorld('api', { save: x => ipcRenderer.invoke('save', x) })\n".into(),
                ),
            ],
            &mut dossier,
        );
        assert_eq!(dossier.flows[0].trigger, "Tampilan mengirim `save`");
        assert_eq!(dossier.flows[0].effects, ["membuka atau menulis berkas"]);
        assert_eq!(dossier.flows[0].steps[1].text, "dipanggil dari preload.js");
        assert_eq!(dossier.overview.facts["API yang diberikan ke tampilan"], ["window.api (preload.js)"]);
    }
}
