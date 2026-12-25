use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use walkdir::WalkDir;

use crate::flows::{self, Graph};
use crate::model::{Action, Dossier, Function, Link, Role, Screen, Section};
use crate::names;
use crate::ui::{classify, untraced, Kind};

const ANDROID: &str = "http://schemas.android.com/apk/res/android";
const LIBRARIES: [&str; 44] = [
    "android/",
    "androidx/",
    "kotlin/",
    "kotlinx/",
    "java/",
    "javax/",
    "dalvik/",
    "org/json/",
    "org/xml/",
    "org/w3c/",
    "org/apache/",
    "org/intellij/",
    "org/jetbrains/",
    "org/chromium/",
    "org/bouncycastle/",
    "org/conscrypt/",
    "org/slf4j/",
    "com/google/",
    "com/android/",
    "com/facebook/",
    "com/unity3d/",
    "com/applovin/",
    "com/bytedance/",
    "com/ironsource/",
    "com/mbridge/",
    "com/squareup/",
    "com/bumptech/",
    "com/airbnb/",
    "com/amazon/",
    "com/fasterxml/",
    "com/inmobi/",
    "com/vungle/",
    "com/chartboost/",
    "com/adjust/",
    "com/appsflyer/",
    "com/onesignal/",
    "okhttp3/",
    "okio/",
    "retrofit2/",
    "dagger/",
    "io/reactivex/",
    "io/ktor/",
    "coil/",
    "com/yandex/",
];
const LIBRARY_LAYOUTS: [&str; 17] = [
    "abc_",
    "mtrl_",
    "design_",
    "exo_",
    "notification_",
    "support_",
    "select_dialog",
    "material_",
    "m3_",
    "browser_actions",
    "custom_dialog",
    "ime_",
    "lb_",
    "media3_",
    "com_facebook",
    "admob_",
    "preference",
];

#[derive(Default)]
pub struct Resources {
    ids: HashMap<u32, String>,
    strings: HashMap<String, String>,
}

impl Resources {
    fn load(root: &Path) -> Self {
        let mut found = Resources::default();
        if let Ok(text) = fs::read_to_string(root.join("res/values/public.xml")) {
            if let Ok(doc) = roxmltree::Document::parse(&text) {
                for n in doc.descendants().filter(|n| n.has_tag_name("public")) {
                    let id = n.attribute("id").and_then(|i| u32::from_str_radix(i.trim_start_matches("0x"), 16).ok());
                    if let (Some(id), Some(kind), Some(name)) = (id, n.attribute("type"), n.attribute("name")) {
                        found.ids.insert(id, format!("R.{kind}.{name}"));
                    }
                }
            }
        }
        for folder in ["values", "values-in", "values-id"] {
            let Ok(text) = fs::read_to_string(root.join("res").join(folder).join("strings.xml")) else {
                continue;
            };
            let Ok(doc) = roxmltree::Document::parse(&text) else { continue };
            for n in doc.descendants().filter(|n| n.has_tag_name("string")) {
                if let Some(name) = n.attribute("name") {
                    let value: String = n.descendants().filter_map(|d| d.is_text().then(|| d.text()).flatten()).collect();
                    let value = value.replace("\\'", "'").replace("\\\"", "\"").replace("\\n", "\n");
                    let plain = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).map(String::from);
                    found.strings.insert(name.into(), plain.unwrap_or(value));
                }
            }
        }
        found
    }

    fn text(&self, value: &str) -> String {
        value
            .strip_prefix("@string/")
            .and_then(|k| self.strings.get(k))
            .cloned()
            .unwrap_or_else(|| value.to_string())
    }

    fn describe(&self, id: u32) -> Option<String> {
        let name = self.ids.get(&id)?;
        match name.strip_prefix("R.string.").and_then(|k| self.strings.get(k)) {
            Some(text) => Some(format!("{name}/*{}*/", quote(text))),
            None => Some(name.clone()),
        }
    }
}

fn quote(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn dotted(class: &str) -> String {
    class.trim_start_matches('L').trim_end_matches(';').replace('/', ".")
}

fn simple(class: &str) -> String {
    let name = dotted(class);
    name.rsplit('.').next().unwrap_or(&name).to_string()
}

fn is_library(path: &str) -> bool {
    LIBRARIES.iter().any(|l| path.starts_with(l))
}

struct Class {
    path: String,
    text: String,
}

fn app_classes(root: &Path, package: &str, components: &[String]) -> Vec<Class> {
    let mut prefixes = BTreeSet::from([format!("{}/", package.replace('.', "/"))]);
    for c in components {
        let path = c.replace('.', "/");
        if !is_library(&path) {
            let depth = path.matches('/').count().min(2);
            prefixes.insert(path.split('/').take(depth).map(|s| format!("{s}/")).collect());
        }
    }
    prefixes.retain(|p| p.len() > 1);
    let mut own = Vec::new();
    let mut others = Vec::new();
    for dir in fs::read_dir(root).into_iter().flatten().flatten() {
        if !dir.file_name().to_string_lossy().starts_with("smali") {
            continue;
        }
        let base = dir.path();
        for entry in WalkDir::new(&base).into_iter().flatten() {
            if entry.path().extension().is_none_or(|e| e != "smali") {
                continue;
            }
            let path = entry
                .path()
                .strip_prefix(&base)
                .unwrap_or(entry.path())
                .with_extension("")
                .to_string_lossy()
                .into_owned();
            if prefixes.iter().any(|p| path.starts_with(p.as_str())) {
                if !simple_name(&path).starts_with("R$") && simple_name(&path) != "R" && simple_name(&path) != "BuildConfig" {
                    own.push(Class {
                        text: fs::read_to_string(entry.path()).unwrap_or_default(),
                        path,
                    });
                }
            } else if !is_library(&path) {
                others.push((path, entry.path().to_path_buf()));
            }
        }
    }
    let markers: Vec<String> = prefixes.iter().map(|p| format!("L{p}")).collect();
    let made: HashSet<String> = own
        .iter()
        .flat_map(|c| c.text.lines())
        .filter_map(|l| l.trim().strip_prefix("new-instance ")?.split(", L").nth(1)?.strip_suffix(';'))
        .map(String::from)
        .collect();
    for (path, file) in others {
        let Ok(text) = fs::read_to_string(file) else { continue };
        let listener = made.contains(&path) && [" onClick(", " invoke(", " invokeSuspend(", " run()"].iter().any(|m| text.contains(m));
        if listener || markers.iter().any(|m| text.contains(m.as_str())) {
            own.push(Class { path, text });
        }
    }
    own.sort_by(|a, b| a.path.cmp(&b.path));
    own
}

fn simple_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

struct Reader<'a> {
    resources: &'a Resources,
    known: &'a HashSet<String>,
    methods: &'a HashMap<String, Vec<String>>,
}

