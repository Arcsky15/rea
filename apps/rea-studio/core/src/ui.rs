use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::flows::{self, Graph};
use crate::model::{Action, Function, Role, Screen, Section};
use crate::names;

static ICON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9]*(\.[a-z0-9]+)+$").unwrap());
static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""((?:[^"\\]|\\.)*)""#).unwrap());

const PLAIN_ICONS: [&str; 44] = [
    "magnifyingglass",
    "gearshape",
    "gear",
    "plus",
    "minus",
    "xmark",
    "checkmark",
    "star",
    "heart",
    "trash",
    "square",
    "rectangle",
    "circle",
    "person",
    "house",
    "bell",
    "calendar",
    "clock",
    "location",
    "map",
    "photo",
    "play",
    "pause",
    "stop",
    "bolt",
    "drop",
    "wind",
    "cloud",
    "sparkles",
    "lock",
    "link",
    "folder",
    "doc",
    "power",
    "globe",
    "pencil",
    "hourglass",
    "thermometer",
    "humidity",
    "eye",
    "snowflake",
    "ellipsis",
    "pin",
    "paperplane",
];

const CONTROLS: [(&str, &str); 26] = [
    ("Button", "tombol"),
    ("Toggle", "sakelar"),
    ("Picker", "pilihan"),
    ("TextField", "kolom teks"),
    ("SecureField", "kolom kata sandi"),
    ("TextEditor", "editor teks"),
    ("Slider", "penggeser"),
    ("Stepper", "penambah angka"),
    ("Menu", "menu"),
    ("List", "daftar"),
    ("ForEach", "isi berulang"),
    ("ScrollView", "area gulir"),
    ("NavigationStack", "navigasi"),
    ("NavigationSplitView", "navigasi terbagi"),
    ("NavigationLink", "tautan layar"),
    ("TabView", "tab"),
    ("Table", "tabel"),
    ("Image", "gambar atau ikon"),
    ("AsyncImage", "gambar dari internet"),
    ("ProgressView", "indikator proses"),
    ("DatePicker", "pemilih tanggal"),
    ("ColorPicker", "pemilih warna"),
    ("Chart", "grafik"),
    ("Map", "peta"),
    ("Link", "tautan"),
    ("DisclosureGroup", "bagian lipat"),
];

const SCENES: [(&str, &str); 6] = [
    ("WindowGroup", "jendela utama"),
    ("MenuBarExtra", "menu di bilah menu"),
    ("StaticConfiguration", "widget"),
    ("AppIntentConfiguration", "widget yang bisa diatur"),
    ("DocumentGroup", "jendela dokumen"),
    ("Settings<", "jendela pengaturan"),
];

#[derive(PartialEq, Debug)]
pub enum Kind {
    Text,
    Icon,
    Skip,
}

pub fn classify(value: &str) -> Kind {
    let text = value.trim();
    if ICON.is_match(text) && !text.starts_with("com.") || PLAIN_ICONS.contains(&text) {
        return Kind::Icon;
    }
    let internal = text.is_empty()
        || !text.chars().any(char::is_alphanumeric)
        || text.ends_with(".swift")
        || text.ends_with(".m")
        || text.starts_with("$s")
        || text.starts_with("Fatal error")
        || text.starts_with("Swift/")
        || text.chars().any(|c| c.is_control() && c != '\n' && c != '\t');
    if internal {
        Kind::Skip
    } else {
        Kind::Text
    }
}

fn push(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|v| v == value) {
        list.push(value.to_string());
    }
}

fn section_of(f: &Function) -> String {
    let member = names::member_of(&f.name);
    let tail = member.strip_prefix(&f.owner).unwrap_or(&member).trim_start_matches(['.', ':']);
    let tail = tail.split('(').next().unwrap_or(tail);
    let tail = [".getter", ".setter", ".modify"]
        .iter()
        .find_map(|a| tail.strip_suffix(a))
        .unwrap_or(tail);
    if tail.is_empty() {
        member
    } else {
        tail.to_string()
    }
}

fn view_owners(functions: &[Function]) -> BTreeMap<(String, String), &'static str> {
    let mut owners = BTreeMap::new();
    for f in functions.iter().filter(|f| f.role == Role::App) {
        let member = names::member_of(&f.name);
        let tail = member.strip_prefix(&f.owner).unwrap_or("");
        let evidence = match tail {
            ".body.getter" => "punya `body`, ciri tampilan SwiftUI",
            ".body(content:)" => "pengubah tampilan SwiftUI",
            ".makeBody(configuration:)" => "gaya kontrol SwiftUI",
            _ if tail.contains("makeNSView") || tail.contains("makeUIView") => "tampilan AppKit/UIKit di dalam SwiftUI",
            _ if ["viewDidLoad", "loadView", "windowDidLoad"].iter().any(|m| member.contains(m)) => "kelas pengendali layar",
            _ => continue,
        };
        owners.entry((f.component.clone(), f.owner.clone())).or_insert(evidence);
    }
    owners
}

pub fn from_code(functions: &mut [Function]) -> Vec<Screen> {
    let owners = view_owners(functions);
    for f in functions.iter_mut() {
        if f.role == Role::App && owners.contains_key(&(f.component.clone(), f.owner.clone())) {
            f.role = Role::Ui;
        }
    }
    let functions = &*functions;
    let graph = Graph::new(functions);
    let mut members: HashMap<(String, String), Vec<&Function>> = HashMap::new();
    for f in functions.iter().filter(|f| f.role == Role::Ui) {
        members.entry((f.component.clone(), f.owner.clone())).or_default().push(f);
    }
    let mentions = mentions(functions, &owners);
    owners
        .into_iter()
        .filter_map(|(key, evidence)| {
            let list = members.get(&key)?;
            let mut evidence = evidence.to_string();
            for (marker, label) in SCENES {
                if list.iter().any(|f| f.calls.iter().any(|c| c.name.contains(marker))) {
                    evidence = format!("{evidence}; membuat {label}");
                }
            }
            let mut sections: Vec<Section> = Vec::new();
            let mut ordered: Vec<&&Function> = list.iter().collect();
            ordered.sort_by_key(|f| (section_of(f) != "body", f.addresses.first().cloned()));
            for f in &ordered {
                let name = section_of(f);
                let at = sections.iter().position(|s| s.name == name).unwrap_or_else(|| {
                    sections.push(Section { name, ..Section::default() });
                    sections.len() - 1
                });
                fill(&mut sections[at], f, list, &graph);
            }
            sections.retain(|s| !s.texts.is_empty() || !s.icons.is_empty() || !s.actions.is_empty() || !s.controls.is_empty());
            Some(Screen {
                opened_by: mentions.get(&key.1).cloned().unwrap_or_default(),
                name: key.1,
                component: key.0,
                evidence,
                sections,
            })
        })
        .collect()
}

fn fill(section: &mut Section, f: &Function, siblings: &[&Function], graph: &Graph) {
    if !f.name.starts_with("closure #") {
        section.function = Some(f.id.clone());
    }
    for s in &f.strings {
        match classify(s) {
            Kind::Text => push(&mut section.texts, s),
            Kind::Icon => push(&mut section.icons, s),
            Kind::Skip => {}
        }
    }
    for link in f.calls.iter().filter(|l| l.id.is_none()) {
        for (word, label) in CONTROLS {
            if link.name.starts_with(word) && !link.name[word.len()..].starts_with(|c: char| c.is_alphanumeric()) {
                push(&mut section.controls, label);
            }
        }
    }
    let inside_another = closure_parts(&f.name).is_some_and(|(_, parent)| siblings.iter().any(|s| s.handler && s.name == parent));
    if f.handler && !inside_another {
        let mut does = Vec::new();
        let nested = format!(" in {}", f.name);
        for part in std::iter::once(f).chain(
            siblings
                .iter()
                .copied()
                .filter(|s| s.name.starts_with("closure #") && s.name.ends_with(&nested)),
        ) {
            let (steps, _) = graph.walk(&part.id);
            for text in flows::summary(&steps).iter().chain(&part.effects) {
                push(&mut does, text);
            }
        }
        let label = label_for(f, siblings);
        if does.is_empty() && !label.is_empty() {
            does.push(untraced(f));
        }
        if !does.is_empty() {
            section.actions.push(Action {
                label,
                handler: Some(f.id.clone()),
                does,
            });
        }
    }
}

pub fn untraced(f: &Function) -> String {
    let outside: Vec<String> = f.calls.iter().take(4).map(|c| names::shorten(&c.name, 100)).collect();
    if outside.is_empty() {
        "akibatnya belum terbaca, lihat kodenya".into()
    } else {
        format!("akibatnya belum terbaca, yang dipanggil: {}", outside.join(", "))
    }
}

fn closure_parts(name: &str) -> Option<(u32, &str)> {
    let rest = name.strip_prefix("closure #")?;
    let (number, parent) = rest.split_once(" in ")?;
    Some((number.parse().ok()?, parent))
}

fn label_for(f: &Function, siblings: &[&Function]) -> String {
    let Some((_, parent)) = closure_parts(&f.name) else {
        return String::new();
    };
    let Some(container) = siblings.iter().find(|s| s.name == parent) else {
        return String::new();
    };
    let marker = names::shorten(&format!("partial apply for {}", f.name), names::LONGEST_NAME);
    let from_closure = label_closures(&container.code, &marker)
        .iter()
        .filter_map(|name| {
            siblings
                .iter()
                .find(|s| !s.handler && names::shorten(&s.name, names::LONGEST_NAME) == *name)
        })
        .find_map(|s| s.strings.iter().find(|t| classify(t) == Kind::Text).cloned());
    from_closure.or_else(|| near_button(&container.code, &marker)).unwrap_or_default()
}

static BUTTON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"«(?:[^»]*[ .])?(?:Button|Toggle|Link|NavigationLink|Menu|Picker|Slider|Stepper)(?:<[^»]*>)?\.init\(").unwrap());

