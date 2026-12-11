"use strict";

const S = {
  saved: "", savedModel: null, hash: "", path: "", writable: true,
  schema: null, builtin: null,
  yaml: "", model: null, effective: null, errors: [],
  view: { name: "overview" },
  pending: 0, saving: false,
  yamlDiff: false,
  confirmDelete: false,
  filter: { q: "", overrides: false },
  generated: null, // fresh key pair waiting to be added
  undo: null, // YAML before the last discard
  test: { site: "", path: "", options: "", format: "", accept: "", encrypt: false, info: false, expires: "" },
  preview: null, previewError: "", checks: null,
  toast: null,
};

const $ = (sel, el = document) => el.querySelector(sel);
const esc = (v) => String(v ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const attr = (o) => esc(JSON.stringify(o));
const get = (o, path) => path.reduce((v, k) => (v == null ? undefined : v[k]), o);
const isSet = (v) => v !== undefined && v !== null;
const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
const fmtBytes = (n) => (n >= 1 << 20 ? (n / (1 << 20)).toFixed(1) + " MB" : n >= 1024 ? (n / 1024).toFixed(1) + " KB" : n + " B");
const reEsc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

const icon = {
  close: `<svg aria-hidden="true" viewBox="0 0 16 16" class="size-4" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"><path d="M4 4l8 8M12 4l-8 8"/></svg>`,
  plus: `<svg aria-hidden="true" viewBox="0 0 16 16" class="size-3.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"><path d="M8 3v10M3 8h10"/></svg>`,
};

async function api(method, url, body) {
  const res = await fetch(url, {
    method,
    headers: body ? { "Content-Type": "application/json", "X-Tiamat-CSRF": "1" } : { "X-Tiamat-CSRF": "1" },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (res.status === 401) { location.href = "/login"; throw new Error("Session expired."); }
  const data = await res.json().catch(() => ({}));
  if (!res.ok) { const e = new Error(data.error || res.statusText); e.status = res.status; throw e; }
  return data;
}

function toast(kind, text, action) {
  S.toast = { kind, text, action, id: Date.now() };
  renderToast();
  const id = S.toast.id;
  if (kind !== "error") setTimeout(() => { if (S.toast?.id === id) { S.toast = null; renderToast(); } }, action ? 10000 : 5000);
}

function diffLines(a, b) {
  const x = a.split("\n"), y = b.split("\n");
  const n = x.length, m = y.length;
  if (n * m > 4e6) return null;
  const dp = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--)
    dp[i][j] = x[i] === y[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const out = [];
  let i = 0, j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && x[i] === y[j]) { out.push([" ", x[i], j + 1]); i++; j++; }
    else if (j < m && (i >= n || dp[i][j + 1] > dp[i + 1][j])) { out.push(["+", y[j], j + 1]); j++; }
    else { out.push(["-", x[i], null]); i++; }
  }
  return out;
}

function changeCount() {
  if (S.yaml === S.saved) return 0;
  const d = diffLines(S.saved, S.yaml);
  if (!d) return 1;
  return Math.max(d.filter((l) => l[0] === "+").length, d.filter((l) => l[0] === "-").length);
}

const sites = () => (Array.isArray(S.model?.sites) ? S.model.sites : []);
const effSite = (name) => (S.effective?.sites || []).find((s) => s.name === name);
const siteName = (s, i) => s?.name || `site #${i + 1}`;

function changeSummary() {
  const before = S.savedModel || {}, after = S.model || {};
  const server = [...new Set([...Object.keys(before.server || {}), ...Object.keys(after.server || {})])]
    .filter((k) => !same(before.server?.[k], after.server?.[k]));
  const defaults = !same(before.defaults, after.defaults);
  const old = new Map((before.sites || []).map((s) => [s?.name, s]));
  const now = new Map((after.sites || []).map((s) => [s?.name, s]));
  const added = [...now.keys()].filter((n) => !old.has(n));
  const removed = [...old.keys()].filter((n) => !now.has(n));
  const changed = [...now.keys()].filter((n) => old.has(n) && !same(old.get(n), now.get(n)));
  return { server, defaults, added, removed, changed };
}

function errorsFor(scope, key) {
  const pat = key === "hosts" ? /\bhosts?\b/ : key === "name" ? /\bname\b/ : new RegExp(`(^|[^\\w.])${reEsc(key)}(?![\\w])`);
  return S.errors.filter((e) => {
    const m = e.match(/^site "([^"]*)"(?: options)?: (.*)$/s);
    if (scope === null) return !m && pat.test(e);
    return m && m[1] === scope && pat.test(m[2]);
  }).map((e) => e.replace(/^site "[^"]*"(?: options)?: /, ""));
}

const errBadge = (n) => n ? `<span class="rounded bg-red-100 px-1.5 text-xs font-medium text-red-800 tabular-nums dark:bg-red-950 dark:text-red-200">${n}<span class="sr-only"> ${n === 1 ? "error" : "errors"}</span></span>` : "";

const siteErrors = (name) => S.errors.filter((e) => e.startsWith(`site "${name}"`)).length;

function applyState(st) {
  S.yaml = st.yaml;
  if (st.model) S.model = st.model;
  if (st.effective) S.effective = st.effective;
  S.errors = st.errors || [];
}

let chain = Promise.resolve();
function draft(ops) {
  S.pending++;
  renderHeader();
  chain = chain.then(async () => {
    try {
      applyState(await api("POST", "/api/draft", { yaml: S.yaml, ops }));
    } catch (e) {
      toast("error", e.message);
    } finally {
      S.pending--;
    }
    render();
  });
  return chain;
}

const set = (path, value) => draft([{ op: "set", path, value }]);
const unset = (path) => draft([{ op: "unset", path }]);

async function load() {
  const d = await api("GET", "/api/config");
  S.saved = d.state.yaml; S.hash = d.hash; S.path = d.path; S.writable = d.writable;
  S.schema = d.schema; S.builtin = d.builtin;
  S.model = null; S.effective = null;
  applyState(d.state);
  S.savedModel = S.model;
  if (!S.test.site && sites().length) S.test.site = sites()[0].name;
  S.view = viewFromHash();
  render();
}

async function openReview() {
  await chain;
  if (S.saving || S.errors.length || S.yaml === S.saved || !S.writable) return;
  const dlg = $("#review");
  dlg.innerHTML = reviewBody();
  dlg.showModal();
  $("#review-confirm")?.focus();
}

async function save() {
  $("#review")?.close();
  await chain;
  if (S.saving || S.errors.length || S.yaml === S.saved) return;
  S.saving = true; renderHeader();
  try {
    const r = await api("POST", "/api/save", { yaml: S.yaml, base_hash: S.hash });
    S.saved = S.yaml; S.hash = r.hash; S.savedModel = S.model; S.undo = null;
    toast("ok", r.restart_required
      ? "Saved and reloaded. Server settings take effect on the next restart."
      : `Saved and reloaded ${plural(sites().length, "site")}. Previous version kept in ${S.path.split("/").pop()}.bak.`);
  } catch (e) {
    toast("error", e.message, e.status === 409 ? { label: "Load from disk", act: "reload-disk" } : null);
  } finally {
    S.saving = false;
    render();
  }
}

function discard() {
  const n = changeCount();
  if (!n) return;
  S.undo = S.yaml;
  S.yaml = S.saved;
  draft([]);
  toast("ok", `Discarded ${plural(n, "change")}.`, { label: "Undo", act: "undo-discard" });
}

function viewHash(v) {
  if (v.name === "overview") return "";
  if (v.name === "site") return `#/sites/${encodeURIComponent(siteName(sites()[v.index], v.index))}/${(v.tab || "General").toLowerCase()}`;
  return `#/${v.name}`;
}

function viewFromHash() {
  const parts = location.hash.replace(/^#\/?/, "").split("/").map(decodeURIComponent);
  if (parts[0] === "sites") {
    const i = sites().findIndex((s, j) => siteName(s, j) === parts[1]);
    const tab = siteTabs.find((t) => t.toLowerCase() === parts[2]) || "General";
    return i >= 0 ? { name: "site", index: i, tab } : { name: "overview" };
  }
  return ["server", "defaults", "yaml", "test"].includes(parts[0]) ? { name: parts[0] } : { name: "overview" };
}

function go(v) {
  if (v.name !== S.view.name || v.index !== S.view.index) { S.filter = { q: "", overrides: false }; S.generated = null; }
  S.view = v;
  S.confirmDelete = false;
  const h = viewHash(v);
  if (h !== location.hash) history.pushState(null, "", h || location.pathname);
  render();
}

window.addEventListener("popstate", () => { S.view = viewFromHash(); S.confirmDelete = false; render(); });

const btn = "inline-flex items-center justify-center gap-1.5 rounded-md px-3 py-1.5 text-sm font-medium whitespace-nowrap transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-amber-600 disabled:cursor-not-allowed disabled:opacity-50";
const btnPrimary = `${btn} bg-stone-900 text-white hover:bg-stone-800 dark:bg-stone-100 dark:text-stone-900 dark:hover:bg-white`;
const btnGhost = `${btn} text-stone-700 hover:bg-stone-200/70 dark:text-stone-300 dark:hover:bg-stone-800`;
const btnOutline = `${btn} border border-stone-300 bg-white text-stone-800 hover:bg-stone-50 dark:border-stone-700 dark:bg-stone-900 dark:text-stone-200 dark:hover:bg-stone-800`;
const btnDanger = `${btn} bg-red-700 text-white hover:bg-red-800`;
const btnLink = "rounded text-xs font-medium text-stone-700 underline decoration-stone-400 underline-offset-2 hover:text-stone-950 hover:decoration-stone-950 focus-visible:outline-2 focus-visible:outline-amber-600 dark:text-stone-300 dark:hover:text-white";
const input = "block w-full rounded-md border border-stone-300 bg-white px-2.5 py-1.5 text-sm shadow-xs outline-none placeholder:text-stone-500 focus:border-amber-600 focus:ring-3 focus:ring-amber-600/20 disabled:opacity-60 aria-[invalid=true]:border-red-600 dark:border-stone-700 dark:bg-stone-900 dark:placeholder:text-stone-400";
const card = "rounded-lg border border-stone-200 bg-white dark:border-stone-800 dark:bg-stone-900";
const muted = "text-stone-600 dark:text-stone-400";
const segment = "inline-flex rounded-md border border-stone-300 bg-white p-0.5 dark:border-stone-700 dark:bg-stone-900";
const segBtn = (on) => `rounded px-2.5 py-1 text-sm focus-visible:outline-2 focus-visible:outline-amber-600 ${on
  ? "bg-stone-900 text-white dark:bg-stone-100 dark:text-stone-900"
  : "text-stone-700 hover:bg-stone-100 hover:text-stone-950 dark:text-stone-300 dark:hover:bg-stone-800 dark:hover:text-white"}`;

function focusKey(el) {
  if (!el || el === document.body) return null;
  if (el.id) return { id: el.id };
  const d = el.dataset;
  return { act: d.act, path: d.path, value: d.value, tab: d.tab, view: d.view, key: d.key, mapk: d.mapk, mapv: d.mapv };
}

function restoreFocus(k, fallback) {
  let el = null;
  if (k?.id) el = document.getElementById(k.id);
  else if (k) {
    el = [...document.querySelectorAll("[data-act],[data-mapk],[data-mapv]")].find((e) =>
      ["act", "path", "value", "tab", "view", "key", "mapk", "mapv"].every((p) => e.dataset[p] === k[p]));
  }
  el = el || (fallback && document.querySelector(fallback));
  el?.focus({ preventScroll: true });
}

function render(fallbackFocus) {
  const app = $("#app");
  if (!S.schema) return;
  if (!$("#shell")) {
    app.innerHTML = `
      <div id="shell" class="flex min-h-screen flex-col">
        <a href="#main" class="sr-only focus:not-sr-only focus:absolute focus:top-2 focus:left-2 focus:z-50 focus:rounded focus:bg-white focus:px-3 focus:py-2 focus:text-sm dark:focus:bg-stone-900">Skip to content</a>
        <header id="hdr" class="sticky top-0 z-20 border-b border-stone-200 bg-stone-100/95 dark:border-stone-800 dark:bg-stone-950/95"></header>
        <div class="flex flex-1">
          <nav id="nav" aria-label="Sections" class="hidden w-60 shrink-0 border-r border-stone-200 px-3 py-4 md:block dark:border-stone-800"></nav>
          <main id="main" tabindex="-1" class="min-w-0 flex-1 px-4 py-6 outline-none md:px-8"></main>
        </div>
        <p id="sr-status" class="sr-only" aria-live="polite"></p>
        <div id="toast" aria-live="polite" class="pointer-events-none fixed inset-x-0 bottom-4 z-30 flex justify-center px-4"></div>
        <dialog id="review" aria-labelledby="review-title" class="m-auto w-[min(42rem,calc(100vw-2rem))] rounded-xl border border-stone-200 bg-white p-0 text-stone-900 shadow-2xl backdrop:bg-stone-950/40 dark:border-stone-800 dark:bg-stone-900 dark:text-stone-100"></dialog>
      </div>`;
  }
  const focus = focusKey(document.activeElement);
  const scroll = window.scrollY;
  const h = viewHash(S.view);
  if (h !== location.hash && S.view.name !== "overview") history.replaceState(null, "", h);
  renderHeader();
  renderNav();
  renderMain();
  restoreFocus(focus, fallbackFocus);
  window.scrollTo(0, scroll);
}

let lastStatus = "";
function renderHeader() {
  const el = $("#hdr");
  if (!el) return;
  const n = changeCount();
  let status, said;
  if (S.pending) { status = `<span class="${muted}">Checking…</span>`; said = ""; }
  else if (S.errors.length) {
    said = `${plural(S.errors.length, "error")}`;
    status = `<a href="#/yaml" class="font-medium text-red-700 underline-offset-2 hover:underline dark:text-red-400">${said}</a>`;
  } else if (n) { said = `${n} unsaved`; status = `<span class="font-medium text-amber-800 dark:text-amber-300">${said}</span>`; }
  else { said = "Saved"; status = `<span class="${muted}">Saved</span>`; }
  if (said && said !== lastStatus) { $("#sr-status").textContent = said; lastStatus = said; }
  const canSave = n && !S.errors.length && !S.saving && S.writable;
  el.innerHTML = `
    <div class="flex flex-wrap items-center gap-x-3 gap-y-2 px-4 py-2.5 md:h-14 md:flex-nowrap md:px-6 md:py-0">
      <a href="#" data-act="go" data-view='{"name":"overview"}' class="rounded font-mono text-sm tracking-tight focus-visible:outline-2 focus-visible:outline-amber-600"><span class="font-semibold">tiamat</span><span class="${muted}"> / config</span></a>
      <span class="hidden min-w-0 truncate font-mono text-xs ${muted} lg:inline" title="${esc(S.path)}">${esc(S.path)}</span>
      <div class="ml-auto flex items-center gap-2 text-sm">
        <span class="tabular-nums">${status}</span>
        <button data-act="discard" class="${btnGhost}" ${n ? "" : "disabled"}>Discard</button>
        <button data-act="save" class="${btnPrimary}" ${canSave ? "" : "disabled"}
          title="${S.writable ? "Review the changes, then write the file and reload the sites (Ctrl+S)" : "The config file is read-only"}">${S.saving ? "Saving…" : `Save<span class="hidden sm:inline"> and reload</span>`}</button>
        <form method="post" action="/logout" class="ml-1 border-l border-stone-300 pl-3 dark:border-stone-700"><button class="${btnLink}">Sign out</button></form>
      </div>
      <label class="w-full md:hidden"><span class="sr-only">Section</span>
        <select id="mnav" class="${input}">
          ${navItems().map((i) => `<option value="${attr(i.view)}" ${sameView(i.view) ? "selected" : ""}>${esc(i.label)}</option>`).join("")}
        </select></label>
    </div>
    ${S.writable ? "" : `<p class="border-t border-amber-300 bg-amber-50 px-4 py-1.5 text-xs text-amber-900 md:px-6 dark:border-amber-900 dark:bg-amber-950/50 dark:text-amber-200">${esc(S.path)} is read-only for this process. You can edit and test, but saving needs a writable mount.</p>`}`;
}

const siteTabs = ["General", "Source", "Signing", "Encryption", "Cache", "Options"];

function navItems() {
  const items = [
    { label: "Overview", view: { name: "overview" } },
    { label: "Server", view: { name: "server" } },
    { label: "Defaults", view: { name: "defaults" } },
  ];
  sites().forEach((s, i) => items.push({ label: siteName(s, i), view: { name: "site", index: i, tab: "General" }, site: s }));
  items.push({ label: "YAML", view: { name: "yaml" } }, { label: "Test", view: { name: "test" } });
  return items;
}

const sameView = (v) => v.name === S.view.name && (v.index ?? -1) === (S.view.index ?? -1);

function renderNav() {
  const item = (i) => {
    const active = sameView(i.view);
    const type = i.site?.source?.type;
    const errs = i.site ? siteErrors(i.site.name) : 0;
    return `<li><button data-act="go" data-view="${attr(i.view)}" ${active ? `aria-current="page"` : ""}
      class="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-sm focus-visible:outline-2 focus-visible:outline-amber-600 ${active
        ? "bg-white font-medium shadow-xs ring-1 ring-stone-200 dark:bg-stone-900 dark:ring-stone-800"
        : "text-stone-700 hover:bg-stone-200/60 dark:text-stone-300 dark:hover:bg-stone-900"}">
      <span class="min-w-0 truncate">${esc(i.label)}</span>
      <span class="ml-auto">${errs ? errBadge(errs) : type ? `<span class="font-mono text-xs ${muted}">${esc(type)}</span>` : ""}</span>
    </button></li>`;
  };
  const all = navItems();
  const head = (t, extra = "") => `<div class="mt-6 mb-1 flex items-center px-2.5 text-xs font-medium ${muted}">${t}${extra}</div>`;
  $("#nav").innerHTML = `
    <ul class="space-y-0.5">${all.slice(0, 3).map(item).join("")}</ul>
    ${head("Sites", `<button data-act="add-site" class="ml-auto inline-flex items-center gap-1 rounded px-1.5 py-1 text-stone-700 hover:bg-stone-200 hover:text-stone-950 focus-visible:outline-2 focus-visible:outline-amber-600 dark:text-stone-300 dark:hover:bg-stone-800 dark:hover:text-white">${icon.plus}Add site</button>`)}
    <ul class="space-y-0.5">${all.slice(3, -2).map(item).join("") || `<li class="px-2.5 text-sm ${muted}">No sites yet</li>`}</ul>
    ${head("Tools")}
    <ul class="space-y-0.5">${all.slice(-2).map(item).join("")}</ul>`;
}

function renderMain() {
  const main = $("#main");
  if (S.view.name === "site" && !sites()[S.view.index]) S.view = { name: "overview" };
  const views = { overview: viewOverview, server: viewServer, defaults: viewDefaults, site: viewSite, yaml: viewYAML, test: viewTest };
  main.innerHTML = `<div class="mx-auto max-w-4xl">${(views[S.view.name] || viewOverview)()}</div>`;
  if (S.view.name === "yaml" && !S.yamlDiff) mountYAML();
}

function renderToast() {
  const el = $("#toast");
  if (!el) return;
  const t = S.toast;
  if (!t) { el.innerHTML = ""; return; }
  const tone = t.kind === "error"
    ? "border-red-300 bg-red-50 text-red-900 dark:border-red-900 dark:bg-red-950 dark:text-red-100"
    : "border-stone-300 bg-white text-stone-900 dark:border-stone-700 dark:bg-stone-900 dark:text-stone-100";
  el.innerHTML = `<div role="${t.kind === "error" ? "alert" : "status"}" class="pointer-events-auto flex max-w-xl items-start gap-3 rounded-lg border px-4 py-3 text-sm shadow-lg ${tone}">
    <p class="min-w-0 break-words">${esc(t.text)}</p>
    ${t.action ? `<button data-act="${esc(t.action.act)}" class="shrink-0 rounded font-medium underline underline-offset-2 focus-visible:outline-2 focus-visible:outline-amber-600">${esc(t.action.label)}</button>` : ""}
    <button data-act="toast-close" class="-m-1 shrink-0 rounded p-1 ${muted} hover:text-stone-950 focus-visible:outline-2 focus-visible:outline-amber-600 dark:hover:text-white" aria-label="Dismiss">${icon.close}</button>
  </div>`;
}

function pageHead(title, sub, actions = "") {
  return `<div class="mb-6 flex flex-wrap items-end gap-3">
    <div class="min-w-0"><h1 class="text-xl font-semibold tracking-tight">${title}</h1>
    ${sub ? `<p class="mt-1 text-sm ${muted}">${sub}</p>` : ""}</div>
    <div class="ml-auto flex flex-wrap items-center gap-2">${actions}</div></div>`;
}

function syntaxBlock() {
  return `<div class="${card} p-5 text-sm"><p class="font-medium">The YAML has a syntax error, so the forms are paused.</p>
    <p class="mt-1 ${muted}">${esc(S.errors[0] || "")}</p>
    <a href="#/yaml" class="${btnOutline} mt-4">Fix in YAML</a></div>`;
}

function reviewBody() {
  const c = changeSummary();
  const names = (l) => l.map((n) => `<span class="font-medium">${esc(n)}</span>`).join(", ");
  const items = [];
  if (c.added.length) items.push(`Adds ${names(c.added)}`);
  if (c.removed.length) items.push(`Removes ${names(c.removed)}`);
  if (c.changed.length) items.push(`Changes ${names(c.changed)}`);
  if (c.defaults) items.push(`Changes <span class="font-medium">Defaults</span>, inherited by every site`);
  if (c.server.length) items.push(`Changes server settings (<span class="font-mono">${c.server.map(esc).join(", ")}</span>). <span class="font-medium text-amber-800 dark:text-amber-300">These take effect only after a restart.</span>`);
  if (!items.length) items.push("Only formatting or comments change.");
  return `<form method="dialog" class="flex max-h-[85vh] flex-col">
    <div class="border-b border-stone-200 px-5 py-4 dark:border-stone-800">
      <h2 id="review-title" class="text-base font-semibold">Save and reload?</h2>
      <p class="mt-1 text-sm ${muted}">Writes <span class="font-mono">${esc(S.path)}</span>, keeps the current file as <span class="font-mono">.bak</span>, then reloads ${plural(sites().length, "site")} without dropping requests.</p>
      <ul class="mt-3 list-disc space-y-1 pl-5 text-sm">${items.map((i) => `<li>${i}</li>`).join("")}</ul>
    </div>
    <div class="min-h-0 flex-1 overflow-auto">${diffView(true)}</div>
    <div class="flex justify-end gap-2 border-t border-stone-200 px-5 py-3 dark:border-stone-800">
      <button value="cancel" class="${btnGhost}">Keep editing</button>
      <button id="review-confirm" type="button" data-act="save-confirm" class="${btnPrimary}">Save and reload</button>
    </div></form>`;
}

function viewOverview() {
  const list = sites();
  const errs = S.errors.length ? `
    <section aria-labelledby="ov-errors" class="mb-6 rounded-lg border border-red-300 bg-red-50 p-4 text-sm dark:border-red-900 dark:bg-red-950/40">
      <h2 id="ov-errors" class="font-medium text-red-900 dark:text-red-200">The draft does not validate, so it cannot be saved</h2>
      <ul class="mt-2 list-disc space-y-1 pl-5 font-mono text-[13px] text-red-800 dark:text-red-300">${S.errors.map((e) => `<li>${esc(e)}</li>`).join("")}</ul>
    </section>` : "";
  const rows = list.map((s, i) => {
    const src = s?.source || {};
    const where = src.type === "s3" ? `s3://${src.bucket || "?"}/${src.prefix || ""}` : src.type === "http" ? src.base_url : src.root;
    const keys = (s?.signing?.keys || []).length;
    const signing = keys ? plural(keys, "key") : s?.signing?.allow_unsigned ? `<span class="font-medium text-amber-800 dark:text-amber-300">Unsigned</span>` : `<span class="font-medium text-red-700 dark:text-red-400">No keys</span>`;
    const overrides = Object.keys(s?.options || {}).length;
    const n = siteErrors(s?.name);
    return `<tr class="border-t border-stone-200 dark:border-stone-800">
      <td class="py-3 pr-4 pl-4 align-top"><a href="${esc(viewHash({ name: "site", index: i }))}" class="font-medium underline-offset-2 hover:underline">${esc(siteName(s, i))}</a>
        ${n ? `<span class="ml-1.5 rounded bg-red-100 px-1.5 text-xs font-medium text-red-800 dark:bg-red-950 dark:text-red-200">${plural(n, "error")}</span>` : ""}
        <div class="mt-0.5 font-mono text-xs ${muted}">${esc((s?.hosts || []).join(", "))}${esc(s?.path_prefix || "")}</div></td>
      <td class="py-3 pr-4 align-top"><span class="font-mono text-xs">${esc(src.type || "?")}</span><div class="mt-0.5 max-w-56 truncate font-mono text-xs ${muted}" title="${esc(where)}">${esc(where)}</div></td>
      <td class="py-3 pr-4 align-top text-sm">${signing}${s?.encryption?.key ? `<div class="text-xs ${muted}">Encrypted paths${s.encryption.required ? " required" : ""}</div>` : ""}</td>
      <td class="py-3 pr-4 align-top font-mono text-xs">${esc(s?.cache?.type || "none")}</td>
      <td class="py-3 pr-4 align-top text-sm tabular-nums">${overrides || `<span class="${muted}">–</span>`}</td>
    </tr>`;
  }).join("");
  return pageHead("Overview", `${plural(list.length, "site")} in <span class="font-mono">${esc(S.path)}</span>. Edits stay in this draft until you save.`,
    `<button data-act="add-site" class="${btnOutline}">${icon.plus}Add site</button><a href="#/test" class="${btnOutline}">Test a URL</a>`) + errs + `
    <div class="${card} overflow-x-auto">
      <table class="w-full text-left text-sm">
        <thead class="text-xs ${muted}"><tr><th scope="col" class="py-2 pr-4 pl-4 font-medium">Site</th><th scope="col" class="py-2 pr-4 font-medium">Source</th><th scope="col" class="py-2 pr-4 font-medium">Signing</th><th scope="col" class="py-2 pr-4 font-medium">Cache</th><th scope="col" class="py-2 pr-4 font-medium">Overrides</th></tr></thead>
        <tbody>${rows || `<tr><td colspan="5" class="border-t border-stone-200 p-4 ${muted} dark:border-stone-800">No sites. Add one to start serving images.</td></tr>`}</tbody>
      </table>
    </div>
    <p class="mt-4 text-xs ${muted}">Saving shows the changes first, then writes the file and reloads the sites like <span class="font-mono">SIGHUP</span>. Server settings apply after a restart.</p>`;
}

function viewServer() {
  if (!S.model) return syntaxBlock();
  const ctx = { scope: null, inheritable: true, origin: "Default", inherited: (k) => get(S.builtin.server, k) };
  return pageHead("Server", "Process-wide settings. Changes here apply after a restart.") +
    `<div class="${card} divide-y divide-stone-200 dark:divide-stone-800">${S.schema.server.map((f) => fieldRow(f, ["server", f.key], [f.key], ctx)).join("")}</div>`;
}

function viewDefaults() {
  if (!S.model) return syntaxBlock();
  const ctx = { scope: null, inheritable: true, origin: "Built-in", inherited: (k) => get(S.builtin.options, k) };
  return pageHead("Defaults", "Options every site inherits. Sites override them in their Options tab.") +
    optionsForm(["defaults"], ctx);
}

function viewSite() {
  if (!S.model) return syntaxBlock();
  const i = S.view.index;
  const s = sites()[i] || {};
  const tab = S.view.tab || "General";
  const base = ["sites", i];
  const byKey = Object.fromEntries(S.schema.site.map((f) => [f.key, f]));
  const ctx = { scope: s.name, inheritable: false };
  let body;
  if (tab === "General") {
    body = `<div class="${card} divide-y divide-stone-200 dark:divide-stone-800">${["name", "hosts", "path_prefix"].map((k) => fieldRow(byKey[k], [...base, k], [k], ctx)).join("")}</div>`;
  } else if (tab === "Options") {
    body = optionsForm([...base, "options"], { scope: s.name, inheritable: true, origin: "Defaults", inherited: (k) => get(S.effective?.defaults, k) });
  } else {
    const f = byKey[tab.toLowerCase()];
    body = `<div class="${card} divide-y divide-stone-200 dark:divide-stone-800">${groupRows(f, [...base, f.key], [f.key], ctx)}</div>`;
  }
  const del = S.confirmDelete
    ? `<span class="text-sm">Delete <b>${esc(s.name)}</b> from the draft?</span><button id="del-confirm" data-act="del-site" class="${btnDanger}">Delete</button><button data-act="cancel-del" class="${btnGhost}">Cancel</button>`
    : `<button data-act="test-site" class="${btnOutline}">Test</button><button data-act="dup-site" class="${btnOutline}">Duplicate</button><button data-act="ask-del" class="${btnGhost} text-red-700 dark:text-red-400">Delete</button>`;
  return pageHead(esc(siteName(s, i)), `<span class="font-mono">${esc((s.hosts || []).join(", "))}${esc(s.path_prefix || "")}</span>`, del) + `
    <div role="tablist" aria-label="Site settings" class="mb-5 flex gap-1 overflow-x-auto overflow-y-hidden border-b border-stone-200 dark:border-stone-800">
      ${siteTabs.map((t) => {
        const on = t === tab;
        const n = siteTabErrors(s.name, t);
        return `<button role="tab" id="tab-${t}" aria-selected="${on}" aria-controls="site-panel" tabindex="${on ? 0 : -1}" data-act="tab" data-tab="${t}"
        class="-mb-px inline-flex items-center gap-1.5 border-b-2 px-3 py-2 text-sm whitespace-nowrap focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-amber-600 ${on ? "border-amber-600 font-medium text-stone-950 dark:text-white" : "border-transparent text-stone-600 hover:text-stone-950 dark:text-stone-400 dark:hover:text-white"}">${t}${errBadge(n)}</button>`;
      }).join("")}
    </div><div id="site-panel" role="tabpanel" aria-labelledby="tab-${tab}">${body}</div>`;
}

const tabKeys = { General: /\b(name|hosts?|path_prefix)\b/, Source: /\bsource\./, Signing: /\bsigning\./, Encryption: /\bencryption\./, Cache: /\bcache\./ };
function siteTabErrors(name, tab) {
  const own = S.errors.filter((e) => e.startsWith(`site "${name}"`)).map((e) => e.replace(/^site "[^"]*"(?: options)?: /, ""));
  if (tab === "Options") return own.filter((e) => !Object.values(tabKeys).some((r) => r.test(e))).length;
  return own.filter((e) => tabKeys[tab].test(e)).length;
}

function optionsForm(base, ctx) {
  const q = S.filter.q.trim().toLowerCase();
  const setHere = (f) => isSet(get(S.model, [...base, f.key]));
  const match = (f) => !q || f.key.includes(q) || (f.help || "").toLowerCase().includes(q) || (f.fields || []).some(match);
  const shown = S.schema.options.filter((f) => match(f) && (!S.filter.overrides || setHere(f)));
  const overrides = S.schema.options.filter(setHere).length;
  const groups = [];
  for (const f of shown) {
    let g = groups.find((x) => x.name === f.group);
    if (!g) groups.push((g = { name: f.group || "Other", fields: [] }));
    g.fields.push(f);
  }
  const bar = `<div class="mb-5 flex flex-wrap items-center gap-3">
    <label class="min-w-48 flex-1"><span class="sr-only">Filter options</span>
      <input id="opt-filter" type="search" class="${input}" value="${esc(S.filter.q)}" placeholder="Filter ${S.schema.options.length} options, e.g. ttl" autocomplete="off" spellcheck="false"></label>
    <label class="inline-flex items-center gap-2 text-sm"><input id="opt-overrides" type="checkbox" ${S.filter.overrides ? "checked" : ""} class="size-4">
      Only set here <span class="${muted} tabular-nums">(${overrides})</span></label>
  </div>
  <p class="mb-4 text-sm ${muted}">${ctx.origin === "Defaults"
    ? `Empty fields inherit from <a href="#/defaults" class="underline underline-offset-2">Defaults</a>.`
    : "Empty fields use the built-in value."} Values set here are marked <span class="rounded bg-amber-100 px-1.5 py-0.5 text-xs font-medium text-amber-900 dark:bg-amber-950 dark:text-amber-200">Set</span>.</p>`;
  if (!groups.length) return bar + `<div class="${card} p-5 text-sm ${muted}">${S.filter.overrides && !q ? "Nothing is set here yet; every option is inherited." : "No option matches the filter."}</div>`;
  return bar + `<div class="space-y-8">${groups.map((g) => `
    <section aria-labelledby="g-${esc(g.name)}">
      <h2 id="g-${esc(g.name)}" class="mb-2 text-sm font-semibold">${esc(g.name)}</h2>
      <div class="${card} divide-y divide-stone-200 dark:divide-stone-800">
        ${g.fields.map((f) => f.type === "group" ? groupRows(f, [...base, f.key], [f.key], { ...ctx, onlySet: S.filter.overrides }) : fieldRow(f, [...base, f.key], [f.key], ctx)).join("")}
      </div></section>`).join("")}</div>`;
}

function typeOf(path) {
  const i = path.findIndex((p) => p === "source" || p === "cache");
  if (i < 0) return null;
  const t = get(S.model, [...path.slice(0, i + 1), "type"]);
  return t || (path[i] === "cache" ? "none" : "");
}

function groupRows(f, path, keyPath, ctx) {
  return f.fields.map((sub) => {
    const p = [...path, sub.key], k = [...keyPath, sub.key];
    const t = sub.types && typeOf(p);
    const applies = !sub.types || sub.types.includes(t);
    if ((!applies || ctx.onlySet) && !isSet(get(S.model, p))) return "";
    if (sub.type === "group") {
      return `<div class="bg-stone-50 px-4 py-2 font-mono text-xs ${muted} dark:bg-stone-950/40">${esc(k.join("."))}</div>` + groupRows(sub, p, k, ctx);
    }
    return fieldRow(sub, p, k, ctx, applies ? "" : t);
  }).join("");
}

const fieldId = (path) => "f-" + path.join("-");

function showValue(v) {
  if (!isSet(v)) return "";
  if (Array.isArray(v)) return v.length ? v.join(", ") : "none";
  if (typeof v === "object") return Object.entries(v).map(([k, x]) => `${k}: ${x}`).join(", ") || "none";
  if (typeof v === "boolean") return v ? "on" : "off";
  return String(v);
}

function fieldRow(f, path, keyPath, ctx, unusedFor = "") {
  const raw = get(S.model, path);
  const id = fieldId(path);
  const here = isSet(raw);
  const inherited = ctx.inheritable ? ctx.inherited(keyPath) : undefined;
  const errs = errorsFor(ctx.scope, keyPath.join("."));
  const notes = [];
  if (unusedFor) notes.push(`<p class="text-xs font-medium text-amber-800 dark:text-amber-300">Not used with type ${esc(unusedFor)}. <button data-act="unset" data-path="${attr(path)}" class="${btnLink}">Remove</button></p>`);
  if (ctx.inheritable && f.type !== "bool") {
    if (here) notes.push(`<p class="text-xs ${muted}">${ctx.origin}: <span class="font-mono">${esc(showValue(inherited)) || "not set"}</span> · <button data-act="unset" data-path="${attr(path)}" class="${btnLink}">Use ${ctx.origin.toLowerCase()}</button></p>`);
    else if (isSet(inherited) && inherited !== "" && f.type !== "map") notes.push(`<p class="text-xs ${muted}">Inherits <span class="font-mono">${esc(showValue(inherited)) || "empty"}</span> from ${ctx.origin.toLowerCase()}</p>`);
  }
  if (f.secret && typeof raw === "string" && raw && !raw.includes("${")) notes.push(`<p class="text-xs font-medium text-amber-800 dark:text-amber-300">Stored in plain text. Prefer <span class="font-mono">\${ENV_VAR}</span>.</p>`);
  errs.forEach((e, n) => notes.push(`<p id="${id}-err${n}" class="text-xs font-medium text-red-700 dark:text-red-400">${esc(e)}</p>`));
  const described = errs.map((_, n) => `${id}-err${n}`).join(" ");
  return `<div class="grid gap-2 px-4 py-3.5 sm:grid-cols-[minmax(0,15rem)_minmax(0,1fr)] sm:gap-6">
    <div class="min-w-0">
      <div class="flex flex-wrap items-center gap-2"><label for="${id}" class="font-mono text-[13px] font-medium">${esc(f.key)}</label>
        ${here && ctx.inheritable ? `<span class="rounded bg-amber-100 px-1.5 py-0.5 text-xs font-medium text-amber-900 dark:bg-amber-950 dark:text-amber-200">Set</span>` : ""}
        ${f.secret ? `<span class="rounded bg-stone-200 px-1.5 py-0.5 text-xs font-medium text-stone-700 dark:bg-stone-800 dark:text-stone-300">Secret</span>` : ""}</div>
      ${f.help ? `<p class="mt-0.5 text-xs ${muted}">${esc(f.help)}</p>` : ""}
    </div>
    <div class="min-w-0 space-y-1.5">${control(f, path, raw, inherited, ctx, described)}${notes.join("")}</div>
  </div>`;
}

function control(f, path, raw, inherited, ctx, described) {
  const id = fieldId(path);
  const p = attr(path);
  const aria = described ? `aria-invalid="true" aria-describedby="${described}"` : "";
  const ph = isSet(inherited) ? esc(showValue(inherited)) : "";
  const radios = (opts, sel, label) => `<div id="${id}" role="radiogroup" aria-label="${esc(label)}" ${aria} class="${segment}">
    ${opts.map(([v, l]) => `<button type="button" role="radio" aria-checked="${v === sel}" tabindex="${v === sel ? 0 : -1}" data-act="radio" data-path="${p}" data-value="${esc(v)}" data-kind="${f.type}" class="${segBtn(v === sel)}">${esc(l)}</button>`).join("")}</div>`;
  switch (f.type) {
    case "bool": {
      const cur = isSet(raw) ? String(raw) : "";
      if (ctx.inheritable) {
        return radios([["", `Inherit (${isSet(inherited) ? (inherited ? "on" : "off") : "off"})`], ["true", "On"], ["false", "Off"]], cur, f.key);
      }
      return radios([["", "Not set (off)"], ["true", "On"], ["false", "Off"]], cur, f.key);
    }
    case "list":
      if (f.enum) {
        const cur = Array.isArray(raw) ? raw : Array.isArray(inherited) ? inherited : [];
        return `<fieldset id="${id}" ${aria} class="flex flex-wrap gap-x-4 gap-y-2"><legend class="sr-only">${esc(f.key)}</legend>${f.enum.map((v) => `<label class="inline-flex min-h-6 items-center gap-1.5 font-mono text-sm">
          <input type="checkbox" data-list="${p}" value="${esc(v)}" ${cur.includes(v) ? "checked" : ""} class="size-4">${esc(v)}</label>`).join("")}</fieldset>`;
      }
      return `<input id="${id}" data-field="${p}" data-type="list" ${aria} class="${input} font-mono" value="${esc(showValue(raw))}" placeholder="${ph || "comma, separated"}" autocomplete="off" spellcheck="false">`;
    case "map":
      return mapControl(f, path, raw, inherited, ctx);
    case "keys":
      return keysControl(f, path, raw);
  }
  if (f.enum && !ctx.inheritable && f.enum.length <= 4) {
    const cur = isSet(raw) ? String(raw) : (f.key === "type" && path.includes("cache") ? "none" : "");
    return radios(f.enum.map((v) => [v, v]), cur, f.key);
  }
  if (f.enum) {
    return `<select id="${id}" data-field="${p}" data-type="string" ${aria} class="${input} font-mono">
      ${ctx.inheritable || !isSet(raw) ? `<option value="">${isSet(inherited) ? `Inherit (${esc(inherited)})` : "Not set"}</option>` : ""}
      ${f.enum.map((v) => `<option ${raw === v ? "selected" : ""}>${esc(v)}</option>`).join("")}
      ${isSet(raw) && !f.enum.includes(raw) ? `<option selected>${esc(raw)}</option>` : ""}</select>`;
  }
  const num = f.type === "int" || f.type === "float";
  return `<input id="${id}" data-field="${p}" data-type="${f.type}" ${aria} class="${input} font-mono" value="${esc(isSet(raw) ? raw : "")}"
    placeholder="${ph}" ${num ? `inputmode="${f.type === "int" ? "numeric" : "decimal"}"` : ""} autocomplete="off" spellcheck="false">`;
}

function mapControl(f, path, raw, inherited, ctx) {
  const p = attr(path);
  const id = fieldId(path);
  const entries = Object.entries(isSet(raw) && typeof raw === "object" ? raw : {});
  const row = ([k, v], i) => `<div class="flex gap-2">
    <input id="${id}-k${i}" aria-label="${esc(f.key)} name ${i + 1}" data-mapk="${p}" class="${input} font-mono" value="${esc(k)}" placeholder="name" spellcheck="false">
    <input id="${id}-v${i}" aria-label="${esc(f.key)} value ${i + 1}" data-mapv="${p}" class="${input} font-mono" value="${esc(v)}" placeholder="value" spellcheck="false">
    <button type="button" data-act="map-del" data-path="${p}" data-key="${esc(k)}" class="${btnGhost} px-2" aria-label="Remove ${esc(k)}">${icon.close}</button></div>`;
  const inh = !isSet(raw) && ctx.inheritable && isSet(inherited) && Object.keys(inherited).length
    ? `<p class="text-xs ${muted}">Inherits <span class="font-mono">${esc(showValue(inherited))}</span> from ${ctx.origin.toLowerCase()}. Adding an entry replaces the whole map.</p>` : "";
  return `<div id="${id}" class="space-y-2">${inh}${entries.map(row).join("")}
    <button type="button" id="${id}-add" data-act="map-add" data-path="${p}" class="${btnGhost} -ml-2 text-xs">${icon.plus}Add entry</button></div>`;
}

function envName(suffix) {
  const s = sites()[S.view.index];
  const base = String(s?.name || "SITE").toUpperCase().replace(/[^A-Z0-9]+/g, "_");
  let name = `${base}_${suffix}`, n = 2;
  while (S.yaml.includes(`\${${name}}`)) name = `${base}_${suffix}${n++}`;
  return name;
}

function keysControl(f, path, raw) {
  const p = attr(path);
  const id = fieldId(path);
  const list = Array.isArray(raw) ? raw : [];
  const rows = list.map((k, i) => `<div class="rounded-md border border-stone-200 p-3 dark:border-stone-800">
    <div class="mb-1 flex items-center text-xs ${muted}">Key ${i + 1} · ${i === 0 ? "signs new URLs" : "verifies only"}
      <button type="button" data-act="key-del" data-path="${attr([...path, i])}" class="ml-auto ${btnLink}">Remove</button></div>
    ${f.fields.map((sub) => `<label class="mt-2 block font-mono text-xs ${muted}" for="${fieldId([...path, i, sub.key])}">${esc(sub.key)}</label>
      <input id="${fieldId([...path, i, sub.key])}" data-field="${attr([...path, i, sub.key])}" data-type="string" class="${input} mt-1 font-mono" value="${esc(k?.[sub.key] ?? "")}" autocomplete="off" spellcheck="false">
      ${typeof k?.[sub.key] === "string" && k[sub.key] && !k[sub.key].includes("${") ? `<p class="mt-1 text-xs font-medium text-amber-800 dark:text-amber-300">Plain text. Prefer <span class="font-mono">\${ENV_VAR}</span>.</p>` : ""}`).join("")}
  </div>`).join("");
  const g = S.generated && same(S.generated.path, path) ? S.generated : null;
  const gen = g ? `<div class="rounded-md border border-amber-300 bg-amber-50 p-3 text-sm dark:border-amber-900 dark:bg-amber-950/40">
      <p class="font-medium">New key pair</p>
      <p class="mt-0.5 text-xs ${muted}">Add these to the server environment, then reference them from the file.</p>
      <pre class="mt-2 overflow-x-auto rounded bg-white p-2 font-mono text-xs dark:bg-stone-950">${esc(g.keyVar)}=${esc(g.key)}\n${esc(g.saltVar)}=${esc(g.salt)}</pre>
      <div class="mt-2 flex flex-wrap gap-2">
        <button type="button" data-act="copy" data-copy="${esc(`${g.keyVar}=${g.key}\n${g.saltVar}=${g.salt}`)}" class="${btnOutline}">Copy</button>
        <button type="button" id="${id}-use-env" data-act="key-env" data-path="${p}" class="${btnPrimary}">Add as \${${esc(g.keyVar)}}</button>
        <button type="button" data-act="key-plain" data-path="${p}" class="${btnGhost}">Add as plain text</button>
        <button type="button" data-act="key-dismiss" class="${btnGhost}">Discard pair</button>
      </div></div>` : "";
  return `<div id="${id}" class="space-y-3">${rows || `<p class="text-sm ${muted}">No keys.</p>`}${gen}
    <div class="flex flex-wrap gap-2"><button type="button" id="${id}-gen" data-act="key-gen" data-path="${p}" class="${btnOutline}">Generate key</button>
    <button type="button" id="${id}-add" data-act="key-add" data-path="${p}" class="${btnGhost}">${icon.plus}Add empty key</button></div></div>`;
}

function yamlErrors() {
  const n = changeCount();
  const errs = S.errors.length
    ? `<ul class="mt-3 space-y-1 text-sm">${S.errors.map((e) => {
      const m = e.match(/line (\d+)/);
      return `<li class="font-mono text-[13px] text-red-700 dark:text-red-400">${m ? `<button data-act="goto-line" data-line="${m[1]}" class="underline underline-offset-2">Line ${m[1]}</button> ` : ""}${esc(e)}</li>`;
    }).join("")}</ul>`
    : `<p class="mt-3 text-sm ${muted}">Valid. ${n ? "Save to apply." : "Matches the file on disk."}</p>`;
  return `<div id="yaml-errors">${errs}</div>`;
}

function viewYAML() {
  const n = changeCount();
  return pageHead("YAML", `The file as it will be written. <span class="font-mono">\${VAR}</span> is expanded from the environment when loaded.`,
    `<div role="tablist" aria-label="YAML view" class="${segment}">
      <button role="tab" id="yaml-edit" aria-selected="${!S.yamlDiff}" tabindex="${S.yamlDiff ? -1 : 0}" data-act="yaml-mode" data-diff="0" class="${segBtn(!S.yamlDiff)}">Edit</button>
      <button role="tab" id="yaml-changes" aria-selected="${S.yamlDiff}" tabindex="${S.yamlDiff ? 0 : -1}" data-act="yaml-mode" data-diff="1" class="${segBtn(S.yamlDiff)}">Changes${n ? ` (${n})` : ""}</button></div>`) +
    (S.yamlDiff ? `<div class="${card} overflow-hidden">${diffView(false)}</div>` : `
    <div class="${card} flex overflow-hidden">
      <pre id="gutter" aria-hidden="true" class="m-0 shrink-0 overflow-hidden border-r border-stone-200 bg-stone-50 px-2 py-3 text-right font-mono text-[13px] leading-5 text-stone-500 tabular-nums select-none dark:border-stone-800 dark:bg-stone-950/40 dark:text-stone-500"></pre>
      <textarea id="yaml" aria-label="tiamat.yaml" aria-describedby="yaml-hint" spellcheck="false" autocapitalize="off" wrap="off"
        class="block h-[70vh] min-h-80 w-full resize-y bg-transparent px-3 py-3 font-mono text-[13px] leading-5 outline-none"></textarea>
    </div>
    <p id="yaml-hint" class="mt-2 text-xs ${muted}">Tab indents. Press Esc, then Tab, to leave the editor.</p>`) + yamlErrors();
}

function diffView(compact) {
  const d = diffLines(S.saved, S.yaml);
  if (!d) return `<p class="p-4 text-sm">The file is too large to diff here.</p>`;
  if (S.yaml === S.saved) return `<p class="p-5 text-sm ${muted}">No changes. The draft matches the file on disk.</p>`;
  const ctxLines = compact ? 2 : 3;
  const keep = d.map((l, i) => d.slice(Math.max(0, i - ctxLines), i + ctxLines + 1).some((x) => x[0] !== " "));
  let out = "", gap = 0;
  const flush = () => { if (gap) out += `<div class="bg-stone-50 px-3 py-0.5 text-xs ${muted} dark:bg-stone-950/40">${plural(gap, "unchanged line")}</div>`; gap = 0; };
  d.forEach((l, i) => {
    if (!keep[i]) { gap++; return; }
    flush();
    const tone = l[0] === "+" ? "bg-emerald-50 text-emerald-900 dark:bg-emerald-950/50 dark:text-emerald-200" : l[0] === "-" ? "bg-red-50 text-red-900 dark:bg-red-950/50 dark:text-red-200" : "";
    const sign = l[0] === "+" ? `<span class="sr-only">added</span>+` : l[0] === "-" ? `<span class="sr-only">removed</span>−` : "";
    out += `<div class="flex ${tone}"><span class="w-12 shrink-0 pr-2 text-right ${muted} tabular-nums select-none">${l[2] ?? ""}</span><span class="w-4 shrink-0 select-none">${sign}</span><span class="whitespace-pre">${esc(l[1])}</span></div>`;
  });
  flush();
  return `<div class="overflow-x-auto py-2 font-mono text-[13px] leading-5">${out}</div>`;
}

let yamlTimer;
let yamlEscaped = false;
function mountYAML() {
  const ta = $("#yaml");
  if (!ta) return;
  ta.value = S.yaml;
  const gutter = $("#gutter");
  const lines = () => { gutter.textContent = Array.from({ length: ta.value.split("\n").length }, (_, i) => i + 1).join("\n"); };
  lines();
  ta.addEventListener("scroll", () => { gutter.scrollTop = ta.scrollTop; });
  ta.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { yamlEscaped = true; return; }
    if (e.key === "Tab" && !e.shiftKey && !yamlEscaped) { e.preventDefault(); ta.setRangeText("  ", ta.selectionStart, ta.selectionEnd, "end"); ta.dispatchEvent(new Event("input")); }
    if (e.key !== "Tab") yamlEscaped = false;
  });
  ta.addEventListener("input", () => {
    S.yaml = ta.value;
    lines();
    renderHeader();
    clearTimeout(yamlTimer);
    yamlTimer = setTimeout(() => {
      S.pending++;
      renderHeader();
      chain = chain.then(async () => {
        try {
          const st = await api("POST", "/api/draft", { yaml: S.yaml, ops: [] });
          if (st.yaml === S.yaml) applyState(st);
        } catch (e) { toast("error", e.message); }
        S.pending--;
        renderHeader(); renderNav();
        const box = $("#yaml-errors");
        if (box) box.outerHTML = yamlErrors();
      });
    }, 400);
  });
}

function gotoLine(n) {
  const ta = $("#yaml");
  if (!ta) return;
  const lines = ta.value.split("\n");
  const start = lines.slice(0, n - 1).reduce((a, l) => a + l.length + 1, 0);
  ta.focus();
  ta.setSelectionRange(start, start + (lines[n - 1] || "").length);
  ta.scrollTop = Math.max(0, (n - 5) * 20);
}

const formats = ["", "jpeg", "png", "webp", "avif", "jxl", "gif", "mp4", "webm"];
const accepts = [
  ["", "Modern browser (AVIF, WebP)"],
  ["image/webp,image/*,*/*;q=0.8", "WebP only"],
  ["image/*,*/*;q=0.8", "Legacy (original format)"],
];

function testSpec() {
  const t = S.test;
  const opts = t.options.trim().replace(/^\/+|\/+$/g, "");
  let spec = (opts ? opts + "/" : "") + t.path.trim().replace(/^\/+/, "");
  if (t.format) spec += "@" + t.format;
  return spec;
}

function viewTest() {
  const t = S.test;
  const list = sites();
  if (!list.find((s) => s?.name === t.site) && list.length) t.site = list[0].name;
  const eff = effSite(t.site);
  const presets = Object.keys(eff?.options?.presets || {});
  const hasEnc = !!list.find((s) => s?.name === t.site)?.encryption?.key;
  const disabled = S.errors.length ? "disabled" : "";
  const sel = (id, opts, cur) => `<select id="${id}" data-test="${id.slice(2)}" class="${input}">${opts.map(([v, l]) => `<option value="${esc(v)}" ${v === cur ? "selected" : ""}>${esc(l)}</option>`).join("")}</select>`;
  const lbl = (f, text) => `<label for="${f}" class="mb-1 block text-sm font-medium">${text}</label>`;
  return pageHead("Test", "Sign a URL and render it with the draft config, saved or not. Requests go through the same workers as live traffic.") + `
    ${S.errors.length ? `<p class="mb-4 rounded-md border border-red-300 bg-red-50 px-3 py-2 text-sm text-red-900 dark:border-red-900 dark:bg-red-950/40 dark:text-red-200">Fix the ${plural(S.errors.length, "validation error")} first. <a href="#/yaml" class="underline underline-offset-2">Show</a></p>` : ""}
    <form id="test-form" class="${card} grid gap-4 p-4 sm:grid-cols-2">
      <div>${lbl("t-site", "Site")}${sel("t-site", list.map((s) => [s?.name, s?.name]), t.site)}</div>
      <div>${lbl("t-path", "Source path")}<input id="t-path" data-test="path" class="${input} font-mono" value="${esc(t.path)}" placeholder="photos/example.jpg" autocomplete="off" spellcheck="false"></div>
      <div class="sm:col-span-2">${lbl("t-options", "Options")}<input id="t-options" data-test="options" aria-describedby="t-options-hint" class="${input} font-mono" value="${esc(t.options)}" placeholder="rs:fill:600:400/g:sm/q:80" autocomplete="off" spellcheck="false">
        <p id="t-options-hint" class="mt-1 text-xs ${muted}">Slash-separated, e.g. <span class="font-mono">rs:fit:800:0</span> resize, <span class="font-mono">g:sm</span> smart crop, <span class="font-mono">q:75</span> quality, <span class="font-mono">bl:3</span> blur.</p>
        ${presets.length ? `<div class="mt-2 flex flex-wrap items-center gap-1.5 text-xs"><span class="${muted}">Presets</span>${presets.map((p) => `<button type="button" data-act="preset" data-preset="${esc(p)}" class="min-h-6 rounded-full border border-stone-300 px-2.5 py-0.5 font-mono hover:border-amber-600 focus-visible:outline-2 focus-visible:outline-amber-600 dark:border-stone-700">${esc(p)}</button>`).join("")}</div>` : ""}</div>
      <div>${lbl("t-format", "Format")}${sel("t-format", formats.map((f) => [f, f || "Negotiate from Accept"]), t.format)}</div>
      <div>${lbl("t-accept", "Accept header")}${sel("t-accept", accepts, t.accept)}</div>
      <div>${lbl("t-expires", "Expires in")}<input id="t-expires" data-test="expires" class="${input} font-mono" value="${esc(t.expires)}" placeholder="Never, or e.g. 24h" autocomplete="off"></div>
      <fieldset class="flex flex-wrap items-end gap-4 text-sm"><legend class="sr-only">Flags</legend>
        <label class="inline-flex min-h-6 items-center gap-2 ${hasEnc ? "" : "opacity-60"}" ${hasEnc ? "" : `title="This site has no encryption.key"`}><input id="t-encrypt" type="checkbox" data-test="encrypt" ${t.encrypt && hasEnc ? "checked" : ""} ${hasEnc ? "" : "disabled"} class="size-4">Encrypt path</label>
        <label class="inline-flex min-h-6 items-center gap-2"><input id="t-info" type="checkbox" data-test="info" ${t.info ? "checked" : ""} class="size-4">/info JSON</label>
      </fieldset>
      <div class="flex flex-wrap gap-2 sm:col-span-2">
        <button type="submit" class="${btnPrimary}" ${disabled}>Render</button>
        <button type="button" data-act="sign" class="${btnOutline}" ${disabled}>Sign only</button>
      </div>
    </form>
    <div id="test-out" class="mt-6" aria-live="polite">${previewOut()}</div>
    <section aria-labelledby="sources-title" class="mt-10">
      <div class="mb-3 flex items-center gap-3"><h2 id="sources-title" class="text-base font-semibold">Sources</h2>
        <button data-act="check" class="${btnOutline} ml-auto" ${disabled}>Check sources</button></div>
      <p class="mb-3 text-sm ${muted}">Opens every source and result cache, like <span class="font-mono">tiamat check</span>.</p>
      <div aria-live="polite">${checksOut()}</div>
    </section>`;
}

function previewOut() {
  if (S.previewError) return `<p role="alert" class="rounded-md border border-red-300 bg-red-50 px-3 py-2 text-sm text-red-900 dark:border-red-900 dark:bg-red-950/40 dark:text-red-200">${esc(S.previewError)}</p>`;
  const r = S.preview;
  if (!r) return "";
  if (r.loading) return `<p class="text-sm ${muted}">Rendering…</p>`;
  const copy = (v) => `<button type="button" data-act="copy" data-copy="${esc(v)}" class="${btnLink}">Copy</button>`;
  const line = (k, v) => v ? `<div class="grid gap-1 py-2 sm:grid-cols-[7rem_minmax(0,1fr)_auto] sm:gap-3"><dt class="text-xs ${muted}">${k}</dt><dd class="font-mono text-[13px] break-all">${esc(v)}</dd>${copy(v)}</div>` : "";
  const ok = r.status >= 200 && r.status < 300;
  let media = "";
  if (r.id) {
    const src = `/api/preview/${r.id}`;
    media = r.type.startsWith("video/")
      ? `<video src="${src}" controls class="max-h-[60vh] max-w-full"></video>`
      : `<img src="${src}" alt="Rendered preview of ${esc(S.test.path)}" class="max-h-[60vh] max-w-full">`;
    media = `<div class="checker flex justify-center rounded-md p-4">${media}</div>`;
  } else if (r.text) {
    media = `<pre class="max-h-96 overflow-auto rounded-md bg-stone-50 p-3 font-mono text-[13px] dark:bg-stone-950/40">${esc(r.text)}</pre>`;
  }
  const hdrs = Object.entries(r.headers || {}).sort().map(([k, v]) => `<tr class="border-t border-stone-200 dark:border-stone-800"><th scope="row" class="py-1 pr-4 text-left align-top font-mono text-xs font-normal whitespace-nowrap ${muted}">${esc(k)}</th><td class="py-1 font-mono text-xs break-all">${esc(v)}</td></tr>`).join("");
  return `<div class="${card} p-4">
    ${r.status ? `<div class="mb-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-sm">
      <span class="rounded px-1.5 py-0.5 font-mono text-xs font-medium ${ok ? "bg-emerald-100 text-emerald-900 dark:bg-emerald-950 dark:text-emerald-200" : "bg-red-100 text-red-900 dark:bg-red-950 dark:text-red-200"}">${r.status} ${ok ? "OK" : "Error"}</span>
      <span class="font-mono text-xs">${esc(r.type || "")}</span><span class="text-xs ${muted} tabular-nums">${fmtBytes(r.bytes)} · ${r.ms} ms</span></div>` : ""}
    ${media}
    <dl class="mt-3 divide-y divide-stone-200 dark:divide-stone-800">${line("Path", r.path)}${line("URL", r.url)}${line("Cache tag", r.cache_tag)}</dl>
    ${hdrs ? `<details class="mt-3"><summary class="cursor-pointer py-1 text-sm ${muted}">Response headers</summary><table class="mt-2 w-full">${hdrs}</table></details>` : ""}
  </div>`;
}

function checksOut() {
  const c = S.checks;
  if (!c) return "";
  if (c.loading) return `<p class="text-sm ${muted}">Opening sources…</p>`;
  if (c.error) return `<p role="alert" class="text-sm text-red-700 dark:text-red-400">${esc(c.error)}</p>`;
  return `<div class="${card} divide-y divide-stone-200 dark:divide-stone-800">${c.results.map((r) => `
    <div class="flex flex-wrap items-baseline gap-x-4 gap-y-1 px-4 py-3 text-sm">
      <span class="font-mono text-xs font-medium ${r.ok ? "text-emerald-700 dark:text-emerald-400" : "text-red-700 dark:text-red-400"}">${r.ok ? "OK" : "Failed"}</span>
      <span class="font-medium">${esc(r.site)}</span><span class="font-mono text-xs ${muted}">${esc(r.source)}</span>
      <span class="ml-auto text-xs ${muted} tabular-nums">${r.ms} ms</span>
      ${r.error ? `<p class="w-full font-mono text-xs text-red-700 dark:text-red-400">${esc(r.error)}</p>` : ""}</div>`).join("")}</div>`;
}

async function runTest(endpoint) {
  const t = S.test;
  if (!t.path.trim()) { S.previewError = "Enter a source path, e.g. photos/example.jpg."; renderTestOut(); $("#t-path")?.focus(); return; }
  S.previewError = ""; S.preview = { loading: true }; renderTestOut();
  try {
    const body = { yaml: S.yaml, site: t.site, spec: testSpec(), encrypt: t.encrypt, info: t.info, expires: t.expires.trim(), accept: t.accept };
    S.preview = await api("POST", endpoint, body);
  } catch (e) {
    S.preview = null; S.previewError = e.message;
  }
  renderTestOut();
}

function renderTestOut() { const el = $("#test-out"); if (el) el.innerHTML = previewOut(); }

function uniqueName(base) {
  const names = new Set(sites().map((s) => s?.name));
  if (!names.has(base)) return base;
  for (let i = 2; ; i++) if (!names.has(`${base}-${i}`)) return `${base}-${i}`;
}

async function addSite() {
  const name = uniqueName("new-site");
  const idx = sites().length;
  await draft([{ op: "append", path: ["sites"], value: { name, hosts: [`${name}.example.com`], source: { type: "local", root: `/storage/${name}` } } }]);
  go({ name: "site", index: idx, tab: "General" });
  $(`#${fieldId(["sites", idx, "name"])}`)?.select();
}

async function dupSite() {
  const s = structuredClone(sites()[S.view.index]);
  s.name = uniqueName(`${s.name}-copy`);
  s.hosts = (s.hosts || []).map((h) => `copy.${String(h).replace(/^\*\./, "")}`);
  const idx = sites().length;
  await draft([{ op: "append", path: ["sites"], value: s }]);
  go({ name: "site", index: idx, tab: "General" });
  $(`#${fieldId(["sites", idx, "name"])}`)?.focus();
}

function parseValue(type, raw) {
  const v = raw.trim();
  if (v === "") return undefined;
  switch (type) {
    case "int": { const n = Number(v); return Number.isInteger(n) ? n : v; }
    case "float": { const n = Number(v); return Number.isFinite(n) ? n : v; }
    case "duration": case "bytes": return /^\d+$/.test(v) ? Number(v) : v;
    case "list": return v.split(",").map((x) => x.trim()).filter(Boolean);
  }
  return raw;
}

function gatherMap(path) {
  const key = JSON.stringify(path);
  const out = {};
  const ks = [...document.querySelectorAll("[data-mapk]")].filter((e) => e.dataset.mapk === key);
  const vs = [...document.querySelectorAll("[data-mapv]")].filter((e) => e.dataset.mapv === key);
  ks.forEach((k, i) => {
    const name = k.value.trim();
    if (!name) return;
    const v = vs[i].value;
    out[name] = /^-?\d+(\.\d+)?$/.test(v.trim()) ? Number(v) : v;
  });
  return out;
}

document.addEventListener("change", (e) => {
  const el = e.target;
  if (el.id === "mnav") { go(JSON.parse(el.value)); return; }
  if (el.id === "opt-overrides") { S.filter.overrides = el.checked; render(); return; }
  if (el.dataset.field) {
    const path = JSON.parse(el.dataset.field);
    const v = parseValue(el.dataset.type, el.value);
    v === undefined ? unset(path) : set(path, v);
    return;
  }
  if (el.dataset.list) {
    const key = el.dataset.list;
    const vals = [...document.querySelectorAll("[data-list]")].filter((x) => x.dataset.list === key && x.checked).map((x) => x.value);
    set(JSON.parse(key), vals);
    return;
  }
  if (el.dataset.mapk || el.dataset.mapv) {
    const path = JSON.parse(el.dataset.mapk || el.dataset.mapv);
    const m = gatherMap(path);
    Object.keys(m).length ? set(path, m) : unset(path);
    return;
  }
  if (el.dataset.test) {
    const k = el.dataset.test;
    S.test[k] = el.type === "checkbox" ? el.checked : el.value;
    if (k === "site") { S.preview = null; render(); }
  }
});

let filterTimer;
document.addEventListener("input", (e) => {
  const el = e.target;
  if (el.dataset.test && el.type !== "checkbox") S.test[el.dataset.test] = el.value;
  if (el.id === "opt-filter") {
    S.filter.q = el.value;
    clearTimeout(filterTimer);
    filterTimer = setTimeout(render, 150);
  }
});

document.addEventListener("submit", (e) => {
  if (e.target.id === "test-form") { e.preventDefault(); runTest("/api/preview"); }
});

document.addEventListener("click", async (e) => {
  const link = e.target.closest("a[href^='#']");
  if (link && !link.dataset.act) {
    e.preventDefault();
    const h = link.getAttribute("href");
    history.pushState(null, "", h === "#" ? location.pathname : h);
    S.view = viewFromHash(); S.confirmDelete = false;
    render("#main");
    window.scrollTo(0, 0);
    return;
  }
  const el = e.target.closest("[data-act]");
  if (!el) return;
  if (el.tagName === "A") e.preventDefault();
  const act = el.dataset.act;
  const path = el.dataset.path ? JSON.parse(el.dataset.path) : null;
  switch (act) {
    case "go": go(JSON.parse(el.dataset.view)); window.scrollTo(0, 0); break;
    case "tab": go({ ...S.view, tab: el.dataset.tab }); break;
    case "save": openReview(); break;
    case "save-confirm": save(); break;
    case "discard": discard(); break;
    case "undo-discard":
      if (S.undo !== null) { S.yaml = S.undo; S.undo = null; S.toast = null; renderToast(); draft([]); }
      break;
    case "reload-disk": S.toast = null; renderToast(); await load(); break;
    case "toast-close": S.toast = null; renderToast(); break;
    case "unset": draft([{ op: "unset", path }]).then(() => restoreFocus({ id: fieldId(path) })); break;
    case "radio": {
      const v = el.dataset.value;
      if (v === "") unset(path);
      else set(path, el.dataset.kind === "bool" ? v === "true" : v);
      break;
    }
    case "map-add": {
      const m = gatherMap(path);
      let k = "name", i = 1;
      while (k in m) k = `name${++i}`;
      m[k] = "";
      const n = Object.keys(m).length - 1;
      set(path, m).then(() => restoreFocus({ id: `${fieldId(path)}-k${n}` }));
      break;
    }
    case "map-del": {
      const m = gatherMap(path);
      delete m[el.dataset.key];
      (Object.keys(m).length ? set(path, m) : unset(path)).then(() => restoreFocus({ id: `${fieldId(path)}-add` }));
      break;
    }
    case "key-add": draft([{ op: "append", path, value: { key: "", salt: "" } }]); break;
    case "key-gen": {
      const k = await api("GET", "/api/genkey");
      S.generated = { path, key: k.key, salt: k.salt, keyVar: envName("KEY"), saltVar: envName("SALT") };
      render(`#${fieldId(path)}-use-env`);
      $(`#${fieldId(path)}-use-env`)?.focus();
      break;
    }
    case "key-env": case "key-plain": {
      const g = S.generated;
      S.generated = null;
      const value = act === "key-env" ? { key: `\${${g.keyVar}}`, salt: `\${${g.saltVar}}` } : { key: g.key, salt: g.salt };
      draft([{ op: "append", path, value }]);
      if (act === "key-env") toast("ok", `Added. Set ${g.keyVar} and ${g.saltVar} in the environment before saving, or validation fails.`);
      break;
    }
    case "key-dismiss": S.generated = null; render(); break;
    case "key-del": draft([{ op: "remove", path }]).then(() => restoreFocus({ id: `${fieldId(path.slice(0, -1))}-add` })); break;
    case "add-site": addSite(); break;
    case "dup-site": dupSite(); break;
    case "ask-del": S.confirmDelete = true; render(); $("#del-confirm")?.focus(); break;
    case "cancel-del": S.confirmDelete = false; render(); $("[data-act=ask-del]")?.focus(); break;
    case "del-site": {
      const i = S.view.index;
      const name = sites()[i]?.name;
      go({ name: "overview" });
      draft([{ op: "remove", path: ["sites", i] }]).then(() => { $("#main")?.focus(); toast("ok", `Deleted ${name} from the draft. Discard to bring it back.`); });
      break;
    }
    case "test-site": S.test.site = sites()[S.view.index]?.name; go({ name: "test" }); break;
    case "yaml-mode": S.yamlDiff = el.dataset.diff === "1"; render(); $(S.yamlDiff ? "#yaml-changes" : "#yaml-edit")?.focus(); break;
    case "goto-line": gotoLine(Number(el.dataset.line)); break;
    case "preset": {
      const seg = `pr:${el.dataset.preset}`;
      S.test.options = S.test.options.trim() ? `${S.test.options.replace(/\/+$/, "")}/${seg}` : seg;
      $("#t-options").value = S.test.options; break;
    }
    case "sign": runTest("/api/sign"); break;
    case "check":
      S.checks = { loading: true }; render();
      try { S.checks = { results: await api("POST", "/api/check", { yaml: S.yaml }) }; }
      catch (err) { S.checks = { error: err.message }; }
      render(); break;
    case "copy":
      try { await navigator.clipboard.writeText(el.dataset.copy); el.textContent = "Copied"; setTimeout(() => { el.textContent = "Copy"; }, 1500); }
      catch { toast("error", "Clipboard unavailable; select the text instead."); }
      break;
  }
});

document.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
    e.preventDefault();
    document.activeElement?.blur?.();
    setTimeout(openReview, 0);
    return;
  }
  const el = e.target;
  const role = el.getAttribute?.("role");
  if ((role !== "tab" && role !== "radio") || !["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(e.key)) return;
  const group = [...el.parentElement.querySelectorAll(`[role="${role}"]`)];
  const i = group.indexOf(el);
  const next = e.key === "Home" ? 0 : e.key === "End" ? group.length - 1
    : (i + (e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 1) + group.length) % group.length;
  e.preventDefault();
  group[next].focus();
  group[next].click();
});

window.addEventListener("beforeunload", (e) => { if (S.yaml !== S.saved) e.preventDefault(); });

load().catch((e) => { $("#app").innerHTML = `<p role="alert" class="p-6 text-sm text-red-700">${esc(e.message)}</p>`; });
