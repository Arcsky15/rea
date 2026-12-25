use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::ui::{classify, Kind};

const LONGEST: usize = 60_000;
const LOOK_BACK: usize = 30_000;
const EVENTS: [&str; 14] = [
    "click",
    "press",
    "submit",
    "change",
    "input",
    "select",
    "checkedchange",
    "valuechange",
    "doubleclick",
    "dblclick",
    "contextmenu",
    "drop",
    "tap",
    "confirm",
];
const TEXT_KEYS: [&str; 14] = [
    "children",
    "label",
    "title",
    "placeholder",
    "aria-label",
    "tooltip",
    "description",
    "text",
    "message",
    "heading",
    "subtitle",
    "alt",
    "$_tree",
    "defaultMessage",
];
const LABEL_KEYS: [&str; 7] = ["aria-label", "label", "title", "placeholder", "tooltip", "alt", "text"];
const FIELDS: [&str; 6] = ["button", "input", "select", "textarea", "a", "form"];
const PLUMBING: [&str; 34] = [
    "function",
    "return",
    "switch",
    "while",
    "catch",
    "typeof",
    "await",
    "async",
    "preventDefault",
    "stopPropagation",
    "stopImmediatePropagation",
    "filter",
    "forEach",
    "find",
    "includes",
    "some",
    "every",
    "join",
    "slice",
    "split",
    "trim",
    "push",
    "concat",
    "then",
    "finally",
    "toString",
    "String",
    "Number",
    "Boolean",
    "Error",
    "useCallback",
    "useMemo",
    "bind",
    "call",
];

static CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:jsxs?|jsxDEV|createElement|create(?:Element)?VNode|create(?:Element)?Block)\)?\(").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<([A-Za-z][\w.:-]*)[\s/>]").unwrap());
static OWNER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:export\s+(?:default\s+)?)?(?:(?:async\s+)?function\s*\*?\s*([\w$]+)|(?:const|let|var)\s+([A-Z][\w$]*)\s*=)").unwrap()
});
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_$][\w$]*$").unwrap());
static CACHED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w$]+\[\d+\]").unwrap());
static CALLED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([A-Za-z_$][\w$]*)\s*\(").unwrap());
static BRACED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[{?:(]\s*["'`]([^"'`{}<>\n]{2,300})["'`]"#).unwrap());
static PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w$]+(?:\??\.[\w$]+)*\??\.([\w$]{4,})$").unwrap());
static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([A-Za-z_$][\w$]*)\s*=\s*[\w$.]*\(?\s*$").unwrap());

#[derive(Debug, Default)]
pub struct Act {
    pub label: String,
    pub event: String,
    pub body: String,
    pub uses: Vec<(String, Use)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Use {
    Code(String),
    Prop(String),
    State(String),
}

#[derive(Debug, Default)]
pub struct Part {
    pub owner: String,
    pub controls: Vec<String>,
    pub texts: Vec<String>,
    pub acts: Vec<Act>,
    pub loose: Vec<(String, String)>,
}

impl Part {
    pub fn title(&self) -> String {
        let first = || self.acts.iter().map(|a| &a.label).find(|l| !l.is_empty()).or(self.texts.first());
        if self.owner.len() > 3 {
            return self.owner.clone();
        }
        match self.texts.iter().find(|t| t.contains(' ')).or_else(first) {
            Some(text) => format!("bagian “{}”", text.chars().take(48).collect::<String>().trim()),
            None if self.owner.is_empty() => "isi".into(),
            None => format!("bagian {}", self.owner),
        }
    }

    fn text(&mut self, value: String) {
        if !self.texts.contains(&value) && self.texts.len() < 200 {
            self.texts.push(value);
        }
    }

    fn act(&mut self, act: Act) {
        if !self.acts.iter().any(|a| a.label == act.label && a.body == act.body) {
            self.acts.push(act);
        }
    }
}

fn after(b: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    match b[i] {
        quote @ (b'"' | b'\'') => {
            while j < b.len() && b[j] != quote && b[j] != b'\n' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            j + 1
        }
        b'`' => {
            while j < b.len() && b[j] != b'`' {
                j = match b[j] {
                    b'\\' => j + 2,
                    b'$' if b.get(j + 1) == Some(&b'{') => close(b, j + 1),
                    _ => j + 1,
                };
            }
            j + 1
        }
        b'/' if b.get(j) == Some(&b'/') => {
            while j < b.len() && b[j] != b'\n' {
                j += 1;
            }
            j
        }
        b'/' if b.get(j) == Some(&b'*') => {
            j += 1;
            while j + 1 < b.len() && (b[j] != b'*' || b[j + 1] != b'/') {
                j += 1;
            }
            j + 2
        }
        _ => j,
    }
    .min(b.len())
}

fn close(b: &[u8], open: usize) -> usize {
    let mut depth = 0;
    let mut i = open;
    while i < b.len() && i - open < LONGEST {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i = after(b, i);
    }
    i.min(b.len())
}

fn until(b: &[u8], start: usize, end: usize, stops: &[u8]) -> usize {
    let mut i = start;
    while i < end {
        match b[i] {
            c if stops.contains(&c) => return i,
            b'(' | b'[' | b'{' => i = close(b, i),
            b')' | b']' | b'}' => return i,
            _ => i = after(b, i),
        }
    }
    end
}

fn pieces(b: &[u8], start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = start;
    while from < end {
        let to = until(b, from, end, b",").min(end);
        out.push((from, to));
        from = to + 1;
    }
    out
}

fn part_of(text: &str, range: (usize, usize)) -> &str {
    text.get(range.0..range.1).unwrap_or("").trim()
}

fn key_at(text: &str, from: usize) -> Option<(&str, usize)> {
    let rest = text.get(from..)?;
    let lead = rest.len() - rest.trim_start().len();
    let rest = &rest[lead..];
    let (key, used) = match rest.chars().next()? {
        q @ ('"' | '\'' | '`') => {
            let end = rest[1..].find(q)?;
            (&rest[1..=end], end + 2)
        }
        _ => {
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))?;
            (&rest[..end], end)
        }
    };
    let tail = &rest[used..];
    let gap = tail.len() - tail.trim_start().len();
    (!key.is_empty() && tail[gap..].starts_with(':')).then_some((key, from + lead + used + gap + 1))
}

