"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const el = (id) => document.getElementById(id);

const state = {
  view: null,
  tab: "ringkasan",
  screen: 0,
  flow: 0,
  selected: null,
  running: false,
  started: 0,
  stage: null,
  timer: 0,
  tools: null,
  search: 0,
  codeRequest: 0,
  opening: 0,
  listed: null,
};

const PLACEHOLDER = { tampilan: "Cari layar atau teks", alur: "Cari pemicu atau akibat", kode: "Cari fungsi, teks, atau akibat" };
const GLYPHS = {
  R: ["111110", "110011", "110011", "111110", "110110", "110011", "110011"],
  E: ["111111", "110000", "110000", "111110", "110000", "110000", "111111"],
  A: ["001100", "011110", "110011", "110011", "111111", "110011", "110011"],
};

function make(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (key === "class") node.className = value;
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (key === "disabled") node.disabled = value;
    else node.setAttribute(key, value);
  }
  node.append(...children.filter((c) => c !== null && c !== undefined));
  return node;
}

function drawMark() {
  const svg = el("merek");
  const ns = "http://www.w3.org/2000/svg";
  svg.setAttribute("viewBox", "0 0 21 8");
  svg.setAttribute("shape-rendering", "crispEdges");
  for (const [layer, shift] of [["bayang", 0.6], ["muka", 0]]) {
    [..."REA"].forEach((letter, i) =>
      GLYPHS[letter].forEach((row, y) =>
        [...row].forEach((on, x) => {
          if (on !== "1") return;
          const cell = document.createElementNS(ns, "rect");
          const box = { x: i * 7 + x + shift, y: y + shift, width: 1, height: 1, class: layer };
          for (const [k, v] of Object.entries(box)) cell.setAttribute(k, v);
          svg.append(cell);
        }),
      ),
    );
  }
}

let newsTimer = 0;
function news(text, wrong = false, undo = null) {
  const box = el("kabar");
  const back = undo && make("button", { type: "button", onclick: () => ((box.hidden = true), undo()) }, "Urungkan");
  box.replaceChildren(...[make("span", {}, text), back].filter(Boolean));
  box.classList.toggle("salah", wrong);
  box.hidden = false;
  clearTimeout(newsTimer);
  newsTimer = setTimeout(() => (box.hidden = true), wrong || undo ? 10000 : 5000);
}

const attempt = (work) => work.catch((e) => news(String(e), true));

function show(name) {
  for (const id of ["beranda", "kerja", "hasil"]) el(id).hidden = id !== name;
  markHistory();
}

function markHistory() {
  const current = el("hasil").hidden ? null : state.view?.folder;
  for (const b of el("riwayat").querySelectorAll(".buka")) b.setAttribute("aria-current", String(b.dataset.folder === current));
}

function date(value) {
  const when = new Date(value);
  if (Number.isNaN(when.getTime())) return "";
  const today = new Date().toDateString() === when.toDateString();
  const time = when.toLocaleTimeString("id-ID", { hour: "2-digit", minute: "2-digit" });
  return today ? `Hari ini ${time}` : `${when.toLocaleDateString("id-ID", { day: "numeric", month: "short", year: "numeric" })} ${time}`;
}

const icons = new Map();
function icon(path) {
  if (!icons.has(path)) {
    icons.set(
      path,
      invoke("ikon", { berkas: path }).then((bytes) => {
        if (!bytes) return null;
        let raw = "";
        for (const b of bytes) raw += String.fromCharCode(b);
        return `data:image/png;base64,${btoa(raw)}`;
      }).catch(() => null),
    );
  }
  return icons.get(path);
}

function trashIcon() {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  const shape = document.createElementNS(ns, "path");
  for (const [k, v] of Object.entries({ viewBox: "0 0 12 12", "aria-hidden": "true", "shape-rendering": "crispEdges" })) svg.setAttribute(k, v);
  shape.setAttribute("d", "M4 0h4v1h3v2H1V1h3zM2 4h8v8H2zM4 5v6h1V5zM7 5v6h1V5z");
  shape.setAttribute("fill-rule", "evenodd");
  svg.append(shape);
  return svg;
}