static APPLIED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"«partial apply for ([^»]*)»").unwrap());

fn label_closures(code: &str, marker: &str) -> Vec<String> {
    let Some(at) = code.find(marker) else { return Vec::new() };
    let start = code[..at].rfind('\n').map_or(0, |i| i + 1);
    let Some(line) = code[start..].lines().find(|l| BUTTON.is_match(l)) else {
        return Vec::new();
    };
    APPLIED
        .captures_iter(line)
        .map(|c| c[1].to_string())
        .filter(|n| !marker.ends_with(n.as_str()))
        .collect()
}

fn near_button(code: &str, marker: &str) -> Option<String> {
    let at = code.find(marker)?;
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        lines.push((offset, line));
        offset += line.len();
    }
    let is_button = |l: &str| BUTTON.is_match(l);
    let is_help = |l: &str| {
        [".help(", ".help<", ".accessibilityLabel(", ".accessibilityLabel<"]
            .iter()
            .any(|h| l.contains(h))
    };
    let mine = lines.iter().rposition(|l| l.0 <= at)?;
    let end = (mine..lines.len()).find(|&i| is_button(lines[i].1))?;
    let start = (0..mine)
        .rev()
        .find(|&i| is_button(lines[i].1) || is_help(lines[i].1))
        .map_or(0, |i| i + 1);
    let next = (end + 1..lines.len()).find(|&i| is_button(lines[i].1)).unwrap_or(lines.len());
    let help = (end + 1..next).find(|&i| is_help(lines[i].1));
    let last = help.unwrap_or(end);
    let texts: Vec<&str> = lines[start..=last]
        .iter()
        .flat_map(|l| QUOTED.captures_iter(l.1))
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .collect();
    if help.is_some() {
        let longest = texts.iter().filter(|t| classify(t) == Kind::Text).max_by_key(|t| t.chars().count());
        if let Some(text) = longest {
            return Some(text.to_string());
        }
    }
    best(texts.into_iter().rev())
}