struct Click {
    owner: String,
    label: String,
    handler: String,
    choice: String,
}

#[derive(Default)]
struct Parsed {
    functions: Vec<Function>,
    clicks: Vec<Click>,
    shows: Vec<(String, String)>,
    opens: Vec<(String, String)>,
}

impl Reader<'_> {
    fn class(&self, class: &Class) -> Parsed {
        let mut parsed = Parsed::default();
        let owner = dotted(class.path.split('$').next().unwrap_or(&class.path));
        let mut parent = String::new();
        let mut interfaces = Vec::new();
        let mut fields = Vec::new();
        let mut method: Option<(String, Vec<&str>)> = None;
        for line in class.text.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix(".super ") {
                parent = simple(rest);
            } else if let Some(rest) = t.strip_prefix(".implements ") {
                interfaces.push(simple(rest));
            } else if let Some(rest) = t.strip_prefix(".field ") {
                fields.push(rest.to_string());
            } else if let Some(rest) = t.strip_prefix(".method ") {
                method = Some((rest.to_string(), Vec::new()));
            } else if t == ".end method" {
                if let Some((head, body)) = method.take() {
                    self.method(class, &owner, &head, &body, &mut parsed);
                }
            } else if let Some((_, body)) = &mut method {
                body.push(t);
            }
        }
        if let Some(first) = parsed.functions.first_mut() {
            let mut head = format!("class {} extends {parent}", dotted(&class.path));
            if !interfaces.is_empty() {
                head.push_str(&format!(" implements {}", interfaces.join(", ")));
            }
            head.push_str(" {\n");
            for f in fields {
                head.push_str(&format!("  {f};\n"));
            }
            head.push_str("}\n");
            first.code.insert_str(0, &head);
        }
        parsed
    }

    fn method(&self, class: &Class, owner: &str, head: &str, body: &[&str], parsed: &mut Parsed) {
        let Some(signature) = head.split(' ').next_back() else { return };
        let (name, rest) = signature.split_once('(').unwrap_or((signature, ")V"));
        let (args, returns) = rest.split_once(')').unwrap_or(("", "V"));
        let class_name = dotted(&class.path);
        let key = format!("L{};->{signature}", class.path);
        let name = name.trim_matches(['<', '>']);
        let display = format!(
            "{class_name}.{name}({})",
            types(args).iter().map(|t| simple(t)).collect::<Vec<_>>().join(", ")
        );
        let mut known: HashMap<String, String> = HashMap::new();
        let mut origin: HashMap<String, String> = HashMap::new();
        let mut last_origin: Option<String> = None;
        let mut code = String::new();
        let mut strings: Vec<String> = Vec::new();
        let mut calls: Vec<Link> = Vec::new();
        let mut passes: Vec<Link> = Vec::new();
        let mut raw: Vec<String> = Vec::new();
        let mut created: HashMap<String, String> = HashMap::new();
        let mut branch: HashMap<String, String> = HashMap::new();
        let modifiers = head.strip_suffix(signature).unwrap_or("").trim();
        let instance = !modifiers.split(' ').any(|m| m == "static");
        code.push_str(&format!("{modifiers} {} {display} {{\n", simple(returns)));
        let mut pending: Option<String> = None;
        for t in body {
            if t.is_empty() || t.starts_with('.') || t.starts_with('#') {
                continue;
            }
            let (op, rest) = t.split_once(' ').unwrap_or((t, ""));
            if op.starts_with("move-result") || op == "move-exception" {
                let call = pending.take().unwrap_or_else(|| "exception".into());
                code.push_str(&format!("  {rest} = {call};\n"));
                known.remove(rest);
                created.remove(rest);
                match last_origin.take() {
                    Some(o) => origin.insert(rest.into(), o),
                    None => origin.remove(rest),
                };
                continue;
            }
            if let Some(call) = pending.take() {
                code.push_str(&format!("  {call};\n"));
            }
            last_origin = None;
            if t.starts_with(':') {
                known.clear();
                code.push_str(&format!(" {}:\n", t.trim_start_matches(':')));
                continue;
            }
            let parts: Vec<&str> = rest.splitn(3, ", ").collect();
            let show = |r: &str| {
                known
                    .get(r)
                    .cloned()
                    .unwrap_or_else(|| if instance && r == "p0" { "this".into() } else { r.to_string() })
            };
            if op.starts_with("invoke") {
                let (registers, target) = rest.split_once("}, ").unwrap_or(("", rest));
                let list = expand(registers.trim_start_matches('{'));
                let target = target.split(", ").next().unwrap_or(target);
                raw.push(target.to_string());
                let (target_class, method_name) = target.split_once("->").unwrap_or(("", target));
                let short = method_name.split('(').next().unwrap_or(method_name);
                let link = self.link(target, target_class, method_name);
                if link.id.as_deref() != Some(&key) && !calls.contains(&link) && !names_noise(target) {
                    calls.push(link);
                }
                for r in &list {
                    if let Some(made) = created.get(r) {
                        let all = self.methods.get(made).map_or(&[][..], Vec::as_slice);
                        for m in all.iter().filter(|m| chosen(all, m, branch.get(r))) {
                            let link = self.link(&format!("L{made};->{m}"), &format!("L{made};"), m);
                            if short != "<init>" && !passes.contains(&link) {
                                passes.push(link);
                            }
                        }
                    }
                }
                if short == "<init>" {
                    let choice = types(target.split_once('(').and_then(|t| t.1.split_once(')')).map_or("", |t| t.0))
                        .iter()
                        .zip(list.iter().skip(1))
                        .find(|(t, _)| t.as_str() == "int")
                        .and_then(|(_, r)| known.get(r).cloned());
                    if let (Some(r), Some(choice)) = (list.first(), choice) {
                        branch.insert(r.clone(), choice);
                    }
                }
                if short == "setOnClickListener" || short == "setOnLongClickListener" {
                    let label = list.first().and_then(|r| origin.get(r)).cloned().unwrap_or_default();
                    let listener = list.get(1).and_then(|r| {
                        if instance && r == "p0" {
                            Some(class.path.clone())
                        } else {
                            created.get(r).cloned()
                        }
                    });
                    let choice = list.get(1).and_then(|r| branch.get(r)).cloned().unwrap_or_default();
                    let picked = (!choice.is_empty()).then_some(&choice);
                    let handler = listener
                        .and_then(|l| {
                            let all = self.methods.get(&l)?;
                            let clicks = |m: &&String| ["onClick(", "onClick#", "onLongClick(", "onLongClick#"].iter().any(|n| m.starts_with(n));
                            let m = all.iter().filter(clicks).find(|m| chosen(all, m, picked))?.clone();
                            Some(format!("L{l};->{m}"))
                        })
                        .unwrap_or_default();
                    parsed.clicks.push(Click {
                        owner: owner.into(),
                        label,
                        handler,
                        choice,
                    });
                }
                last_origin = list
                    .iter()
                    .filter_map(|r| known.get(r))
                    .find_map(|v| v.strip_prefix("R.id."))
                    .map(String::from);
                let static_call = op.starts_with("invoke-static");
                let (this, arguments) = if static_call {
                    (simple(target_class), &list[..])
                } else {
                    (list.first().map(|r| show(r)).unwrap_or_default(), list.get(1..).unwrap_or(&[]))
                };
                let arguments: Vec<String> = arguments.iter().map(|r| show(r)).collect();
                pending = Some(match short {
                    "<init>" => format!("{this}.init<{}>({})", self.class_name(target_class), arguments.join(", ")),
                    _ if static_call => format!("{}.{short}({})", self.class_name(target_class), arguments.join(", ")),
                    _ => format!("{this}.{short}({}) /*{}*/", arguments.join(", "), self.class_name(target_class)),
                });
                continue;
            }
            let target = parts.first().copied().unwrap_or("");
            let line = if op.starts_with("const-string") {
                let literal = rest.split_once(", ").map_or("", |p| p.1);
                let text: String = serde_json::from_str(literal).unwrap_or_else(|_| literal.trim_matches('"').into());
                if !text.trim().is_empty() && !strings.contains(&text) {
                    strings.push(text);
                }
                known.insert(target.into(), literal.into());
                format!("{target} = {literal}")
            } else if op == "const-class" {
                let class = parts.get(1).copied().unwrap_or("");
                parsed.opens.push((owner.into(), dotted(class.split('$').next().unwrap_or(class))));
                known.insert(target.into(), format!("{}.class", simple(class)));
                format!("{target} = {}.class", self.class_name(class))
            } else if op.starts_with("const") {
                let value = parts.get(1).copied().unwrap_or("").split(' ').next().unwrap_or("");
                let resource = value
                    .strip_prefix("0x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .and_then(|i| self.resources.describe(i));
                if let Some(r) = &resource {
                    if let Some(layout) = r.strip_prefix("R.layout.") {
                        parsed.shows.push((owner.into(), layout.into()));
                    }
                    if let Some(text) = r.strip_prefix("R.string.").and_then(|_| r.split("/*").nth(1)) {
                        let text: String = serde_json::from_str(text.trim_end_matches("*/")).unwrap_or_default();
                        if !text.is_empty() && !strings.contains(&text) {
                            strings.push(text);
                        }
                    }
                }
                let shown = resource.unwrap_or_else(|| value.into());
                known.insert(target.into(), shown.clone());
                format!("{target} = {shown}")
            } else {
                match op {
                    "new-instance" => {
                        let class = parts.get(1).copied().unwrap_or("");
                        raw.push(format!("{class}-><init>"));
                        let path = class.trim_start_matches('L').trim_end_matches(';').to_string();
                        if self.known.contains(&path) {
                            created.insert(target.into(), path);
                        }
                        known.remove(target);
                        origin.remove(target);
                        code.push_str(&format!("  {target} = new {};\n", self.class_name(class)));
                        continue;
                    }
                    "return-void" => "return".into(),
                    "check-cast" => continue,
                    "nop" => continue,
                    _ if op.starts_with("return") => format!("return {}", show(target)),
                    _ if op.starts_with("goto") => format!("goto {}", rest.trim_start_matches(':')),
                    _ if op.starts_with("iget") || op.starts_with("sget") => {
                        let object = if op.starts_with('i') {
                            show(parts.get(1).copied().unwrap_or(""))
                        } else {
                            String::new()
                        };
                        let field = parts.last().copied().unwrap_or("");
                        let (class, name) = field.split_once("->").unwrap_or(("", field));
                        let name = name.split(':').next().unwrap_or(name);
                        raw.push(field.to_string());
                        origin.insert(target.into(), format!("{}.{name}", simple(class)));
                        let from = if object.is_empty() { self.class_name(class) } else { object };
                        format!("{target} = {from}.{name}")
                    }
                    _ if op.starts_with("iput") || op.starts_with("sput") => {
                        let field = parts.last().copied().unwrap_or("");
                        let (class, name) = field.split_once("->").unwrap_or(("", field));
                        let object = if op.starts_with('i') {
                            show(parts.get(1).copied().unwrap_or(""))
                        } else {
                            self.class_name(class)
                        };
                        format!("{object}.{} = {}", name.split(':').next().unwrap_or(name), show(target))
                    }
                    _ if op.starts_with("if-") => {
                        let zero = op.ends_with('z');
                        let sign = match op.trim_start_matches("if-").trim_end_matches('z') {
                            "eq" => "==",
                            "ne" => "!=",
                            "lt" => "<",
                            "ge" => ">=",
                            "gt" => ">",
                            _ => "<=",
                        };
                        let right = if zero { "0".into() } else { show(parts.get(1).copied().unwrap_or("")) };
                        format!(
                            "if ({} {sign} {right}) goto {}",
                            show(target),
                            parts.last().copied().unwrap_or("").trim_start_matches(':')
                        )
                    }
                    _ if op.starts_with("move") => {
                        let from = parts.get(1).copied().unwrap_or("");
                        let value = show(from);
                        if let Some(o) = origin.get(from).cloned() {
                            origin.insert(target.into(), o);
                        }
                        if let Some(c) = created.get(from).cloned() {
                            created.insert(target.into(), c);
                        }
                        format!("{target} = {value}")
                    }
                    "throw" => format!("throw {}", show(target)),
                    _ => format!(
                        "{target} = {op}({})",
                        parts.iter().skip(1).map(|p| show(p)).collect::<Vec<_>>().join(", ")
                    ),
                }
            };
            if !op.starts_with("const") && !op.starts_with("if-") && !op.starts_with("iput") && !op.starts_with("sput") {
                known.remove(target);
                created.retain(|r, _| r != target || op.starts_with("move"));
            }
            code.push_str(&format!("  {line};\n"));
        }
        if let Some(call) = pending {
            code.push_str(&format!("  {call};\n"));
        }
        code.push_str("}\n");
        parsed.functions.push(Function {
            id: key,
            signature: display.clone(),
            name: display,
            owner: owner.into(),
            component: "kode Android".into(),
            role: Role::App,
            addresses: Vec::new(),
            size: body.len() as u64 * 8,
            effects: names::effects_of(raw.iter().map(String::as_str)),
            calls,
            passes,
            called_by: Vec::new(),
            strings,
            file: String::new(),
            error: None,
            handler: false,
            hidden: Vec::new(),
            code,
        });
    }

    fn class_name(&self, class: &str) -> String {
        let path = class.trim_start_matches('L').trim_end_matches(';');
        if self.known.contains(path) {
            dotted(class)
        } else {
            simple(class)
        }
    }

    fn link(&self, target: &str, class: &str, method: &str) -> Link {
        let path = class.trim_start_matches('L').trim_end_matches(';');
        let short = method.split('(').next().unwrap_or(method).trim_matches(['<', '>']);
        let own = self.methods.get(path).is_some_and(|m| m.iter().any(|m| m == method));
        Link {
            name: format!("{}.{short}", self.class_name(class)),
            id: own.then(|| target.to_string()),
            library: if own { String::new() } else { dotted(class) },
        }
    }
}

