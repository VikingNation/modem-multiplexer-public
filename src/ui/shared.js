// Shared by all pages: the mux puts this at the top of each page's script.
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// A web address to link to, or "": the catalog may name anything.
const webLink = (u) => (/^https?:\/\//i.test(u || "") ? u : "");

// What went wrong, in words.
const why = (e) => e instanceof TypeError ? "can't reach the multiplexer (is it running?)" : e.message;

// A change: the mux wants the X-Mux header, which another site's page can't send.
async function post(url, body = {}) {
  let r;
  try { r = await fetch(url, { method: "POST", headers: { "X-Mux": "1", "Content-Type": "application/json" }, body: JSON.stringify(body) }); }
  catch { throw new Error("can't reach the multiplexer (is it running?)"); }
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || `the multiplexer answered with an error (HTTP ${r.status})`);
  return j;
}

// Ask before something is interrupted. Answers null (no), or { checked } of the optional box.
function askUser({ title, text, go, check }) {
  const d = document.createElement("dialog");
  d.innerHTML = `<h2>${esc(title)}</h2><p>${esc(text)}</p>${check ? `<label><input type="checkbox" checked><span>${esc(check)}</span></label>` : ""}
    <div class="btns"><button value="" autofocus>Cancel</button><button class="go-danger" value="go">${esc(go)}</button></div>`;
  document.body.append(d);
  return new Promise((done) => {
    d.addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) d.close(b.value); });
    d.addEventListener("close", () => {
      done(d.returnValue === "go" ? { checked: !!d.querySelector("input")?.checked } : null);
      d.remove();
    });
    d.showModal();
  });
}

// The build: version and the git commit it was made from (linked on GitHub when it is a commit
// there, i.e. not "unknown" or with "+changes").
function showBuild(s) {
  const c = s.commit || "unknown", hash = c.replace(/\+changes$/, "");
  const link = c !== "unknown"
    ? `<a href="https://github.com/VikingNation/modem-multiplexer-public/commit/${esc(hash)}" target="_blank" rel="noopener">${esc(hash)}</a>${c.endsWith("+changes") ? " + local changes" : ""}`
    : "unknown";
  $("build").innerHTML = `Version ${esc(s.version)} · commit ${link}${s.commit_date && s.commit_date !== "unknown" ? ` (${esc(s.commit_date)})` : ""}`;
}
async function loadBuild() {
  try { showBuild(await (await fetch("/api/status", { cache: "no-store" })).json()); } catch {}
}

// Colour scheme, in the menu bar: used at once. On the mux's PC it is saved in [web] theme, which
// is also what a device without a choice of its own gets; another device keeps its own in a cookie.
(() => {
  const root = document.documentElement, sel = $("theme"), note = $("theme-note"), remote = "remote" in root.dataset;
  let saved = root.dataset.theme, timer = 0, saving = false;
  const show = (t) => { root.dataset.theme = sel.value = t; };
  show(saved);

  async function save() {
    timer = 0;
    if (saving) return;                         // looked at again when that one is done
    saving = true;
    const theme = sel.value;
    try {
      if (theme !== saved) { await post("/api/config/theme", { theme }); saved = theme; }
    } catch (err) {
      show(saved);
      clearTimeout(timer); timer = 0;
      note.textContent = `Colour scheme not saved: ${err.message}`;
    }
    saving = false;
    if (!timer && sel.value !== saved) save();
  }
  function keep(theme) {
    document.cookie = `mux-theme=${theme}; Path=/; Max-Age=34560000; SameSite=Lax`;
    if (!document.cookie.split("; ").includes(`mux-theme=${theme}`)) {
      note.textContent = "Colour scheme not saved: this browser doesn't allow cookies here, so it lasts only until you leave this page.";
      return;
    }
    // Safari keeps a cookie set by a page for 7 days only; the mux sends it again with each page.
    fetch(location.pathname, { cache: "no-store" }).catch(() => {});
  }
  sel.addEventListener("change", () => {
    show(sel.value);
    note.textContent = "";
    if (remote) return keep(sel.value);
    // A moment's wait: the arrow keys go through the list one by one, and each save makes a backup.
    clearTimeout(timer);
    timer = setTimeout(save, 600);
  });
  window.addEventListener("pagehide", () => {
    if (!timer) return;
    clearTimeout(timer); timer = 0;
    saved = sel.value;
    try { sessionStorage.setItem("theme", saved); } catch {}
    fetch("/api/config/theme", { method: "POST", headers: { "X-Mux": "1", "Content-Type": "application/json" }, body: JSON.stringify({ theme: saved }), keepalive: true }).catch(() => {});
  });
  // Picked just before the last page was left: this page may have been sent before it was saved.
  try {
    const last = sessionStorage.getItem("theme");
    sessionStorage.removeItem("theme");
    if (!remote && last && last !== saved) { show(last); save(); }
  } catch {}
  // Back to a page the browser had kept: the choice may have changed since.
  window.addEventListener("pageshow", async (e) => {
    if (!e.persisted) return;
    try {
      const t = /<html [^>]*data-theme="(\w+)"/.exec(await (await fetch(location.pathname, { cache: "no-store" })).text());
      if (t && !timer && !saving) show(saved = t[1]);
    } catch {}
  });
})();

// Keep room at the end of the page for what is fixed at the bottom of the window, whatever its
// height (it wraps in narrow windows).
(() => {
  const bars = [document.querySelector(".bottom"), document.querySelector(".bottom footer")].filter(Boolean);
  const fit = () => {
    const bar = bars.find((b) => getComputedStyle(b).position === "fixed");
    document.body.style.paddingBottom = bar ? `${bar.offsetHeight + 12}px` : "0";
  };
  const watch = new ResizeObserver(fit);
  for (const b of bars) watch.observe(b);
  window.addEventListener("resize", fit);
  fit();
})();