async function discard(entry) {
  const rows = [...el("riwayat").children];
  const at = rows.findIndex((r) => r.contains(document.activeElement));
  await invoke("hapus", { folder: entry.folder }).finally(loadHistory);
  if (at >= 0) (el("riwayat").querySelectorAll(".buang")[Math.min(at, el("riwayat").children.length - 1)] ?? el("tombol-baru")).focus();
  news(`Hasil ${entry.name} dipindahkan ke Trash.`, false, () => attempt(restore(entry.folder)));
}

async function restore(folder) {
  await invoke("urungkan");
  await loadHistory();
  await openResult(folder);
}

async function loadHistory() {
  const list = await invoke("riwayat");
  const box = el("riwayat");
  if (!el("hasil").hidden && state.view && !list.some((e) => e.folder === state.view.folder)) {
    state.opening++;
    state.view = null;
    show("beranda");
  }
  const print = JSON.stringify(list);
  if (print === state.listed) return;
  state.listed = print;
  if (!list.length) {
    box.replaceChildren(make("p", {}, "Aplikasi yang sudah dibongkar muncul di sini."));
    return;
  }
  box.replaceChildren(
    ...list.map((entry) => {
      const image = make("span", { class: "tanpa-ikon", "aria-hidden": "true" }, entry.name.slice(0, 1).toUpperCase());
      icon(entry.source).then((src) => src && image.replaceWith(make("img", { src, alt: "" })));
      const open = make(
        "button",
        { type: "button", class: "buka", "data-folder": entry.folder, title: entry.folder, onclick: () => attempt(openResult(entry.folder)) },
        image,
        make("span", {}, make("b", {}, entry.name), make("span", {}, date(entry.made))),
      );
      const label = `Hapus hasil ${entry.name}, ${date(entry.made)}`;
      const remove = make("button", { type: "button", class: "buang", title: "Pindahkan ke Trash", "aria-label": label }, trashIcon());
      remove.addEventListener("click", async () => {
        remove.disabled = true;
        await attempt(discard(entry));
        remove.disabled = false;
      });
      return make("div", { class: "baris" }, open, remove);
    }),
  );
  markHistory();
}

async function loadTools() {
  const found = await invoke("alat");
  state.tools = found;
  const button = el("alat");
  button.dataset.siap = found.siap ? "ya" : "tidak";
  button.textContent = found.siap ? "Alat pembongkar siap" : "Ada alat yang belum lengkap";
  const row = (label, value) => make("p", {}, make("b", {}, label), ` ${value ?? "belum ada"}`);
  const d = found.rincian;
  el("rincian-alat").replaceChildren(
    ...d.notes.map((n) => make("p", {}, n)),
    row("Ghidra", d.ghidra),
    row("Java", d.java_version),
    row("apktool", d.apktool),
    row("rea", d.rea),
  );
}

async function choose() {
  const path = await window.__TAURI__.dialog.open({ multiple: false, directory: false, title: "Pilih aplikasi yang mau dibongkar" });
  if (path) await start(typeof path === "string" ? path : path.path);
}

function failure(text) {
  el("pesan").textContent = text;
  el("pesan").hidden = !text;
}

async function start(path) {
  if (state.running) {
    news("Masih ada pembongkaran yang berjalan. Batalkan dulu atau tunggu selesai.", true);
    return;
  }
  failure("");
  const mode = document.querySelector("input[name=mode]:checked").value;
  try {
    await invoke("mulai", { berkas: path, mode });
  } catch (e) {
    show("beranda");
    failure(String(e));
    return;
  }
  state.running = true;
  state.started = Date.now();
  state.stage = null;
  el("kerja-nama").textContent = path.split("/").filter(Boolean).pop();
  el("kerja-tahap").textContent = "Menyiapkan";
  el("kerja-rinci").textContent = "";
  el("tahap").replaceChildren();
  el("batal").disabled = false;
  el("batal").textContent = "Batalkan";
  el("tombol-baru").textContent = "Lihat kemajuan";
  blocks(0, 0);
  tick();
  state.timer = setInterval(tick, 1000);
  show("kerja");
}

