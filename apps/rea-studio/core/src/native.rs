use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ghidra::{Export, RawFunction, RawLink};
use crate::model::{Function, Link, Role};
use crate::names::{self, Cleaner, Names};
use crate::tools;

const CLUSTER: u64 = 0x4000;

pub struct Program {
    pub functions: Vec<Function>,
    pub loose_strings: Vec<String>,
}

struct Draft {
    canonical: String,
    owner: String,
    generated: bool,
    thunk: bool,
    unnamed: bool,
    library: bool,
}

fn readable_classes(export: &mut Export) {
    let token = regex::Regex::new(r"_Tt[CGOVP]\w+").unwrap();
    let mut found: HashSet<String> = HashSet::new();
    for f in &export.functions {
        for text in [&f.symbol, &f.name]
            .into_iter()
            .chain(&f.code)
            .chain(f.calls.iter().chain(&f.uses).map(|l| &l.name))
        {
            found.extend(token.find_iter(text).map(|m| m.as_str().to_string()));
        }
    }
    let raw: Vec<String> = found.into_iter().collect();
    if raw.is_empty() {
        return;
    }
    let Some(plain) = tools::swift_demangle(&raw, true) else { return };
    let names: HashMap<String, String> = raw.into_iter().zip(plain).collect();
    let swap = |text: &mut String| {
        if text.contains("_Tt") {
            *text = token
                .replace_all(text, |c: &regex::Captures| names.get(&c[0]).cloned().unwrap_or_else(|| c[0].to_string()))
                .into_owned();
        }
    };
    for f in &mut export.functions {
        swap(&mut f.symbol);
        swap(&mut f.name);
        f.code.iter_mut().for_each(&swap);
        f.calls.iter_mut().chain(&mut f.uses).for_each(|l| swap(&mut l.name));
    }
}