fn best<'a>(values: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut icon = None;
    for v in values {
        match classify(v) {
            Kind::Text => return Some(v.to_string()),
            Kind::Icon if icon.is_none() => icon = Some(format!("ikon {v}")),
            _ => {}
        }
    }
    icon
}

fn mentions(functions: &[Function], owners: &BTreeMap<(String, String), &'static str>) -> HashMap<String, Vec<String>> {
    let views: HashSet<&str> = owners.keys().map(|k| k.1.as_str()).collect();
    let token = Regex::new(r"«[^»]*»").unwrap();
    let word = Regex::new(r"[A-Za-z_][A-Za-z0-9_]*").unwrap();
    let mut found: HashMap<String, Vec<String>> = HashMap::new();
    for f in functions.iter().filter(|f| f.role != Role::Library) {
        for t in token.find_iter(&f.code).map(|m| m.as_str()).chain(f.hidden.iter().map(String::as_str)) {
            for w in word.find_iter(t) {
                if views.contains(w.as_str()) && w.as_str() != f.owner && !f.owner.starts_with(w.as_str()) {
                    push(found.entry(w.as_str().into()).or_default(), &f.owner);
                }
            }
        }
    }
    found
}

const INNER_PARTS: [&str; 8] = [
    "NSClipView",
    "NSScroller",
    "NSTableHeaderView",
    "NSTextViewSharedData",
    "NSStackViewContainer",
    "NSWindowTemplate",
    "NSArrayController",
    "NSButtonImageSource",
];