fn split_branches(path: &str, text: &str) -> Option<String> {
    let mut out = String::new();
    let mut found = false;
    let mut method: Option<(&str, Vec<&str>)> = None;
    for line in text.lines() {
        if let Some(head) = line.strip_prefix(".method ") {
            method = Some((head, Vec::new()));
        } else if line == ".end method" {
            let Some((head, body)) = method.take() else { continue };
            match branches(path, head, &body) {
                Some(split) => {
                    found = true;
                    out.push_str(&split);
                }
                None => {
                    out.push_str(&format!(".method {head}\n{}\n.end method\n", body.join("\n")));
                }
            }
        } else if let Some((_, body)) = &mut method {
            body.push(line);
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    found.then_some(out)
}

fn branches(path: &str, head: &str, body: &[&str]) -> Option<String> {
    let lines: Vec<&str> = body
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with(".line"))
        .collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with("packed-switch ") || l.starts_with(':') || l.starts_with("if-") || l.starts_with("goto"))?;
    let (register, table) = lines[at].strip_prefix("packed-switch ")?.split_once(", ")?;
    let field = format!("iget {register}, p0, L{path};->");
    if !lines[..at].iter().any(|l| l.starts_with(&field) && l.ends_with(":I")) {
        return None;
    }
    let mut labels: HashMap<&str, usize> = HashMap::new();
    for (i, l) in lines.iter().enumerate().filter(|(_, l)| l.starts_with(':')) {
        labels.entry(l).or_insert(i);
    }
    let start = *labels.get(table)? + 1;
    let first = lines.get(start)?.strip_prefix(".packed-switch ")?;
    let first = i64::from_str_radix(first.trim_start_matches("0x"), 16).ok()?;
    let cases: Vec<&str> = lines[start + 1..].iter().take_while(|l| l.starts_with(':')).copied().collect();
    let signature = head.split(' ').next_back()?;
    let modifiers = head.strip_suffix(signature)?;
    let (name, shape) = signature.split_once('(')?;
    let mut merged = format!(".method {head}\n{}\n", lines[..at].join("\n"));
    let mut slices = String::new();
    let mut targets: Vec<(String, usize)> = cases
        .iter()
        .enumerate()
        .filter_map(|(i, label)| Some((format!("{:#x}", first + i as i64), *labels.get(label)?)))
        .collect();
    targets.push(("lain".into(), at + 1));
    for (case, from) in targets {
        merged.push_str(&format!(":bila_{case}\ninvoke-virtual {{p0}}, L{path};->{name}#{case}({shape}\n"));
        let mut keep = vec![false; lines.len()];
        let mut todo = vec![from];
        while let Some(mut i) = todo.pop() {
            while i < lines.len() && !keep[i] {
                keep[i] = true;
                let line = lines[i];
                let label = line.rsplit(' ').next().unwrap_or("");
                if line.starts_with(".catch") || line.starts_with("if-") {
                    todo.extend(labels.get(label));
                } else if line.starts_with("goto") {
                    todo.extend(labels.get(label));
                    break;
                } else if line.starts_with("packed-switch ") || line.starts_with("sparse-switch ") {
                    if let Some(&t) = labels.get(label) {
                        let inner = lines[t + 1..].iter().take_while(|l| !l.starts_with(".end "));
                        todo.extend(inner.filter_map(|l| labels.get(l.rsplit(' ').next().unwrap_or(""))));
                    }
                } else if line.starts_with("return") || line.starts_with("throw ") {
                    break;
                }
                i += 1;
            }
        }
        let kept: Vec<&str> = lines.iter().zip(&keep).filter(|(_, k)| **k).map(|(l, _)| *l).collect();
        slices.push_str(&format!(
            ".method {modifiers}{name}#{case}({shape}\n{}\n{}\n.end method\n",
            lines[..at].join("\n"),
            kept.join("\n")
        ));
    }
    merged.push_str(".end method\n");
    Some(merged + &slices)
}