pub fn build(component: &str, mut export: Export) -> Program {
    readable_classes(&mut export);
    let cleaner = Cleaner::default();
    let mut symbols: HashSet<String> = HashSet::new();
    for f in &export.functions {
        symbols.insert(f.symbol.clone());
        for link in f.calls.iter().chain(&f.uses) {
            symbols.insert(names::split_library(&link.name).1.to_string());
        }
        symbols.extend(cleaner.symbols(f.code.as_deref().unwrap_or("")));
    }
    let names = Names::build(symbols.into_iter());
    let frameworks: HashSet<String> = export
        .functions
        .iter()
        .flat_map(|f| f.calls.iter().chain(&f.uses))
        .filter(|l| l.external)
        .map(|l| names::split_library(&l.name).0)
        .collect();
    let mut drafts: Vec<Draft> = export.functions.iter().map(|f| draft(f, &names, &frameworks)).collect();
    adopt_unnamed(&export.functions, &mut drafts);

    let mut ids: HashSet<String> = HashSet::new();
    let mut by_address: HashMap<&str, usize> = HashMap::new();
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    let mut group_of: HashMap<String, usize> = HashMap::new();
    let mut order: Vec<usize> = (0..drafts.len()).collect();
    order.sort_by_key(|&i| drafts[i].thunk);
    let mut placed: Vec<usize> = vec![0; drafts.len()];
    for i in order {
        let d = &drafts[i];
        let raw = &export.functions[i];
        let key = if d.unnamed || !names::is_swift(&raw.symbol) {
            raw.addr.clone()
        } else {
            format!("{}|{}", d.owner, d.canonical)
        };
        let slot = *group_of.entry(key).or_insert_with(|| {
            let base = format!("{component}#{}", d.canonical);
            let id = if ids.contains(&base) { format!("{base}@{}", raw.addr) } else { base };
            ids.insert(id.clone());
            groups.push((id, Vec::new()));
            groups.len() - 1
        });
        groups[slot].1.push(i);
        placed[i] = slot;
    }
    for (i, f) in export.functions.iter().enumerate() {
        by_address.insert(&f.addr, i);
    }

    let resolve = |link: &RawLink| -> Option<Link> {
        if let Some(&i) = by_address.get(link.addr.as_str()) {
            if drafts[i].generated {
                return None;
            }
            return Some(Link {
                name: drafts[i].canonical.clone(),
                id: Some(groups[placed[i]].0.clone()),
                library: String::new(),
            });
        }
        let (library, symbol) = names::split_library(&link.name);
        if names::is_plumbing(symbol) {
            return None;
        }
        let readable = names::readable_symbol(&names, symbol);
        if names::is_plumbing(&readable) {
            return None;
        }
        Some(Link {
            name: names::shorten(&readable, 160),
            id: None,
            library,
        })
    };

    let mut functions = Vec::with_capacity(groups.len());
    for (id, members) in &groups {
        let lead = &drafts[members[0]];
        let raw = &export.functions[members[0]];
        let mut code = String::new();
        let mut hidden = Vec::new();
        let mut calls = Vec::new();
        let mut passes = Vec::new();
        let mut strings: Vec<String> = Vec::new();
        let mut errors = Vec::new();
        for &i in members {
            let f = &export.functions[i];
            extend(&mut calls, f.calls.iter().filter_map(resolve), id);
            extend(&mut passes, f.uses.iter().filter_map(resolve), id);
            for s in &f.strings {
                if !strings.contains(&s.value) {
                    strings.push(s.value.clone());
                }
            }
            errors.extend(f.error.clone());
            if members.len() > 1 && i != members[0] && is_forwarder(f, &drafts[i]) {
                continue;
            }
            if let Some(body) = &f.code {
                if members.len() > 1 {
                    code.push_str(&format!("/* bagian {} */\n", f.addr));
                }
                code.push_str(&cleaner.clean(body, &names, &mut hidden));
            }
        }
        passes.retain(|p| !calls.contains(p));
        let effects = names::effects_of(calls.iter().chain(&passes).filter(|l| l.id.is_none()).map(|l| l.name.as_str()));
        functions.push(Function {
            id: id.clone(),
            name: lead.canonical.clone(),
            owner: lead.owner.clone(),
            component: component.into(),
            role: if lead.library || lead.generated {
                Role::Library
            } else if lead.unnamed {
                Role::Unnamed
            } else {
                Role::App
            },
            addresses: members.iter().map(|&i| export.functions[i].addr.clone()).collect(),
            signature: if names::is_swift(&raw.symbol) {
                lead.canonical.clone()
            } else {
                raw.signature.clone()
            },
            size: members.iter().map(|&i| export.functions[i].size).sum(),
            calls,
            passes,
            called_by: Vec::new(),
            strings,
            effects,
            file: String::new(),
            error: errors.into_iter().next(),
            handler: members.iter().any(|&i| names.is_handler(&export.functions[i].symbol)),
            hidden,
            code,
        });
    }
    link_nested(&mut functions);
    link_callers(&mut functions);
    Program {
        functions,
        loose_strings: export.loose_strings,
    }
}

fn link_nested(functions: &mut [Function]) {
    let reached: HashSet<String> = functions
        .iter()
        .flat_map(|f| f.calls.iter().chain(&f.passes))
        .filter_map(|l| l.id.clone())
        .collect();
    let by_name: HashMap<String, usize> = functions.iter().enumerate().map(|(i, f)| (f.name.clone(), i)).collect();
    for i in 0..functions.len() {
        let f = &functions[i];
        if reached.contains(&f.id) || !f.name.starts_with("closure #") {
            continue;
        }
        let Some((_, parent)) = f.name.split_once(" in ") else { continue };
        if let Some(&at) = by_name.get(parent) {
            let link = Link {
                name: f.name.clone(),
                id: Some(f.id.clone()),
                library: String::new(),
            };
            functions[at].passes.push(link);
        }
    }
}