const clock = (ms) => `${Math.floor(ms / 60000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, "0")}`;

function tick() {
  el("kerja-waktu").textContent = clock(Date.now() - state.started);
  if (el("balok").hasAttribute("aria-valuenow")) return;
  const at = Math.floor((Date.now() - state.started) / 1000) % 32;
  [...el("balok").children].forEach((c, i) => c.classList.toggle("isi", (i - at + 32) % 32 < 3));
}

function blocks(done, total) {
  const box = el("balok");
  if (!box.children.length) for (let i = 0; i < 32; i++) box.append(make("i"));
  const share = total > 0 ? Math.min(1, done / total) : 0;
  [...box.children].forEach((c, i) => c.classList.toggle("isi", i < Math.round(share * 32)));
  if (total > 0) box.setAttribute("aria-valuenow", String(Math.round(share * 100)));
  else box.removeAttribute("aria-valuenow");
}

function closeStage() {
  if (!state.stage) return;
  el("tahap").prepend(make("li", {}, make("span", {}, state.stage.name), make("span", {}, clock(Date.now() - state.stage.since))));
}

function progress({ payload }) {
  if (state.stage?.name !== payload.stage) {
    closeStage();
    state.stage = { name: payload.stage, since: Date.now() };
    el("kerja-tahap").textContent = payload.stage;
  }
  const count = payload.total > 0 ? ` (${payload.done.toLocaleString("id-ID")} dari ${payload.total.toLocaleString("id-ID")})` : "";
  el("kerja-rinci").textContent = payload.detail + count;
  blocks(payload.done, payload.total);
}

function stopped() {
  state.running = false;
  clearInterval(state.timer);
  el("tombol-baru").textContent = "Bongkar aplikasi";
}

async function openResult(folder) {
  const request = ++state.opening;
  const view = await invoke("buka", { folder });
  if (request !== state.opening) return;
  const weight = (s) => s.sections.reduce((n, p) => n + p.actions.length * 100 + p.texts.length, 0);
  view.screens.sort((a, b) => weight(b) - weight(a));
  Object.assign(state, { view, screen: 0, flow: 0, selected: null, search: state.search + 1, codeRequest: state.codeRequest + 1 });
  const app = view.manifest.aplikasi;
  el("nama").textContent = [app.name, app.version].filter(Boolean).join(" ");
  el("jenis").textContent = [app.kind, app.technology.join(", ")].filter(Boolean).join(", ");
  const small = ["MULAI_DI_SINI.md", "ringkasan.md", "celah.md"].reduce((n, k) => n + (view.tokens[k] ?? 0), 0) +
    Object.entries(view.tokens).filter(([k]) => /^(ui|alur)(-\d+)?\.md$/.test(k)).reduce((n, [, v]) => n + v, 0);
  el("ukuran-isi").textContent = `Ringkasan, tampilan, dan alur tanpa kode, ±${Math.max(1, Math.round(small / 1000))} ribu token. Untuk obrolan AI biasa.`;
  show("hasil");
  openTab(view.screens.length ? "tampilan" : "ringkasan");
}

function openTab(name, query = "") {
  state.tab = name;
  for (const b of el("tab").children) {
    b.setAttribute("aria-selected", String(b.dataset.tab === name));
    b.tabIndex = b.dataset.tab === name ? 0 : -1;
  }
  const layout = { ringkasan: "lembar", celah: "lembar", kode: "dua" }[name] ?? "tiga";
  el("isi").dataset.tata = layout;
  if (layout === "lembar") {
    el("lembar").replaceChildren(...(name === "celah" ? gapsPage() : summaryPage()));
    el("lembar").scrollTop = 0;
    return;
  }
  el("cari").value = query;
  el("cari").placeholder = PLACEHOLDER[name];
  el("cari").setAttribute("aria-label", PLACEHOLDER[name]);
  clearCode();
  fillList();
  if (name === "tampilan") showScreen(state.screen);
  if (name === "alur") showFlow(state.flow);
}