fn chosen(methods: &[String], method: &str, choice: Option<&String>) -> bool {
    let (name, _) = method.split_once('(').unwrap_or((method, ""));
    let base = name.split('#').next().unwrap_or(name);
    let has = |suffix: &str| methods.iter().any(|m| m.starts_with(&format!("{base}#{suffix}(")));
    if !has("lain") {
        return true;
    }
    match choice {
        None => !name.contains('#'),
        Some(c) if has(c) => name == format!("{base}#{c}"),
        Some(_) => name == format!("{base}#lain"),
    }
}

fn names_noise(target: &str) -> bool {
    [
        "Ljava/lang/Object;-><init>",
        "Ljava/lang/StringBuilder;",
        "Lkotlin/jvm/internal/",
        "Ljava/lang/Integer;->valueOf",
        "Ljava/lang/Boolean;->valueOf",
    ]
    .iter()
    .any(|n| target.starts_with(n))
}

fn binding_fields(class: &Class, resources: &Resources) -> HashMap<String, String> {
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut origin: HashMap<String, String> = HashMap::new();
    let mut arguments: Vec<Option<String>> = Vec::new();
    let mut fields = HashMap::new();
    let mut last: Option<String> = None;
    let mut method = "";
    for line in class.text.lines().map(str::trim) {
        if let Some(head) = line.strip_prefix(".method ") {
            method = head.split(' ').next_back().unwrap_or("");
            continue;
        }
        let (op, rest) = line.split_once(' ').unwrap_or((line, ""));
        let parts: Vec<&str> = rest.split(", ").collect();
        if method.starts_with("bind(") {
            if op.starts_with("const") {
                let id = parts
                    .get(1)
                    .and_then(|v| v.strip_prefix("0x"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok());
                if let Some(name) = id.and_then(|i| resources.ids.get(&i)).and_then(|n| n.strip_prefix("R.id.")) {
                    ids.insert(parts[0].into(), name.into());
                }
            } else if op.starts_with("invoke") {
                let (registers, target) = rest.split_once("}, ").unwrap_or(("", rest));
                let list = expand(registers.trim_start_matches('{'));
                if target.starts_with(&format!("L{};-><init>(", class.path)) {
                    arguments = list.iter().map(|r| origin.get(r).cloned()).collect();
                }
                last = list.iter().find_map(|r| ids.get(r).or_else(|| origin.get(r)).cloned());
            } else if op.starts_with("move-result") {
                match last.take() {
                    Some(name) => origin.insert(rest.into(), name),
                    None => origin.remove(rest),
                };
                ids.remove(rest);
            } else if op.starts_with("move-object") && parts.len() == 2 {
                if let Some(name) = origin.get(parts[1]).cloned() {
                    origin.insert(parts[0].into(), name);
                }
            }
        }
    }
    let mut inside = false;
    for line in class.text.lines().map(str::trim) {
        if line.starts_with(".method ") {
            inside = line.contains("constructor <init>(");
        } else if inside && line.starts_with("iput-object") {
            let rest = line.split_once(' ').map_or("", |p| p.1);
            let register = rest.split(", ").next().unwrap_or("");
            let field = rest.split("->").nth(1).and_then(|f| f.split(':').next()).unwrap_or("");
            let index = register.strip_prefix('p').and_then(|n| n.parse::<usize>().ok());
            if let Some(Some(id)) = index.and_then(|i| arguments.get(i)) {
                fields.insert(format!("{}.{field}", simple(&class.path)), id.clone());
            }
        }
    }
    fields
}

fn control_texts(root: &Path, resources: &Resources) -> HashMap<String, String> {
    let mut found = HashMap::new();
    for entry in fs::read_dir(root.join("res/layout")).into_iter().flatten().flatten() {
        let Ok(text) = fs::read_to_string(entry.path()) else { continue };
        let Ok(doc) = roxmltree::Document::parse(&text) else { continue };
        for n in doc.descendants() {
            let Some(id) = n.attribute((ANDROID, "id")) else { continue };
            let label = ["text", "contentDescription", "hint"].iter().find_map(|key| {
                n.descendants()
                    .filter_map(|d| d.attribute((ANDROID, *key)))
                    .map(|v| resources.text(v))
                    .find(|v| classify(v) == Kind::Text && !v.starts_with('@'))
            });
            if let Some(label) = label {
                found.entry(id.rsplit('/').next().unwrap_or(id).to_string()).or_insert(label);
            }
        }
    }
    found
}

fn expand(registers: &str) -> Vec<String> {
    if let Some((from, to)) = registers.split_once(" .. ") {
        let kind = &from[..1];
        if let (Ok(a), Ok(b)) = (from[1..].parse::<u32>(), to[1..].parse::<u32>()) {
            return (a..=b).map(|n| format!("{kind}{n}")).collect();
        }
    }
    registers.split(", ").filter(|r| !r.is_empty()).map(String::from).collect()
}

fn types(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = args.chars().peekable();
    let mut array = String::new();
    while let Some(c) = chars.next() {
        let name = match c {
            '[' => {
                array.push_str("[]");
                continue;
            }
            'L' => {
                let mut name = String::from("L");
                for c in chars.by_ref() {
                    name.push(c);
                    if c == ';' {
                        break;
                    }
                }
                name
            }
            'I' => "int".into(),
            'Z' => "boolean".into(),
            'J' => "long".into(),
            'F' => "float".into(),
            'D' => "double".into(),
            'B' => "byte".into(),
            'C' => "char".into(),
            'S' => "short".into(),
            other => other.to_string(),
        };
        out.push(format!("{name}{array}"));
        array.clear();
    }
    out
}

fn layout(root: &Path, name: &str, resources: &Resources) -> Option<Section> {
    let text = fs::read_to_string(root.join("res/layout").join(format!("{name}.xml"))).ok()?;
    let doc = roxmltree::Document::parse(&text).ok()?;
    let mut section = Section {
        name: format!("tata letak {name}"),
        ..Section::default()
    };
    for n in doc.descendants().filter(|n| n.is_element()) {
        let tag = n.tag_name().name().rsplit('.').next().unwrap_or("").to_string();
        let id = n.attribute((ANDROID, "id")).map(|i| i.rsplit('/').next().unwrap_or(i).to_string());
        if let Some(id) = &id {
            section.controls.push(format!("{tag} #{id}"));
        } else if tag == "include" {
            section.controls.push(format!("menyertakan {}", n.attribute("layout").unwrap_or("")));
        }
        for key in ["text", "hint", "contentDescription", "title"] {
            if let Some(value) = n.attribute((ANDROID, key)) {
                let value = resources.text(value);
                if classify(&value) != Kind::Skip && !section.texts.contains(&value) {
                    section.texts.push(value);
                }
            }
        }
        if let Some(src) = n.attribute((ANDROID, "src")) {
            section.icons.push(src.into());
        }
        if let Some(method) = n.attribute((ANDROID, "onClick")) {
            section.actions.push(Action {
                label: id.unwrap_or(tag),
                handler: None,
                does: vec![method.into()],
            });
        }
    }
    section.icons.dedup();
    Some(section)
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

pub fn read(root: &Path, dossier: &mut Dossier) -> Result<(), String> {
    let manifest = fs::read_to_string(root.join("AndroidManifest.xml")).map_err(|e| format!("Manifest tidak terbaca: {e}"))?;
    let doc = roxmltree::Document::parse(&manifest).map_err(|e| format!("Manifest rusak: {e}"))?;
    let resources = Resources::load(root);
    let package = doc.root_element().attribute("package").unwrap_or("").to_string();
    dossier.overview.identifier = package.clone();
    if let Some(label) = doc
        .descendants()
        .find(|n| n.has_tag_name("application"))
        .and_then(|n| n.attribute((ANDROID, "label")))
    {
        let label = resources.text(label);
        if !label.starts_with('@') {
            dossier.overview.name = label;
        }
    }
    let mut components: Vec<(String, String, String)> = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        let tag = n.tag_name().name();
        let name = n.attribute((ANDROID, "name")).unwrap_or("");
        match tag {
            "uses-permission" => dossier.fact("Izin yang diminta", name),
            "activity" | "service" | "receiver" | "provider" => {
                let full = if name.starts_with('.') {
                    format!("{package}{name}")
                } else {
                    name.to_string()
                };
                let actions: Vec<&str> = n
                    .descendants()
                    .filter(|d| d.has_tag_name("action"))
                    .filter_map(|d| d.attribute((ANDROID, "name")))
                    .collect();
                if !is_library(&full.replace('.', "/")) {
                    let exported = if n.attribute((ANDROID, "exported")) == Some("true") {
                        ", bisa dipanggil aplikasi lain"
                    } else {
                        ""
                    };
                    dossier.fact(
                        "Komponen Android",
                        format!(
                            "{tag} {full}{exported}{}",
                            if actions.is_empty() {
                                String::new()
                            } else {
                                format!(" [{}]", actions.join(", "))
                            }
                        ),
                    );
                }
                components.push((tag.into(), full, actions.join(" ")));
            }
            "data" => {
                if let Some(scheme) = n.attribute((ANDROID, "scheme")) {
                    dossier.fact(
                        "Skema tautan yang dibuka",
                        format!("{scheme}://{}", n.attribute((ANDROID, "host")).unwrap_or("")),
                    );
                }
            }
            "uses-sdk" => {}
            _ => {}
        }
    }
    dossier.sources.push(("android/AndroidManifest.xml".into(), manifest.clone()));
    if let Ok(info) = fs::read_to_string(root.join("apktool.yml")) {
        for key in ["versionName", "minSdkVersion", "targetSdkVersion"] {
            if let Some(value) = info.lines().find_map(|l| l.trim().strip_prefix(&format!("{key}:"))) {
                let value = value.trim().trim_matches(['\'', '"']);
                if key == "versionName" {
                    dossier.overview.version = value.into();
                } else {
                    dossier.fact("Versi Android", format!("{key} {value}"));
                }
            }
        }
    }

    let names: Vec<String> = components.iter().map(|c| c.1.clone()).collect();
    let mut classes = app_classes(root, &package, &names);
    for class in &mut classes {
        if let Some(text) = split_branches(&class.path, &class.text) {
            class.text = text;
        }
    }
    let known: HashSet<String> = classes.iter().map(|c| c.path.clone()).collect();
    let methods: HashMap<String, Vec<String>> = classes
        .iter()
        .map(|c| {
            let list = c
                .text
                .lines()
                .filter_map(|l| l.strip_prefix(".method "))
                .filter_map(|l| l.split(' ').next_back())
                .map(String::from)
                .collect();
            (c.path.clone(), list)
        })
        .collect();
    let handlers: HashMap<String, Vec<String>> = methods.clone();
    let reader = Reader {
        resources: &resources,
        known: &known,
        methods: &handlers,
    };
    let mut clicks = Vec::new();
    let mut shows: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut opens: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut functions = Vec::new();
    for class in &classes {
        let mut parsed = reader.class(class);
        functions.append(&mut parsed.functions);
        clicks.append(&mut parsed.clicks);
        for (owner, layout) in parsed.shows {
            add(&mut shows, owner, layout);
        }
        for (owner, target) in parsed.opens {
            if target != owner {
                add(&mut opens, target, owner);
            }
        }
        for binding in class.text.split("/databinding/").skip(1) {
            let name = binding.split("Binding;").next().unwrap_or("");
            if name.len() < 60 && name.chars().all(char::is_alphanumeric) && !class.path.contains("/databinding/") {
                add(&mut shows, dotted(class.path.split('$').next().unwrap_or(&class.path)), snake(name));
            }
        }
    }
    for f in &mut functions {
        if components.iter().any(|c| c.0 == "activity" && c.1 == f.owner) {
            f.role = Role::Ui;
        }
    }
    crate::native::link_callers(&mut functions);

    let mut used: HashSet<String> = HashSet::new();
    let mut owners: Vec<(String, String)> = components
        .iter()
        .filter(|c| c.0 == "activity" && !is_library(&c.1.replace('.', "/")))
        .map(|c| {
            (
                c.1.clone(),
                if c.2.contains("intent.action.MAIN") {
                    "Activity pertama yang dibuka".into()
                } else {
                    "Activity di AndroidManifest".into()
                },
            )
        })
        .collect();
    for owner in shows.keys() {
        if !owners.iter().any(|o| &o.0 == owner) && !owner.contains(".databinding.") {
            owners.push((owner.clone(), "kelas yang memakai tata letak".into()));
        }
    }
    let graph = Graph::new(&functions);
    let fields: HashMap<String, String> = classes
        .iter()
        .filter(|c| c.path.ends_with("Binding"))
        .flat_map(|c| binding_fields(c, &resources))
        .collect();
    let texts = control_texts(root, &resources);
    for (owner, evidence) in owners {
        let mut screen = Screen {
            name: owner.clone(),
            component: "kode Android".into(),
            evidence,
            sections: Vec::new(),
            opened_by: opens.get(&owner).cloned().unwrap_or_default(),
        };
        for name in shows.get(&owner).into_iter().flatten() {
            if let Some(section) = layout(root, name, &resources) {
                used.insert(name.clone());
                screen.sections.push(section);
            }
        }
        let mut code = Section {
            name: "teks dan aksi di kode".into(),
            ..Section::default()
        };
        for f in functions.iter().filter(|f| f.owner == owner) {
            for s in f.strings.iter().filter(|s| classify(s) == Kind::Text && s.contains(' ')) {
                if !code.texts.contains(s) {
                    code.texts.push(s.clone());
                }
            }
        }
        for click in clicks.iter().filter(|c| c.owner == owner) {
            let handler = &click.handler;
            let (steps, _) = graph.walk(handler);
            let mut does = flows::summary(&steps);
            if let Some(f) = graph.get(handler) {
                does.extend(f.effects.iter().cloned());
            }
            if does.is_empty() {
                does.push(if handler.is_empty() {
                    "penangan klik tidak ditemukan".into()
                } else {
                    graph.get(handler).map_or_else(|| dotted(handler), untraced)
                });
            }
            let split = handler.replacen('(', "#lain(", 1);
            if !handler.contains('#') && graph.get(&split).is_some() {
                does = vec!["satu penangan dipakai banyak tombol; cabang untuk tombol ini tidak terbaca, lihat kodenya".into()];
            } else if !click.choice.is_empty() && !handler.contains('#') {
                does.push(format!("hanya cabang {} dari penangan gabungan ini yang berlaku", click.choice));
            }
            let id = fields.get(&click.label).unwrap_or(&click.label);
            code.actions.push(Action {
                label: texts.get(id).map_or_else(|| id.clone(), |t| format!("{t} (#{id})")),
                handler: (!handler.is_empty()).then(|| handler.clone()),
                does,
            });
        }
        if !code.texts.is_empty() || !code.actions.is_empty() {
            screen.sections.push(code);
        }
        dossier.screens.push(screen);
    }
    let mut rest = Vec::new();
    for entry in fs::read_dir(root.join("res/layout")).into_iter().flatten().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let name = file.trim_end_matches(".xml").to_string();
        if LIBRARY_LAYOUTS.iter().any(|l| name.starts_with(l)) {
            continue;
        }
        if let Ok(text) = fs::read_to_string(entry.path()) {
            dossier.sources.push((format!("android/layout/{file}"), text));
        }
        if !used.contains(&name) {
            rest.extend(layout(root, &name, &resources).filter(|s| !s.texts.is_empty() || !s.controls.is_empty()));
        }
    }
    if !rest.is_empty() {
        rest.sort_by(|a, b| a.name.cmp(&b.name));
        dossier.screens.push(Screen {
            name: "Tata letak lain".into(),
            component: "kode Android".into(),
            evidence: "berkas tata letak yang pemakainya belum ditemukan".into(),
            sections: rest,
            opened_by: Vec::new(),
        });
    }
    let texts: BTreeMap<&String, &String> = resources.strings.iter().collect();
    dossier
        .sources
        .push(("android/teks.json".into(), serde_json::to_string_pretty(&texts).unwrap_or_default()));
    if functions.is_empty() {
        dossier.gap(
            "Kode Android",
            "Tidak ada kelas milik aplikasi yang ditemukan di smali.",
            "Aplikasi mungkin dibungkus pelindung atau kodenya ada di pustaka native.",
        );
    }
    dossier.functions.append(&mut functions);
    Ok(())
}

