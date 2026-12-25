use std::collections::{BTreeMap, HashMap, HashSet};

use crate::model::{Flow, Function, Role, Screen, Step};
use crate::names;

const DEPTH: usize = 6;
const STEPS: usize = 60;
const FLOWS: usize = 500;

const LIFECYCLE: [(&str, &str); 30] = [
    (".onCreate(", "Layar atau aplikasi dibuat"),
    (".onResume()", "Layar tampil lagi"),
    (".onViewCreated(", "Bagian layar siap"),
    (".onStartCommand(", "Layanan dijalankan"),
    (".onReceive(", "Siaran sistem diterima"),
    (".onDestroy()", "Layar atau aplikasi ditutup"),
    ("applicationDidFinishLaunching", "Aplikasi selesai dibuka"),
    ("didFinishLaunchingWithOptions", "Aplikasi selesai dibuka"),
    ("applicationWillFinishLaunching", "Aplikasi mulai dibuka"),
    ("applicationShouldHandleReopen", "Ikon aplikasi diklik lagi"),
    ("applicationWillTerminate", "Aplikasi akan ditutup"),
    ("applicationShouldTerminate", "Aplikasi diminta tutup"),
    ("applicationDidBecomeActive", "Aplikasi menjadi aktif"),
    ("application:openURLs:", "Tautan atau berkas dibuka"),
    ("application(_:open:)", "Tautan atau berkas dibuka"),
    ("application:openFile", "Berkas dibuka"),
    ("didReceiveRemoteNotification", "Notifikasi masuk"),
    ("getTimeline(", "Widget meminta jadwal isi"),
    ("getSnapshot(", "Widget meminta pratinjau"),
    ("timeline(for:in:)", "Widget meminta jadwal isi"),
    ("snapshot(for:in:)", "Widget meminta pratinjau"),
    ("viewDidLoad", "Layar dimuat"),
    ("viewDidAppear", "Layar tampil"),
    ("windowDidLoad", "Jendela dimuat"),
    ("awakeFromNib", "Tampilan disiapkan"),
    ("JNI_OnLoad", "Pustaka dimuat Android"),
    ("Java_", "Dipanggil dari kode Java/Kotlin"),
    ("DllMain", "Pustaka dimuat Windows"),
    ("WinMain", "Program dimulai"),
    ("perform()", "Pintasan dijalankan"),
];

pub struct Graph<'a> {
    functions: &'a [Function],
    index: HashMap<&'a str, usize>,
}

impl<'a> Graph<'a> {
    pub fn new(functions: &'a [Function]) -> Self {
        Graph {
            functions,
            index: functions.iter().enumerate().map(|(i, f)| (f.id.as_str(), i)).collect(),
        }
    }

    pub fn get(&self, id: &str) -> Option<&'a Function> {
        self.index.get(id).map(|&i| &self.functions[i])
    }

    pub fn walk(&self, start: &str) -> (Vec<Step>, bool) {
        let mut steps = Vec::new();
        let mut seen = HashSet::from([start.to_string()]);
        let mut truncated = false;
        self.visit(start, 0, &mut seen, &mut steps, &mut truncated);
        (steps, truncated)
    }

    fn visit(&self, id: &str, depth: usize, seen: &mut HashSet<String>, steps: &mut Vec<Step>, truncated: &mut bool) {
        let Some(f) = self.get(id) else { return };
        for (link, deferred) in f.calls.iter().map(|l| (l, false)).chain(f.passes.iter().map(|l| (l, true))) {
            let Some(target) = link.id.as_deref().and_then(|t| self.get(t)) else {
                continue;
            };
            if target.role == Role::Library || !seen.insert(target.id.clone()) {
                continue;
            }
            if depth >= DEPTH || steps.len() >= STEPS {
                *truncated = true;
                return;
            }
            let shown = interesting(target);
            if shown {
                steps.push(Step {
                    depth,
                    text: if deferred && !target.name.starts_with("closure #") {
                        format!("menyerahkan {}", describe(target))
                    } else {
                        describe(target)
                    },
                    function: Some(target.id.clone()),
                    effects: target.effects.clone(),
                });
            }
            self.visit(&target.id, depth + usize::from(shown), seen, steps, truncated);
        }
    }
}

fn interesting(f: &Function) -> bool {
    if !f.effects.is_empty() {
        return true;
    }
    if f.name.starts_with("closure #")
        || f.name.contains(".init(") && f.id.starts_with('L')
        || f.name.contains(".databinding.")
        || [
            "implicit closure #",
            "one-time initialization",
            ".getter",
            "unsafeMutableAddressor",
            "variable initialization",
        ]
        .iter()
        .any(|n| f.name.contains(n))
    {
        return false;
    }
    f.role != Role::Unnamed || f.size > 64 || !f.strings.is_empty()
}

pub fn describe(f: &Function) -> String {
    let name = names::shorten(&f.name, 140);
    if let Some(rest) = name.strip_suffix(".setter") {
        return format!("mengubah {rest}");
    }
    if name.starts_with("closure #") {
        return format!("blok di dalam {}", names::shorten(&names::member_of(&f.name), 120));
    }
    name
}

pub fn summary(links: &[Step]) -> Vec<String> {
    links.iter().filter(|s| s.depth <= 1).map(|s| s.text.clone()).take(8).collect()
}