function table(rows) {
  return make("table", {}, make("tbody", {}, ...rows));
}

function size(bytes) {
  return `${(bytes / 1048576).toLocaleString("id-ID", { maximumFractionDigits: 1 })} MB`;
}

function summaryPage() {
  const { manifest, components, abilities, screens, flows } = state.view;
  const app = manifest.aplikasi;
  const n = manifest.jumlah;
  const row = (label, value) => make("tr", {}, make("th", { scope: "row" }, label), make("td", {}, value));
  const abilityNames = Object.entries(abilities).sort((a, b) => b[1] - a[1]);
  const facts = Object.entries(app.facts);
  return [
    make("h2", {}, "Aplikasi ini"),
    table([
      row("Identitas", app.identifier || "tidak tercatat"),
      row("Teknologi", app.technology.join(", ") || "tidak dikenali"),
      row("Ukuran", size(app.size)),
      row("Terbaca", `${screens.length} layar, ${flows.length} alur, ${(n.fungsi_ui + n.fungsi_aplikasi + n.fungsi_tanpa_nama).toLocaleString("id-ID")} fungsi`),
      row("Asal", app.path),
      row("SHA-256", app.sha256),
    ]),
    abilityNames.length ? make("h2", {}, "Yang bisa dilakukannya") : null,
    abilityNames.length
      ? make("div", { class: "akibat" }, ...abilityNames.map(([name, count]) =>
          make("button", { type: "button", onclick: () => openTab("kode", name) }, name[0].toUpperCase() + name.slice(1), make("span", {}, `${count} fungsi`))))
      : null,
    make("h2", {}, "Program di dalamnya"),
    table(components.map((c) =>
      make("tr", {}, make("th", { scope: "row" }, c.name), make("td", {}, c.kind), make("td", {}, c.note || (c.analyzed ? "Dibongkar" : "Tidak dibongkar")), make("td", { class: "angka" }, size(c.size))))),
    ...facts.flatMap(([title, values]) => [
      make("h2", {}, title),
      make("ul", {}, ...values.slice(0, 60).map((v) => make("li", {}, v)), values.length > 60 ? make("li", {}, `dan ${values.length - 60} lagi di manifest.json`) : null),
    ]),
  ].filter(Boolean);
}

function gapsPage() {
  const gaps = state.view.manifest.celah;
  return [
    make("h2", {}, "Yang tidak terbaca"),
    gaps.length
      ? table(gaps.map((g) => make("tr", {}, make("th", { scope: "row" }, g.area), make("td", {}, make("p", {}, g.detail), g.remedy ? make("p", {}, g.remedy) : null))))
      : make("p", {}, "Tidak ada kegagalan yang tercatat."),
    make("h2", {}, "Batas cara kerja ini"),
    make("p", {}, "Aplikasi tidak pernah dijalankan, jadi data dari server dan keadaan saat dipakai tidak terlihat."),
    make("p", {}, "Kode hasil bongkaran adalah perkiraan dari kode mesin, bukan kode sumber asli. Label tombol diambil dari teks terdekat di kode, jadi label itu dugaan."),
  ];
}

function shortName(name) {
  const cut = name.includes("/") ? name.lastIndexOf("/") : /^[a-z][\w$]*(?:\.[\w$]+)+$/.test(name) ? name.lastIndexOf(".") : -1;
  return [name.slice(cut + 1).replace(/-[\w-]{8}(?=\.m?js$)/, ""), cut > 0 ? name.slice(0, cut) : ""];
}

const matches = (query, ...texts) => !query || texts.some((t) => t && t.toLowerCase().includes(query));