pub fn from_interface_builder(result: &Value, functions: &[Function]) -> Vec<Screen> {
    let empty = Vec::new();
    let graph = &result["graph"];
    let nodes = graph["nodes"].as_array().unwrap_or(&empty);
    let edges = graph["edges"].as_array().unwrap_or(&empty);
    let by_id: HashMap<&str, &Value> = nodes.iter().filter_map(|n| Some((n["id"].as_str()?, n))).collect();
    let document = |id: &str| -> String { id.strip_prefix("ib:\"").and_then(|r| r.split('"').next()).unwrap_or("").to_string() };
    let mut screens: BTreeMap<String, Screen> = BTreeMap::new();
    for node in nodes {
        let path = document(node["id"].as_str().unwrap_or(""));
        let screen = screens.entry(path.clone()).or_insert_with(|| Screen {
            name: nib_name(&path),
            component: "antarmuka".into(),
            evidence: format!("berkas antarmuka `{path}`"),
            sections: vec![Section {
                name: "isi".into(),
                ..Section::default()
            }],
            opened_by: Vec::new(),
        });
        let section = &mut screen.sections[0];
        let class = node["attributes"]["class_name"].as_str().unwrap_or("");
        match node["kind"].as_str().unwrap_or("") {
            "control" | "view" => {
                if !class.is_empty() && !class.ends_with("Cell") && !class.starts_with('_') && !INNER_PARTS.contains(&class) {
                    push(&mut section.controls, class);
                }
                if let Some(text) = nib_text(node) {
                    push(&mut section.texts, &text);
                }
            }
            "resource" => {
                if let Some(name) = node["attributes"]["NSResourceName"].as_str() {
                    push(&mut section.icons, name);
                }
            }
            "view_controller" if !class.is_empty() && !class.starts_with("NS") => {
                push(&mut screen.opened_by, class);
            }
            _ => {}
        }
    }
    for edge in edges.iter().filter(|e| e["relation"] == "target_action") {
        let (Some(from), Some(to)) = (
            edge["from"].as_str().and_then(|i| by_id.get(i)),
            edge["to"].as_str().and_then(|i| by_id.get(i)),
        ) else {
            continue;
        };
        if to["kind"] != "action" {
            continue;
        }
        let selector = to["name"].as_str().unwrap_or("");
        let path = document(from["id"].as_str().unwrap_or(""));
        let target = edges
            .iter()
            .filter(|e| e["relation"] == "target_action" && e["from"] == to["id"])
            .filter_map(|e| by_id.get(e["to"].as_str()?))
            .find(|n| n["kind"] != "objc_selector")
            .and_then(|n| n["attributes"]["class_name"].as_str())
            .unwrap_or("");
        let cell = from["attributes"]["nibValues"]["NSCell"]["objectID"]
            .as_str()
            .and_then(|c| by_id.get(format!("ib:\"{path}\":object:[\"{c}\"]").as_str()));
        let label = nib_text(from)
            .or_else(|| cell.and_then(|c| nib_text(c)))
            .unwrap_or_else(|| from["name"].as_str().unwrap_or("").into());
        let handler = selector_handler(functions, target, selector);
        let does = match handler {
            Some(f) => {
                let mut does = vec![names::shorten(&f.name, 140)];
                does.extend(f.effects.iter().cloned());
                does
            }
            None => vec![format!("{target} {selector}").trim().to_string()],
        };
        if let Some(screen) = screens.get_mut(&path) {
            screen.sections[0].actions.push(Action {
                label,
                handler: handler.map(|f| f.id.clone()),
                does,
            });
        }
    }
    let mut newest: BTreeMap<String, Screen> = BTreeMap::new();
    for (path, screen) in screens {
        if !screen.sections[0].texts.is_empty() || !screen.sections[0].actions.is_empty() {
            let family = path.split_once("/keyedobjects").map_or(path.as_str(), |p| p.0).to_string();
            newest.insert(family, screen);
        }
    }
    newest.into_values().collect()
}