pub fn build(functions: &[Function], screens: &[Screen]) -> Vec<Flow> {
    if !functions.is_empty() && functions.iter().all(|f| f.component == "JavaScript") {
        return Vec::new();
    }
    let graph = Graph::new(functions);
    let mut flows = Vec::new();
    let mut covered = HashSet::new();
    let mut add = |kind: &str, trigger: String, start: &str| {
        if flows.len() >= FLOWS || !covered.insert(start.to_string()) {
            return;
        }
        let Some(f) = graph.get(start) else { return };
        let (steps, truncated) = graph.walk(start);
        if steps.is_empty() && f.effects.is_empty() {
            return;
        }
        let mut effects: Vec<String> = f.effects.clone();
        for step in &steps {
            covered.extend(step.function.clone());
            for e in &step.effects {
                if !effects.contains(e) {
                    effects.push(e.clone());
                }
            }
        }
        flows.push(Flow {
            id: format!("A{}", flows.len() + 1),
            kind: kind.into(),
            trigger,
            steps: std::iter::once(Step {
                depth: 0,
                text: describe(f),
                function: Some(f.id.clone()),
                effects: f.effects.clone(),
            })
            .chain(steps.into_iter().map(|mut s| {
                s.depth += 1;
                s
            }))
            .collect(),
            effects,
            truncated,
        });
    };

    for f in functions.iter().filter(|f| f.role != Role::Library) {
        let bare = f.name.trim_start_matches('_');
        if matches!(bare, "entry" | "main" | "start") || f.name.ends_with(".main()") || f.name.ends_with(".$main()") {
            add("mulai", format!("{} dijalankan", f.component), &f.id);
        }
    }
    let whole: HashSet<&str> = functions
        .iter()
        .filter(|f| f.role != Role::Library && !f.name.contains("closure #"))
        .map(|f| f.name.as_str())
        .collect();
    for f in functions.iter().filter(|f| f.role != Role::Library) {
        let member = names::member_of(&f.name);
        let outer = f.name.strip_prefix("closure #1 in ").is_some_and(|m| m == member) && !whole.contains(member.as_str());
        if f.name.contains("closure #") && !outer {
            continue;
        }
        if let Some((_, label)) = LIFECYCLE.iter().find(|(marker, _)| f.name.contains(marker)) {
            add("siklus hidup", format!("{label} ({})", f.owner), &f.id);
        }
    }
    for screen in screens {
        for section in &screen.sections {
            for action in &section.actions {
                if let Some(handler) = action.handler.as_ref().filter(|h| !h.starts_with("js:")) {
                    let label = if action.label.is_empty() { "aksi tanpa label" } else { &action.label };
                    add("aksi pengguna", format!("{} → {} → {label}", screen.name, section.name), handler);
                }
            }
        }
    }
    for f in functions.iter().filter(|f| f.handler && !f.effects.is_empty()) {
        add(
            "latar belakang",
            format!("Blok di {}", names::shorten(&names::member_of(&f.name), 120)),
            &f.id,
        );
    }
    let mut roots: Vec<&Function> = functions
        .iter()
        .filter(|f| f.role != Role::Library && f.component != "JavaScript" && f.called_by.is_empty() && f.size > 64)
        .collect();
    roots.sort_by_key(|f| (f.effects.is_empty(), std::cmp::Reverse(f.size)));
    for f in roots.into_iter().take(80) {
        add(
            "pintu masuk lain",
            format!("{} (tidak ada pemanggil langsung)", names::shorten(&f.name, 120)),
            &f.id,
        );
    }
    flows
}

pub fn effect_index(functions: &[Function]) -> BTreeMap<String, Vec<&Function>> {
    let mut index: BTreeMap<String, Vec<&Function>> = BTreeMap::new();
    for f in functions.iter().filter(|f| f.role != Role::Library) {
        for e in &f.effects {
            index.entry(e.clone()).or_default().push(f);
        }
    }
    index
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::Link;

    pub fn function(id: &str, calls: &[&str], effects: &[&str]) -> Function {
        Function {
            id: id.into(),
            name: id.into(),
            owner: id.split('.').next().unwrap_or("").into(),
            component: "app".into(),
            role: Role::App,
            addresses: vec![],
            signature: String::new(),
            size: 100,
            calls: calls
                .iter()
                .map(|c| Link {
                    name: c.to_string(),
                    id: Some(c.to_string()),
                    library: String::new(),
                })
                .collect(),
            passes: vec![],
            called_by: vec![],
            strings: vec![],
            effects: effects.iter().map(|e| e.to_string()).collect(),
            file: String::new(),
            error: None,
            handler: false,
            hidden: Vec::new(),
            code: String::new(),
        }
    }

    #[test]
    fn a_flow_follows_calls_and_collects_effects() {
        let all = [
            function("main", &["Store.load()"], &[]),
            function("Store.load()", &["Api.fetch()", "main"], &[]),
            function("Api.fetch()", &[], &["mengakses jaringan"]),
        ];
        let flows = build(&all, &[]);
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].effects, ["mengakses jaringan"]);
        let shape: Vec<_> = flows[0].steps.iter().map(|s| (s.depth, s.text.as_str())).collect();
        assert_eq!(shape, [(0, "main"), (1, "Store.load()"), (2, "Api.fetch()")]);
    }

    #[test]
    fn long_chains_are_marked_as_truncated() {
        let ids: Vec<String> = (0..12).map(|i| format!("f{i}.x()")).collect();
        let all: Vec<Function> = (0..12)
            .map(|i| {
                function(
                    if i == 0 { "main" } else { &ids[i] },
                    &ids.get(i + 1).map(|s| vec![s.as_str()]).unwrap_or_default(),
                    &[],
                )
            })
            .collect();
        assert!(build(&all, &[])[0].truncated);
    }
}