function mark(box, node) {
  for (const b of box.querySelectorAll('[aria-current="true"]')) b.setAttribute("aria-current", "false");
  node?.setAttribute("aria-current", "true");
}

function fillList() {
  const box = el("daftar-isi");
  const query = el("cari").value.trim().toLowerCase();
  if (state.tab === "kode") {
    attempt(searchCode(el("cari").value));
    return;
  }
  const item = (label, note, current, act) => {
    const b = make("button", { type: "button", "aria-current": String(current) }, label, note ? make("small", {}, note) : null);
    b.addEventListener("click", () => {
      mark(box, b);
      act();
    });
    return b;
  };
  let nodes;
  if (state.tab === "tampilan") {
    nodes = state.view.screens
      .map((s, i) => [s, i])
      .filter(([s]) => matches(query, s.name, ...s.sections.flatMap((p) => [p.name, ...p.texts, ...p.actions.map((a) => a.label)])))
      .map(([s, i]) => {
        const actions = s.sections.reduce((n, p) => n + p.actions.length, 0);
        const [name, home] = shortName(s.name);
        const b = item(name, [actions ? `${actions} aksi` : "", home].filter(Boolean).join(", "), i === state.screen, () => showScreen(i));
        b.title = s.name;
        return b;
      });
  } else {
    let kind = null;
    nodes = state.view.flows
      .map((f, i) => [f, i])
      .filter(([f]) => matches(query, f.trigger, ...f.effects))
      .flatMap(([f, i]) => {
        const head = f.kind === kind ? [] : [make("h3", {}, f.kind[0].toUpperCase() + f.kind.slice(1))];
        kind = f.kind;
        const path = f.trigger.split(" → ");
        return [...head, item(path.pop(), path.map((p) => shortName(p)[0]).join(", "), i === state.flow, () => showFlow(i))];
      });
  }
  if (!nodes.length) nodes = [make("p", {}, query ? "Tidak ada yang cocok." : state.tab === "alur" ? "Tidak ada alur yang terbaca." : "Tidak ada layar yang terbaca.")];
  box.replaceChildren(...nodes);
}

async function searchCode(query) {
  const request = ++state.search;
  const hits = await invoke("cari", { kata: query });
  if (request !== state.search || state.tab !== "kode") return;
  const box = el("daftar-isi");
  if (!hits.length) {
    box.replaceChildren(make("p", {}, query ? "Tidak ada yang cocok. Coba teks yang terlihat di aplikasinya." : "Tidak ada kode yang terbaca. Coba mode Standar."));
    return;
  }
  box.replaceChildren(
    ...hits.map((h) => {
      const b = make("button", { type: "button" }, h.name, h.reason ? make("small", {}, h.reason) : null);
      b.addEventListener("click", () => {
        mark(box, b);
        attempt(showCode(h.id));
      });
      return b;
    }),
    hits.length === 300 ? make("p", {}, "Hanya 300 teratas yang ditampilkan. Persempit pencarian.") : "",
  );
  if (query) {
    mark(box, box.firstElementChild);
    await showCode(hits[0].id);
  }
}