fn add(map: &mut BTreeMap<String, Vec<String>>, key: String, value: String) {
    let list = map.entry(key).or_default();
    if !list.contains(&value) {
        list.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smali_becomes_readable_and_keeps_calls() {
        let text = ".class public La/B;\n.super Landroid/app/Activity;\n.method public onClick(Landroid/view/View;)V\n    .locals 2\n    const-string v0, \"Halo\"\n    invoke-static {p0, v0}, La/B;->show(Landroid/view/View;Ljava/lang/String;)I\n    move-result v1\n    if-eqz v1, :cond_0\n    new-instance v0, Ljava/net/URL;\n    :cond_0\n    return-void\n.end method\n.method static show(Landroid/view/View;Ljava/lang/String;)I\n    const/4 v0, 0x1\n    return v0\n.end method\n";
        let class = Class {
            path: "a/B".into(),
            text: text.into(),
        };
        let known = HashSet::from(["a/B".to_string()]);
        let methods = HashMap::from([("a/B".to_string(), vec!["show(Landroid/view/View;Ljava/lang/String;)I".to_string()])]);
        let resources = Resources::default();
        let parsed = Reader {
            resources: &resources,
            known: &known,
            methods: &methods,
        }
        .class(&class);
        let f = &parsed.functions[0];
        assert_eq!(f.name, "a.B.onClick(View)");
        assert_eq!(f.strings, ["Halo"]);
        assert_eq!(f.effects, ["mengakses jaringan"]);
        assert_eq!(f.calls[0].id.as_deref(), Some("La/B;->show(Landroid/view/View;Ljava/lang/String;)I"));
        assert!(f.code.contains("v1 = a.B.show(this, \"Halo\");"), "{}", f.code);
        assert!(f.code.contains("if (v1 == 0) goto cond_0;"));
        assert!(parsed.functions[1].code.contains("return 0x1;"));
    }

    #[test]
    fn merged_click_handlers_are_split_per_button() {
        let text = ".class La/b;\n.method public onClick(Landroid/view/View;)V\n iget p1, p0, La/b;->x:I\n packed-switch p1, :pswitch_data_0\n invoke-static {}, La/c;->last()V\n return-void\n :pswitch_0\n invoke-static {}, La/c;->first()V\n goto :goto_0\n :pswitch_1\n invoke-static {}, La/c;->second()V\n :goto_0\n return-void\n :pswitch_data_0\n .packed-switch 0x0\n :pswitch_0\n :pswitch_1\n .end packed-switch\n.end method\n";
        let split = split_branches("a/b", text).unwrap();
        let part = |name: &str| {
            split
                .split(".method ")
                .find(|m| m.contains(&format!("onClick#{name}(")) && !m.contains(":bila_"))
                .unwrap()
                .to_string()
        };
        assert!(part("0x0").contains("first") && !part("0x0").contains("second") && !part("0x0").contains("last"));
        assert!(part("0x1").contains("second") && !part("0x1").contains("first"));
        assert!(part("lain").contains("last") && !part("lain").contains("first"));
        let methods: Vec<String> = ["onClick(V)V", "onClick#0x0(V)V", "onClick#lain(V)V"].map(String::from).to_vec();
        assert!(chosen(&methods, "onClick#0x0(V)V", Some(&"0x0".into())));
        assert!(chosen(&methods, "onClick#lain(V)V", Some(&"0x7".into())));
        assert!(!chosen(&methods, "onClick(V)V", Some(&"0x0".into())));
    }

    #[test]
    fn obfuscated_binding_fields_get_their_ids_back() {
        let text = ".method public static bind(Landroid/view/View;)La/XBinding;\n const v0, 0x7f0a0001\n invoke-static {p0, v0}, Lj/b;->o(Landroid/view/View;I)Landroid/view/View;\n move-result-object v1\n check-cast v1, Landroid/widget/Button;\n new-instance v2, La/XBinding;\n invoke-direct {v2, p0, v1}, La/XBinding;-><init>(Landroid/view/View;Landroid/widget/Button;)V\n.end method\n.method private constructor <init>(Landroid/view/View;Landroid/widget/Button;)V\n iput-object p2, p0, La/XBinding;->b:Landroid/widget/Button;\n.end method\n";
        let resources = Resources {
            ids: HashMap::from([(0x7f0a0001, "R.id.retry_btn".to_string())]),
            ..Resources::default()
        };
        let fields = binding_fields(
            &Class {
                path: "a/XBinding".into(),
                text: text.into(),
            },
            &resources,
        );
        assert_eq!(fields.get("XBinding.b").map(String::as_str), Some("retry_btn"));
    }

    #[test]
    fn binding_names_match_layout_files() {
        assert_eq!(snake("ActivitySponsor"), "activity_sponsor");
        assert_eq!(expand("v0 .. v2"), ["v0", "v1", "v2"]);
        assert_eq!(types("I[Ljava/lang/String;Z"), ["int", "Ljava/lang/String;[]", "boolean"]);
    }
}