fn clean(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < raw.len() {
        if b[i] == b'\\' && i + 1 < raw.len() {
            match b[i + 1] {
                b'n' | b't' | b'r' => out.push(' '),
                c if c.is_ascii() && c != b'u' && c != b'x' => out.push(c as char),
                _ => out.push('\\'),
            }
            i += if b[i + 1].is_ascii() && b[i + 1] != b'u' && b[i + 1] != b'x' {
                2
            } else {
                1
            };
        } else if raw[i..].starts_with("${") {
            out.push_str("{…}");
            i = close(b, i + 1);
        } else {
            let c = raw[i..].chars().next().unwrap_or(' ');
            out.push(c);
            i += c.len_utf8();
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn visible(value: &str) -> bool {
    let first = value.chars().next();
    value.len() <= 600
        && value.chars().filter(|c| c.is_alphabetic()).count() >= 2
        && (first.is_some_and(|c| c.is_uppercase() || !c.is_ascii()) || value.contains(' '))
        && classify(value) == Kind::Text
}

fn literals(text: &str, range: (usize, usize)) -> Vec<String> {
    let b = text.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut stack: Vec<bool> = Vec::new();
    let mut shown = true;
    let mut i = range.0;
    while i < range.1 {
        match b[i] {
            b'{' => stack.push(shown),
            b'}' => shown = stack.pop().unwrap_or(true),
            _ => {}
        }
        if matches!(b[i], b'{' | b',') {
            if let Some((key, next)) = key_at(text, i + 1).filter(|_| !stack.is_empty()) {
                shown = stack.last().copied().unwrap_or(true) && TEXT_KEYS.contains(&key);
                i = next;
                continue;
            }
        }
        let next = after(b, i);
        if shown && matches!(b[i], b'"' | b'\'' | b'`') && next >= i + 2 {
            let before = text.get(range.0..i).unwrap_or("").trim_end();
            let behind = text.get(next..range.1).unwrap_or("").trim_start();
            let compared = before.ends_with("==") || behind.starts_with("==") || behind.starts_with("!=") || before.ends_with("case");
            let value = clean(text.get(i + 1..next - 1).unwrap_or(""));
            if !compared && visible(&value) && !out.contains(&value) {
                out.push(value);
            }
        }
        i = next.max(i + 1);
    }
    out
}

fn resolve(text: &str, range: (usize, usize), floor: usize, hops: usize) -> (usize, usize) {
    let value = part_of(text, range);
    if hops == 0 || !NAME.is_match(value) {
        return range;
    }
    origin(text, value, range.0, floor, hops).unwrap_or(range)
}

fn origin(text: &str, value: &str, at: usize, floor: usize, hops: usize) -> Option<(usize, usize)> {
    let mut low = floor.max(at.saturating_sub(LOOK_BACK));
    while !text.is_char_boundary(low) {
        low += 1;
    }
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'.');
    for (spot, _) in text.get(low..at).unwrap_or("").rmatch_indices(value) {
        let at = low + spot;
        if at > 0 && word(b[at - 1]) {
            continue;
        }
        let tail = &text[at + value.len()..];
        let gap = tail.len() - tail.trim_start().len();
        let sign = at + value.len() + gap;
        if tail[gap..].starts_with('(') && text[..at].trim_end().ends_with("function") {
            let body = text[sign..].find('{').map_or(sign, |o| sign + o);
            return Some((at, close(b, body)));
        }
        if !tail[gap..].starts_with('=') || matches!(b.get(sign + 1), Some(b'=' | b'>')) {
            continue;
        }
        let from = sign + 1;
        let to = until(b, from, text.len().min(from + LONGEST), b",;");
        let found = part_of(text, (from, to));
        if found.is_empty() || CACHED.is_match(found) {
            continue;
        }
        return Some(resolve(text, (from, to), floor, hops - 1));
    }
    None
}

fn meaning(text: &str, name: &str, at: usize, floor: usize) -> Option<Use> {
    let mut name = name;
    if let Some(found) = origin(text, name, at, floor, 3) {
        let body = part_of(text, found);
        if NAME.is_match(body) {
            name = body;
        } else if body.len() > 3 {
            return Some(Use::Code(body.chars().take(8000).collect()));
        }
    }
    let mut end = at.min(floor + LOOK_BACK);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let area = text.get(floor..end)?;
    let tail = |i: usize| area[i..].trim_start();
    let state = format!("{name}]");
    for (i, _) in area.match_indices(&state) {
        let head = area[..i].trim_end();
        let value = head.strip_suffix(',')?.rsplit(['[', ',']).next().unwrap_or("").trim();
        let rest: String = tail(i + state.len()).chars().take(60).collect();
        if rest.starts_with('=') && (rest.contains("useState") || rest.contains("useReducer")) {
            return Some(Use::State(value.to_string()));
        }
    }
    let given = format!(":{name}");
    for (i, _) in area.match_indices(&given) {
        let key = area[..i]
            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .next()
            .unwrap_or("");
        if key.len() > 3 && tail(i + given.len()).starts_with([',', '}', '=']) {
            return Some(Use::Prop(key.to_string()));
        }
    }
    None
}

fn short_names(code: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if NAME.is_match(code) {
        names.push(code.to_string());
    }
    for c in CALLED.captures_iter(code) {
        let start = c.get(1).map_or(0, |m| m.start());
        let name = c[1].to_string();
        if !code[..start].ends_with('.') && !PLUMBING.contains(&name.as_str()) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn act_of(text: &str, label: &str, event: String, range: (usize, usize), floor: usize) -> Act {
    let found = resolve(text, range, floor, 3);
    let body = part_of(text, found).to_string();
    let mut uses: Vec<(String, Use)> = Vec::new();
    let mut queue = vec![(body.clone(), 0)];
    while let Some((code, depth)) = queue.pop() {
        for name in short_names(&code) {
            if uses.len() >= 10 || uses.iter().any(|u| u.0 == name) {
                continue;
            }
            let Some(use_) = meaning(text, &name, found.0, floor) else { continue };
            if let Use::Code(inner) = &use_ {
                if depth < 1 {
                    queue.push((inner.clone(), depth + 1));
                }
            }
            uses.push((name, use_));
        }
    }
    Act {
        label: label.to_string(),
        event,
        body,
        uses,
    }
}

fn event_of(key: &str) -> Option<String> {
    let low = key.to_lowercase();
    let bare = ["v-on:", "on:", "@", "on"].iter().find_map(|p| low.strip_prefix(p))?;
    let bare = bare.split('.').next().unwrap_or(bare);
    EVENTS.contains(&bare).then(|| bare.to_string())
}

fn join_label(values: &[String]) -> String {
    values.iter().take(3).cloned().collect::<Vec<_>>().join(" / ").chars().take(120).collect()
}

fn called(text: &str, at: usize, floor: usize, part: &mut Part) {
    let b = text.as_bytes();
    let open = at - 1;
    let end = close(b, open).saturating_sub(1);
    let args = pieces(b, at, end);
    let Some(kind) = args.first().map(|r| part_of(text, *r).trim_matches(['"', '\'', '`'])) else {
        return;
    };
    let mut values: Vec<(&str, (usize, usize))> = Vec::new();
    if let Some(props) = args.get(1).filter(|r| part_of(text, **r).starts_with('{')) {
        let start = props.0 + text[props.0..].find('{').unwrap_or(0);
        for piece in pieces(b, start + 1, close(b, start).saturating_sub(1)) {
            if let Some((key, from)) = key_at(text, piece.0).filter(|k| k.1 <= piece.1) {
                values.push((key, (from, piece.1)));
            }
        }
    }
    values.extend(args.iter().skip(2).map(|r| ("children", *r)));
    let mut inner = Vec::new();
    for (_, range) in values.iter().filter(|v| v.0 == "children") {
        let mut ranges = vec![*range];
        if part_of(text, *range).starts_with('[') {
            let start = range.0 + text[range.0..].find('[').unwrap_or(0);
            ranges = pieces(b, start + 1, close(b, start).saturating_sub(1));
        }
        for r in ranges.into_iter().take(24) {
            for value in literals(text, resolve(text, r, floor, 3)) {
                if !inner.contains(&value) {
                    inner.push(value);
                }
            }
        }
    }
    let named = LABEL_KEYS.iter().find_map(|k| {
        let range = values.iter().find(|v| v.0 == *k)?.1;
        literals(text, resolve(text, range, floor, 3)).into_iter().next()
    });
    let events: Vec<_> = values.iter().filter_map(|v| Some((event_of(v.0)?, v.1))).collect();
    let label = if inner.is_empty() || inner.len() > 6 {
        named.clone().unwrap_or_else(|| join_label(&inner))
    } else {
        join_label(&inner)
    };
    if events.is_empty() && FIELDS.contains(&kind) && !label.is_empty() {
        let control = format!("{kind} “{label}”");
        if !part.controls.contains(&control) {
            part.controls.push(control);
        }
    }
    for (event, range) in events {
        part.act(act_of(text, &label, event, range, floor));
    }
    for (key, range) in &values {
        if TEXT_KEYS.contains(key) {
            literals(text, *range).into_iter().for_each(|t| part.text(t));
        }
    }
}

fn attributes(text: &str, mut i: usize) -> Option<(Vec<(&str, (usize, usize))>, usize, bool)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    loop {
        while b.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        match b.get(i)? {
            b'>' => return Some((out, i + 1, false)),
            b'/' if b.get(i + 1) == Some(&b'>') => return Some((out, i + 2, true)),
            b'{' => {
                i = close(b, i);
                continue;
            }
            _ => {}
        }
        let start = i;
        while b
            .get(i)
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b':' | b'@' | b'.' | b'#' | b'$'))
        {
            i += 1;
        }
        if i == start {
            return None;
        }
        let key = &text[start..i];
        if b.get(i) != Some(&b'=') {
            out.push((key, (i, i)));
            continue;
        }
        i += 1;
        let range = match b.get(i)? {
            q @ (b'"' | b'\'') => {
                let end = i + 1 + text[i + 1..].find(*q as char)?;
                let range = (i + 1, end);
                i = end + 1;
                range
            }
            b'{' => {
                let end = close(b, i);
                let range = (i + 1, end.saturating_sub(1));
                i = end;
                range
            }
            _ => {
                let from = i;
                while b.get(i).is_some_and(|c| !c.is_ascii_whitespace() && *c != b'>') {
                    i += 1;
                }
                (from, i)
            }
        };
        out.push((key, range));
    }
}

fn written(text: &str, name: &str, at: usize, floor: usize, part: &mut Part) {
    let Some((values, start, single)) = attributes(text, at) else { return };
    let plain = |raw: &str| {
        let value = clean(raw.trim().trim_matches(['"', '\'', '`']));
        visible(&value).then_some(value)
    };
    let mut inner: Vec<String> = Vec::new();
    let mut own = None;
    if !single && !matches!(name, "script" | "style") {
        let rest = &text[start..];
        own = plain(&rest[..rest.find(['<', '{']).unwrap_or(0)]);
        let end = rest.find(&format!("</{name}")).unwrap_or(0).min(6000);
        let body = rest.get(..end).unwrap_or("");
        let mut from = 0;
        while from < body.len() {
            let to = body[from..].find(['<', '{']).map_or(body.len(), |n| from + n);
            inner.extend(plain(&body[from..to]));
            from = match body.as_bytes().get(to) {
                Some(b'{') => {
                    let end = close(body.as_bytes(), to);
                    inner.extend(BRACED.captures_iter(&body[to..end]).filter_map(|c| plain(&c[1])));
                    end
                }
                Some(_) => attributes(
                    body,
                    to + 1 + body[to + 1..].find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(0),
                )
                .map_or(to + 1, |a| a.1)
                .max(to + 1),
                None => body.len(),
            };
            while !body.is_char_boundary(from) {
                from += 1;
            }
        }
    }
    let attribute = |key: &str| values.iter().find(|v| v.0 == key).map(|v| part_of(text, v.1));
    let label = if inner.is_empty() {
        LABEL_KEYS.iter().find_map(|k| plain(attribute(k)?)).unwrap_or_default()
    } else {
        join_label(&inner)
    };
    let mut wired = false;
    for (key, range) in &values {
        if let Some(event) = event_of(key).filter(|_| range.1 > range.0) {
            wired = true;
            part.act(act_of(text, &label, event, *range, floor));
        }
    }
    if !wired && FIELDS.contains(&name) {
        match attribute("id").filter(|id| !id.is_empty() && !id.contains(['{', ' '])) {
            Some(id) => part.loose.push((id.to_string(), label.clone())),
            None if !label.is_empty() => part.controls.push(format!("{name} “{label}”")),
            None => {}
        }
    }
    own.into_iter().for_each(|t| part.text(t));
    LABEL_KEYS.iter().filter_map(|k| plain(attribute(k)?)).for_each(|t| part.text(t));
}

pub fn read(path: &str, text: &str) -> Vec<Part> {
    let markup = [".tsx", ".jsx", ".html", ".vue", ".svelte"].iter().any(|e| path.ends_with(e));
    let mut spots: Vec<(usize, Option<&str>)> = CALL.find_iter(text).map(|m| (m.end(), None)).collect();
    if markup {
        spots.extend(TAG.captures_iter(text).filter_map(|c| c.get(1)).map(|m| (m.end(), Some(m.as_str()))));
        spots.sort_by_key(|s| s.0);
    }
    if spots.is_empty() {
        return Vec::new();
    }
    let owners: Vec<(usize, &str)> = OWNER
        .captures_iter(text)
        .filter_map(|c| c.get(1).or(c.get(2)).map(|m| (m.start(), m.as_str())))
        .collect();
    let mut parts: Vec<Part> = Vec::new();
    let mut last = usize::MAX;
    for (at, tag) in spots {
        let i = owners.partition_point(|o| o.0 < at);
        let (floor, owner) = i.checked_sub(1).map_or((0, ""), |i| owners[i]);
        if parts.is_empty() || last != i {
            parts.push(Part {
                owner: owner.to_string(),
                ..Part::default()
            });
            last = i;
        }
        let Some(part) = parts.last_mut() else { continue };
        match tag {
            Some(name) => written(text, name, at, floor, part),
            None => called(text, at, floor, part),
        }
    }
    parts.retain(|p| !p.acts.is_empty() || !p.texts.is_empty() || !p.controls.is_empty() || !p.loose.is_empty());
    parts
}

pub fn listener(text: &str, id: &str) -> Option<(String, String)> {
    let b = text.as_bytes();
    let hear = |from: usize| -> Option<(String, String)> {
        let near = text.get(from..)?;
        let rest = near.trim_start_matches([')', '!', '?', ' ', '\n', ';']);
        let rest = rest.strip_prefix(".addEventListener(")?;
        let start = text.len() - rest.len();
        let args = pieces(b, start, close(b, start - 1).saturating_sub(1));
        let event = event_of(&format!("on{}", part_of(text, *args.first()?).trim_matches(['"', '\'', '`'])))?;
        Some((event, part_of(text, resolve(text, *args.get(1)?, 0, 3)).to_string()))
    };
    for quote in ['"', '\'', '`'] {
        for form in [format!("{quote}{id}{quote}"), format!("{quote}#{id}{quote}")] {
            for (at, _) in text.match_indices(&form) {
                if let Some(found) = hear(at + form.len()) {
                    return Some(found);
                }
                let mut low = at.saturating_sub(120);
                while !text.is_char_boundary(low) {
                    low += 1;
                }
                let Some(name) = ASSIGNED.captures(&text[low..at]).map(|c| c[1].to_string()) else {
                    continue;
                };
                let used = format!("{name}.addEventListener(");
                if let Some(found) = text.match_indices(&used).find_map(|(i, _)| hear(i + name.len())) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn calls(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in CALLED.captures_iter(body) {
        let name = c[1].to_string();
        if name.len() > 3 && !PLUMBING.contains(&name.as_str()) && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

fn said(body: &str) -> Vec<String> {
    let whole = format!("{{children:{body}}}");
    literals(&whole, (0, whole.len()))
}

impl Act {
    pub fn code(&self) -> String {
        let mut out = self.body.clone();
        for (name, found) in &self.uses {
            match found {
                Use::Code(code) if *name != self.body => out.push_str(&format!("\n\n{name} = {code}")),
                Use::Prop(prop) if prop != name => out.push_str(&format!("\n\n{name} = {prop}")),
                Use::State(value) => out.push_str(&format!("\n\n{name}(…) mengubah state {value}")),
                _ => {}
            }
        }
        out
    }

    pub fn does(&self, effects: &[String]) -> Vec<String> {
        let body = self.body.trim();
        let mut out = effects.to_vec();
        let mut given: Vec<&str> = self
            .uses
            .iter()
            .filter_map(|(_, u)| match u {
                Use::Prop(p) => Some(p.as_str()),
                _ => None,
            })
            .collect();
        given.dedup();
        let path = body.split('.').all(|p| NAME.is_match(p));
        if path && given.is_empty() {
            let name = body.rsplit('.').next().unwrap_or(body);
            out.push(format!("diteruskan ke `{name}` dari komponen yang memakainya"));
            return out;
        }
        let mut names = calls(body);
        let mut texts = said(body);
        for (_, found) in &self.uses {
            if let Use::Code(code) = found {
                match PATH.captures(code) {
                    Some(c) => names.push(c[1].to_string()),
                    None => names.extend(calls(code)),
                }
                texts.extend(said(code));
            }
        }
        let mut seen = HashSet::new();
        names.retain(|n| !given.contains(&n.as_str()) && seen.insert(n.clone()));
        texts.retain(|t| *t != self.label && seen.insert(t.clone()));
        if !given.is_empty() {
            out.push(format!("menjalankan {} dari komponen yang memakainya", given.join(", ")));
        }
        if !names.is_empty() {
            out.push(format!("memanggil {}", names.iter().take(8).cloned().collect::<Vec<_>>().join(", ")));
        }
        if !texts.is_empty() {
            let shown: Vec<String> = texts.iter().take(3).map(|t| format!("“{t}”")).collect();
            out.push(format!("memakai teks {}", shown.join(", ")));
        }
        if out.is_empty() && self.uses.iter().any(|u| matches!(u.1, Use::State(_))) {
            out.push("mengubah keadaan tampilan ini".into());
        }
        if out.is_empty() {
            let line = body.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = line.chars().take(110).collect();
            out.push(format!("kode `{short}{}`", if short.len() < line.len() { "…" } else { "" }));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_react_buttons_keep_label_and_handler() {
        let text = "function Ab(e){\n  let t=1,N,P;\n  t[0]!==e?(N=()=>void save(e.id,async()=>fetch(`/x`)),t[1]=N):N=t[1];\n  P=c(r?{$_hash:`a b`,$_tree:`Saving…`}:{$_hash:`c d`,$_tree:`Approve`});\n  return (0,Q.jsxs)(X,{size:`xs`,className:a?`flex gap-2 x`:`Bad class`,onClick:N,children:P})\n}\nfunction Cd(){return (0,Q.jsx)(`input`,{placeholder:`Search files`})}\n";
        let parts = read("a.js", text);
        assert_eq!(parts.len(), 2, "{parts:?}");
        let act = &parts[0].acts[0];
        assert_eq!((act.label.as_str(), act.event.as_str()), ("Saving… / Approve", "click"));
        assert!(act.body.starts_with("()=>void save("), "{}", act.body);
        assert_eq!(act.does(&[]), ["memanggil save, fetch"]);
        assert!(!parts[0].texts.iter().any(|t| t.contains("class") || t.contains("flex")));
        assert_eq!(parts[1].controls, ["input “Search files”"]);
    }

    #[test]
    fn short_names_are_followed_to_what_they_mean() {
        let text = "function Zz(e){\n  let{onSignIn:x,id:n}=e,[o,s]=(0,K.useState)(!1);\n  let h=async()=>{await restartServer(n)};\n  return (0,Q.jsxs)(`div`,{children:[(0,Q.jsx)(B,{onClick:x,children:`Sign in`}),(0,Q.jsx)(B,{onClick:()=>s(!0),children:`Open`}),(0,Q.jsx)(B,{onClick:()=>void h(),children:`Restart`})]})\n}\n";
        let parts = read("a.js", text);
        let does: Vec<_> = parts[0].acts.iter().map(|a| a.does(&[]).join("; ")).collect();
        assert_eq!(does[0], "menjalankan onSignIn dari komponen yang memakainya");
        assert_eq!(does[1], "mengubah keadaan tampilan ini");
        assert_eq!(does[2], "memanggil restartServer");
        assert!(parts[0].acts[2].code().contains("h = async()=>{await restartServer(n)}"));
    }

    #[test]
    fn written_jsx_and_html_are_read() {
        let text = "export function Panel() {\n  const remove = async () => { await api.removeItem(id) };\n  return <div className=\"a b\"><button disabled={a > b} onClick={remove}><Icon size={3} /> Delete item</button><p>Two words</p></div>;\n}\n";
        let parts = read("Panel.tsx", text);
        assert_eq!(parts[0].title(), "Panel");
        assert_eq!(parts[0].acts[0].label, "Delete item");
        assert!(parts[0].acts[0].body.contains("removeItem"), "{:?}", parts[0].acts);
        assert!(parts[0].texts.contains(&"Two words".to_string()));

        let page = read("index.html", "<h1>Hello there</h1><button id=\"go\" class=\"x\">Run it</button>");
        assert_eq!(page[0].loose, [("go".to_string(), "Run it".to_string())]);
        let script = "const b = document.getElementById(\"go\");\nb.addEventListener(\"click\", () => launch(1));";
        assert_eq!(listener(script, "go"), Some(("click".into(), "() => launch(1)".into())));
    }

    #[test]
    fn broken_code_does_not_hang_or_panic() {
        for text in [
            "jsx(",
            "jsx(`é",
            "x.jsx(a,{onClick:",
            "<b é=",
            "createElement(\"p\",{children:`${`",
            "jsx(a,{onClick:é})",
            "<button onClick={",
        ] {
            read("a.tsx", text);
        }
    }
}