function showScreen(index) {
  state.screen = index;
  const box = el("tengah");
  const screen = state.view.screens[index];
  if (!screen) {
    box.replaceChildren(make("p", {}, "Tidak ada layar yang terbaca. Buka tab Belum terbaca untuk alasannya."));
    return;
  }
  const chips = (values, kind) => values.map((v) => make("li", { class: kind }, v));
  const sections = screen.sections.map((s) => {
    const title = s.function ? make("button", { type: "button", onclick: () => attempt(showCode(s.function)) }, s.name) : s.name;
    return make(
      "div",
      { class: "bagian" },
      make("h3", {}, title),
      s.texts.length || s.icons.length ? make("ul", { class: "teks" }, ...chips(s.texts, ""), ...chips(s.icons, "ikon")) : null,
      ...s.actions.map((a) => {
        const b = make(
          "button",
          { type: "button", class: "aksi", disabled: !a.handler },
          make("span", { class: a.label ? "nama" : "nama kosong" }, a.label || "tanpa label"),
          make("span", { class: "hasilnya" }, ...a.does.map((d) => make("span", {}, d))),
        );
        b.addEventListener("click", () => {
          mark(box, b);
          attempt(showCode(a.handler));
        });
        return b;
      }),
    );
  });
  box.replaceChildren(
    ...[
      make("h2", {}, shortName(screen.name)[0]),
      make("p", {}, screen.evidence.replaceAll("`", "")),
      shortName(screen.name)[1] ? make("p", {}, screen.name) : null,
      screen.opened_by.length ? make("p", {}, `Dipakai oleh ${screen.opened_by.join(", ")}`) : null,
      ...(sections.length ? sections : [make("p", {}, "Tidak ada teks atau tombol yang terbaca di layar ini.")]),
    ].filter(Boolean),
  );
  box.scrollTop = 0;
}

function showFlow(index) {
  state.flow = index;
  const box = el("tengah");
  const flow = state.view.flows[index];
  if (!flow) {
    box.replaceChildren(make("p", {}, "Tidak ada alur yang terbaca. Mode Cepat melewati kode mesin, coba mode Standar."));
    return;
  }
  const steps = flow.steps.map((s) => {
    const b = make("button", { type: "button", disabled: !s.function }, s.text, s.effects?.length ? make("small", {}, s.effects.join(", ")) : null);
    b.addEventListener("click", () => {
      mark(box, b);
      attempt(showCode(s.function));
    });
    const li = make("li", {}, b);
    li.style.marginLeft = `${Math.min(s.depth, 8) * 18}px`;
    return li;
  });
  box.replaceChildren(
    ...[
      make("h2", {}, flow.trigger.split(" → ").map((p) => shortName(p)[0]).join(" → ")),
      make("p", {}, flow.effects.length ? `Akibatnya: ${flow.effects.join(", ")}` : "Tidak ada akibat di luar aplikasi yang terbaca."),
      make("ol", { class: "langkah" }, ...steps),
      flow.truncated ? make("p", {}, "Alur ini lebih panjang dari yang ditampilkan.") : null,
    ].filter(Boolean),
  );
  box.scrollTop = 0;
}

function clearCode() {
  state.codeRequest++;
  const hint = { tampilan: "Klik sebuah tombol di layar ini untuk membaca kode yang dijalankannya.", alur: "Klik sebuah langkah untuk membaca kodenya.", kode: "Pilih fungsi di daftar untuk membaca kodenya." };
  el("kode").replaceChildren(make("p", {}, hint[state.tab] ?? ""));
}

function paint(text) {
  const out = document.createDocumentFragment();
  const token = /(\/\*[\s\S]*?\*\/)|("(?:[^"\\\n]|\\.)*")|(«[^»]*»)/g;
  let last = 0;
  for (const m of text.matchAll(token)) {
    out.append(text.slice(last, m.index));
    const literal = m[1]?.startsWith('/*"');
    out.append(make("span", { class: m[1] && !literal ? "c" : m[3] ? "n" : "s" }, m[0]));
    last = m.index + m[0].length;
  }
  out.append(text.slice(last));
  return out;
}

async function showCode(id) {
  const request = ++state.codeRequest;
  const box = el("kode");
  let code;
  try {
    code = await invoke("kode", { id });
  } catch (e) {
    if (request === state.codeRequest) box.replaceChildren(make("p", {}, String(e)));
    return;
  }
  if (request !== state.codeRequest) return;
  const links = (label, hits) =>
    hits.length
      ? make("div", {}, make("dt", {}, label), make("dd", {}, ...hits.map((h) => make("button", { type: "button", onclick: () => attempt(showCode(h.id)) }, h.name))))
      : null;
  const near = [links("Dipanggil dari", code.called_by), links("Memanggil", code.calls)].filter(Boolean);
  const copy = make("button", { type: "button", class: "biasa", onclick: () => attempt(invoke("salin", { teks: code.text }).then(() => news("Kode tersalin."))) }, "Salin kode");
  box.replaceChildren(
    ...[
      make("div", { class: "kode-kepala" }, make("h2", {}, code.name), copy, make("p", {}, code.file)),
      near.length ? make("dl", { class: "tetangga" }, ...near) : null,
      make("pre", { tabindex: "0" }, paint(code.text), code.shortened ? "\n\nBerkas ini lebih panjang. Buka di Finder untuk melihat semuanya." : ""),
    ].filter(Boolean),
  );
}