pub fn link_callers(functions: &mut [Function]) {
    let mut callers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in functions.iter().filter(|f| f.role != Role::Library) {
        for link in f.calls.iter().chain(&f.passes) {
            if let Some(id) = &link.id {
                let list = callers.entry(id.clone()).or_default();
                if !list.contains(&f.id) {
                    list.push(f.id.clone());
                }
            }
        }
    }
    for f in functions {
        f.called_by = callers.remove(&f.id).unwrap_or_default();
    }
}

fn extend(target: &mut Vec<Link>, links: impl Iterator<Item = Link>, own: &str) {
    for link in links {
        if link.id.as_deref() != Some(own) && !target.contains(&link) {
            target.push(link);
        }
    }
}

fn is_forwarder(f: &RawFunction, draft: &Draft) -> bool {
    draft.thunk && f.size <= 48
}

fn draft(f: &RawFunction, names: &Names, frameworks: &HashSet<String>) -> Draft {
    if f.default_name {
        return Draft {
            canonical: f.name.clone(),
            owner: String::new(),
            generated: false,
            thunk: false,
            unnamed: true,
            library: false,
        };
    }
    let swift = names::is_swift(&f.symbol);
    let readable = if swift {
        names.readable(&f.symbol)
    } else if f.symbol.starts_with("-[") || f.symbol.starts_with("+[") {
        f.symbol.clone()
    } else {
        f.name.clone()
    };
    let parsed = names::parse(&readable);
    let library = if swift {
        names::swift_module(&f.symbol).is_none_or(|m| frameworks.contains(&m) || is_apple(&m))
    } else {
        names::is_library_owner(&parsed.owner) || names::is_plumbing(&readable)
    };
    let mut owner = parsed.owner;
    if owner.is_empty() {
        owner = if swift {
            names::swift_module(&f.symbol).unwrap_or_default()
        } else {
            "Fungsi umum".into()
        };
    }
    Draft {
        canonical: parsed.canonical,
        owner,
        generated: parsed.generated,
        thunk: parsed.thunk,
        unnamed: false,
        library,
    }
}

fn is_apple(module: &str) -> bool {
    matches!(
        module,
        "SwiftUI"
            | "SwiftUICore"
            | "Foundation"
            | "FoundationEssentials"
            | "Combine"
            | "AppKit"
            | "UIKit"
            | "Dispatch"
            | "CoreGraphics"
            | "WidgetKit"
            | "Observation"
            | "Charts"
            | "SwiftData"
            | "os"
            | "Swift"
            | "AppIntents"
            | "MapKit"
            | "UniformTypeIdentifiers"
            | "CoreFoundation"
            | "ObjectiveC"
            | "Network"
            | "RegexBuilder"
    )
}

fn adopt_unnamed(raw: &[RawFunction], drafts: &mut [Draft]) {
    let index: HashMap<&str, usize> = raw.iter().enumerate().map(|(i, f)| (f.addr.as_str(), i)).collect();
    let mut callers: Vec<Vec<usize>> = vec![Vec::new(); raw.len()];
    for (i, f) in raw.iter().enumerate() {
        for link in f.calls.iter().chain(&f.uses) {
            if let Some(&target) = index.get(link.addr.as_str()) {
                callers[target].push(i);
            }
        }
    }
    for _ in 0..4 {
        let mut changes = Vec::new();
        for (i, list) in callers.iter().enumerate() {
            if !drafts[i].unnamed || !drafts[i].owner.is_empty() || list.is_empty() {
                continue;
            }
            let first = &drafts[list[0]];
            if !first.owner.is_empty() && !first.library && list.iter().all(|&c| drafts[c].owner == first.owner) {
                changes.push((i, first.owner.clone()));
            }
        }
        if changes.is_empty() {
            break;
        }
        for (i, owner) in changes {
            drafts[i].owner = owner;
        }
    }
    for (i, d) in drafts.iter_mut().enumerate() {
        if d.owner.is_empty() {
            let address = raw[i].addr.rsplit(':').next().unwrap_or("");
            let at = u64::from_str_radix(address, 16).unwrap_or(0);
            d.owner = format!("tanpa_nama_{:x}", at / CLUSTER * CLUSTER);
        }
    }
}