fn selector_handler<'a>(functions: &'a [Function], class: &str, selector: &str) -> Option<&'a Function> {
    let swift = format!(".{}(", selector.split(':').next().unwrap_or(selector));
    let matches = |f: &&Function| {
        f.role != Role::Library
            && !f.name.starts_with("closure #")
            && (f.name.ends_with(&format!("::{selector}")) || f.name.ends_with(&format!(" {selector}]")) || f.name.contains(&swift))
    };
    functions
        .iter()
        .filter(matches)
        .find(|f| !class.is_empty() && f.owner == class)
        .or_else(|| functions.iter().find(matches))
}

fn nib_name(path: &str) -> String {
    let name = path
        .split('/')
        .rfind(|p| p.ends_with(".nib") && !p.starts_with("keyedobjects") && !p.starts_with("runtime"))
        .unwrap_or(path)
        .trim_end_matches(".nib");
    match path.split('/').find(|p| p.ends_with(".storyboardc")) {
        Some(board) => format!("{} / {name}", board.trim_end_matches(".storyboardc")),
        None => name.to_string(),
    }
}

fn nib_text(node: &Value) -> Option<String> {
    let values = &node["attributes"]["nibValues"];
    [
        "NSContents",
        "NSTitle",
        "NSPlaceholderString",
        "NSLabel",
        "UIText",
        "UITitle",
        "UIPlaceholder",
        "NSWindowTitle",
    ]
    .iter()
    .filter_map(|k| values[k].as_str())
    .find(|t| classify(t) == Kind::Text && !matches!(*t, "Text Cell" | "Table View Cell" | "Label"))
    .map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flows::tests::function;

    #[test]
    fn strings_split_into_text_icons_and_internals() {
        assert_eq!(classify("Ganti lokasi"), Kind::Text);
        assert_eq!(classify("arrow.up.left"), Kind::Icon);
        assert_eq!(classify("App/View.swift"), Kind::Skip);
        assert_eq!(classify("com.example.app"), Kind::Text);
        assert_eq!(classify(" → "), Kind::Skip);
    }

    #[test]
    fn labels_come_from_the_same_button_call() {
        let code = "a = 1/*\"Ganti lokasi\"*/;\n«Button.init(action:label:)»(«act one»);\n«View.help<A>(_:)»(a);\nb = 2/*\"Kecil\"*/;\nc = 3/*\"Ubah ukuran\"*/;\n«Button.init(action:label:)»(«act two»);\n«View.help(_:)»(c);\nd = 4/*\"Keluar\"*/;\n«Button<>.init(_:action:)»(d, «act three»);\n";
        assert_eq!(near_button(code, "act one").as_deref(), Some("Ganti lokasi"));
        assert_eq!(near_button(code, "act two").as_deref(), Some("Ubah ukuran"));
        assert_eq!(near_button(code, "act three").as_deref(), Some("Keluar"));
    }

    #[test]
    fn a_button_is_linked_to_its_label_and_work() {
        let mut body = function("Home.body.getter", &[], &[]);
        body.strings = vec!["Judul".into()];
        body.code =
            "«Button.init(action:label:)»(«partial apply for closure #1 in Home.body.getter»,«partial apply for closure #2 in Home.body.getter»);\n"
                .into();
        let mut act = function("closure #1 in Home.body.getter", &["Store.refresh()"], &[]);
        act.owner = "Home".into();
        act.handler = true;
        let mut label = function("closure #2 in Home.body.getter", &[], &[]);
        label.owner = "Home".into();
        label.strings = vec!["arrow.clockwise".into(), "Muat ulang".into()];
        let mut all = vec![body, act, label, function("Store.refresh()", &[], &["mengakses jaringan"])];
        let screens = from_code(&mut all);
        assert_eq!(screens.len(), 1);
        let section = &screens[0].sections[0];
        assert_eq!(section.name, "body");
        assert_eq!(section.actions.len(), 1);
        assert_eq!(section.actions[0].label, "Muat ulang");
        assert_eq!(section.actions[0].does, ["Store.refresh()"]);
        assert_eq!(all[0].role, Role::Ui);
        assert_eq!(all[3].role, Role::App);
    }
}