function menu(open) {
  el("menu-serah").hidden = !open;
  el("serah").setAttribute("aria-expanded", String(open));
}

function wire() {
  el("tombol-baru").addEventListener("click", () => show(state.running ? "kerja" : "beranda"));
  el("pilih").addEventListener("click", () => attempt(choose()));
  el("batal").addEventListener("click", () => {
    el("batal").disabled = true;
    el("batal").textContent = "Membatalkan…";
    attempt(invoke("batalkan"));
  });
  el("alat").addEventListener("click", () => {
    const box = el("rincian-alat");
    box.hidden = !box.hidden;
    el("alat").setAttribute("aria-expanded", String(!box.hidden));
    if (!box.hidden) attempt(loadTools());
  });
  el("finder").addEventListener("click", () => attempt(invoke("tampilkan")));
  el("serah").addEventListener("click", () => menu(el("menu-serah").hidden));
  el("menu-serah").addEventListener("click", (e) => {
    const way = e.target.closest("button")?.dataset.cara;
    if (!way) return;
    menu(false);
    attempt(invoke("serahkan", { cara: way }).then((text) => news(text)));
  });
  window.addEventListener("focus", () => attempt(loadHistory()));
  document.addEventListener("click", (e) => !e.target.closest(".menu-wadah") && menu(false));
  el("tab").addEventListener("click", (e) => e.target.dataset.tab && openTab(e.target.dataset.tab));
  el("tab").addEventListener("keydown", (e) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    if (!step) return;
    const all = [...el("tab").children];
    const next = all[(all.indexOf(document.activeElement) + step + all.length) % all.length];
    openTab(next.dataset.tab);
    next.focus();
  });
  let wait = 0;
  el("cari").addEventListener("input", () => {
    clearTimeout(wait);
    wait = setTimeout(fillList, 160);
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") menu(false);
    if (e.metaKey && e.key === "o") {
      e.preventDefault();
      if (!state.running) attempt(choose());
    }
    if (e.metaKey && e.key === "f" && !el("hasil").hidden) {
      e.preventDefault();
      if (el("isi").dataset.tata === "lembar") openTab("kode");
      el("cari").focus();
      el("cari").select();
    }
  });
}

async function receive() {
  const path = await invoke("titipan");
  if (path) await start(path);
}

async function boot() {
  drawMark();
  wire();
  await Promise.all([
    listen("kemajuan", progress),
    listen("selesai", ({ payload }) => {
      stopped();
      attempt(Promise.all([loadHistory(), openResult(payload)]));
    }),
    listen("gagal", ({ payload }) => {
      stopped();
      show("beranda");
      failure(payload);
    }),
    listen("dibatalkan", () => {
      stopped();
      show("beranda");
      news("Pembongkaran dibatalkan.");
    }),
    listen("titipan", () => attempt(receive())),
    listen("tauri://drag-enter", () => el("jatuh").classList.add("siap")),
    listen("tauri://drag-leave", () => el("jatuh").classList.remove("siap")),
    listen("tauri://drag-drop", ({ payload }) => {
      el("jatuh").classList.remove("siap");
      if (payload.paths?.length) attempt(start(payload.paths[0]));
    }),
  ]);
  await Promise.all([attempt(loadHistory()), attempt(loadTools()), attempt(receive())]);
}

boot();
