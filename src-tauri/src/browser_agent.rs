//! What agents (control socket → `termpane tool` / MCP) can do with a browser
//! pane. Everything is on demand: reading, scripts, snapshots, clicks and
//! screenshots run once per call. Only debug mode (`set_debug`) leaves
//! something running in the page — console and network capture — and it is
//! off until an agent turns it on.

use crate::browser::{create, go, navigate, record, webview};
use crate::model::PaneId;
use crate::state::AppState;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, Webview};

// Console + network capture, injected at document start while debug mode is
// on (and into the current page when it is turned on). `stop()` undoes it.
const DEBUG_HOOK: &str = r##"(() => {
  if (window.__termpane_debug) return;
  const log = [], net = [];
  let seq = 0;
  const cap = (arr, n) => { if (arr.length > n) arr.splice(0, arr.length - n); };
  const fmt = (a) => {
    if (a instanceof Error) return `${a}\n${a.stack || ""}`.trim();
    if (a && typeof a === "object") { try { return JSON.stringify(a); } catch { return String(a); } }
    return String(a);
  };
  const push = (level, args) => {
    try {
      log.push({ time: new Date().toISOString(), level, text: args.map(fmt).join(" ").slice(0, 4000) });
      cap(log, 500);
    } catch {}
  };
  const orig = {};
  for (const level of ["log", "info", "warn", "error", "debug"]) {
    orig[level] = console[level];
    console[level] = function (...args) { push(level, args); return orig[level].apply(this, args); };
  }
  const onError = (e) => {
    const t = e.target;
    if (t && t !== window && (t.src || t.href)) push("error", [`Failed to load ${t.tagName.toLowerCase()}: ${t.src || t.href}`]);
    else if (t === window || !t) push("error", [e.error || `${e.message} at ${e.filename}:${e.lineno}`]);
  };
  const onReject = (e) => push("error", ["Unhandled rejection:", e.reason]);
  addEventListener("error", onError, true);
  addEventListener("unhandledrejection", onReject);
  const now = () => new Date().toISOString();
  const origFetch = window.fetch;
  window.fetch = function (input, init) {
    const entry = {
      id: ++seq, kind: "fetch",
      method: String(init?.method || input?.method || "GET").toUpperCase(),
      url: String(new URL(input?.url ?? input, location.href)), start: now(),
    };
    const t0 = performance.now();
    net.push(entry); cap(net, 300);
    return origFetch.apply(this, arguments).then(
      (r) => { entry.status = r.status; entry.ok = r.ok; entry.contentType = r.headers.get("content-type"); entry.ms = Math.round(performance.now() - t0); return r; },
      (e) => { entry.error = String(e); entry.ms = Math.round(performance.now() - t0); throw e; },
    );
  };
  const X = XMLHttpRequest.prototype, origOpen = X.open, origSend = X.send;
  X.open = function (method, url) {
    this.__termpane = { kind: "xhr", method: String(method).toUpperCase(), url: String(new URL(url, location.href)) };
    return origOpen.apply(this, arguments);
  };
  X.send = function () {
    const entry = this.__termpane;
    if (entry) {
      entry.id = ++seq; entry.start = now();
      const t0 = performance.now();
      net.push(entry); cap(net, 300);
      this.addEventListener("loadend", () => {
        entry.status = this.status; entry.ok = this.status >= 200 && this.status < 400;
        entry.contentType = this.getResponseHeader("content-type");
        entry.ms = Math.round(performance.now() - t0);
        if (this.status === 0) entry.error = "network error or aborted";
      });
    }
    return origSend.apply(this, arguments);
  };
  window.__termpane_debug = {
    log, net,
    stop() {
      for (const level in orig) console[level] = orig[level];
      removeEventListener("error", onError, true);
      removeEventListener("unhandledrejection", onReject);
      window.fetch = origFetch; X.open = origOpen; X.send = origSend;
      delete window.__termpane_debug;
    },
  };
})();"##;

/// The pane's webview, created hidden if the tab was never shown, so an agent
/// can drive a browser tab the user hasn't opened yet.
fn ensure(app: &AppHandle, pane: PaneId) -> Result<Webview, String> {
    if let Some(wv) = webview(app, pane) {
        return Ok(wv);
    }
    let wv = create(app, pane, 0.0, 0.0, 1280.0, 800.0)?;
    wv.hide().map_err(|e| e.to_string())?;
    Ok(wv)
}

/// Replaces the webview's document-start scripts with the debug hook (or with
/// nothing).
#[cfg(target_os = "macos")]
pub(crate) fn apply_debug_script(wv: &Webview, debug: bool) -> Result<(), String> {
    wv.with_webview(move |platform| unsafe {
        use objc2::{MainThreadMarker, MainThreadOnly};
        use objc2_foundation::NSString;
        use objc2_web_kit::{WKUserScript, WKUserScriptInjectionTime, WKWebView};
        let Some(mtm) = MainThreadMarker::new() else { return };
        let view: &WKWebView = &*platform.inner().cast::<WKWebView>();
        let scripts = view.configuration().userContentController();
        scripts.removeAllUserScripts();
        if debug {
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(DEBUG_HOOK),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
            );
            scripts.addUserScript(&script);
        }
    })
    .map_err(|e| e.to_string())
}

/// Elsewhere the hook only lives as long as the current page.
#[cfg(not(target_os = "macos"))]
pub(crate) fn apply_debug_script(_wv: &Webview, _debug: bool) -> Result<(), String> {
    Ok(())
}

/// Turns console/network capture on or off for a browser pane.
pub fn set_debug(app: &AppHandle, pane: PaneId, enabled: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    state.browser_of(pane).ok_or("not a browser pane")?;
    record(app, pane, |b| b.debug = enabled);
    let wv = ensure(app, pane)?;
    apply_debug_script(&wv, enabled)?;
    let now = if enabled { DEBUG_HOOK } else { "window.__termpane_debug?.stop()" };
    wv.eval(now).map_err(|e| e.to_string())
}

fn debug_on(app: &AppHandle, pane: PaneId) -> bool {
    app.state::<AppState>().browser_of(pane).is_some_and(|b| b.debug)
}

const DEBUG_OFF: &str =
    "debug mode is off for this tab: call browser_debug with enabled=true, then reproduce the problem (or reload the page)";

/// Creates the pane's webview if needed and waits (up to `timeout`) for its
/// page to load.
pub fn warm(app: &AppHandle, pane: PaneId, timeout: Duration) -> Result<(), String> {
    let wv = ensure(app, pane)?;
    wait_loaded(&wv, None, timeout);
    Ok(())
}

/// Until the page has loaded — and, with `token`, until it is a document
/// other than the one marked with it. Scripts sent mid-navigation get no
/// answer, hence the polling.
fn wait_loaded(wv: &Webview, token: Option<u64>, timeout: Duration) {
    let begin = Instant::now();
    let loaded = match token {
        Some(t) => format!("window.__termpane_nav !== {t} && document.readyState === 'complete'"),
        None => "document.readyState === 'complete'".to_string(),
    };
    while begin.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(150));
        if matches!(eval_json(wv, &loaded, Duration::from_millis(1000)), Ok(Value::Bool(true))) {
            return;
        }
    }
}

/// One synchronous `eval_with_callback` round trip: the JSON of `expr`.
fn eval_json(wv: &Webview, expr: &str, timeout: Duration) -> Result<Value, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    wv.eval_with_callback(expr, move |out| {
        let _ = tx.send(out);
    })
    .map_err(|e| e.to_string())?;
    let out = rx.recv_timeout(timeout).map_err(|_| "the page did not answer".to_string())?;
    Ok(serde_json::from_str(&out).unwrap_or(Value::Null))
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Runs a user's `script` in the page: an expression, or a function body when
/// it uses `return`; promises are awaited.
pub fn run_script(app: &AppHandle, pane: PaneId, script: &str, timeout: Duration) -> Result<Value, String> {
    let wv = ensure(app, pane)?;
    let id = next_id();
    let as_expr = format!("return ({script}\n);");
    if !start(&wv, id, &as_expr, false) && !start(&wv, id, script, true) {
        return Err("the script did not run (syntax error?)".into());
    }
    finish(&wv, id, timeout)
}

/// Runs one of our own function bodies (always with `return`).
fn run_body(app: &AppHandle, pane: PaneId, body: &str, timeout: Duration) -> Result<Value, String> {
    let wv = ensure(app, pane)?;
    let id = next_id();
    if !start(&wv, id, body, false) {
        return Err("the page did not run the script (still loading?)".into());
    }
    finish(&wv, id, timeout)
}

/// Starts `body` as an async function in the page; false if it didn't parse.
/// `retry` drops the SyntaxError a failed first form left in the console log.
fn start(wv: &Webview, id: u64, body: &str, retry: bool) -> bool {
    let start = format!(
        r#"(() => {{
  const slots = (window.__termpane_results ||= {{}});
  slots[{id}] = {{ done: false }};
  const log = window.__termpane_debug?.log;
  if ({retry} && log?.length && /^SyntaxError/.test(log[log.length - 1].text)) log.pop();
  (async () => {{
{body}
  }})().then(
    (v) => {{ let value; try {{ value = JSON.parse(JSON.stringify(v ?? null)); }} catch {{ value = String(v); }} slots[{id}] = {{ done: true, ok: true, value }}; }},
    (e) => {{ slots[{id}] = {{ done: true, ok: false, error: e && e.stack ? `${{e}}\n${{e.stack}}` : String(e) }}; }},
  );
  return true;
}})()"#
    );
    matches!(eval_json(wv, &start, Duration::from_millis(1500)), Ok(Value::Bool(true)))
}

fn finish(wv: &Webview, id: u64, timeout: Duration) -> Result<Value, String> {
    let begin = Instant::now();
    let poll = format!(
        "(() => {{ const r = window.__termpane_results; const s = r?.[{id}]; if (s?.done) delete r[{id}]; return s ?? null; }})()"
    );
    loop {
        let slot = eval_json(wv, &poll, timeout)?;
        if slot["done"].as_bool() == Some(true) {
            return if slot["ok"].as_bool() == Some(true) {
                Ok(slot["value"].clone())
            } else {
                Err(slot["error"].as_str().unwrap_or("script failed").to_string())
            };
        }
        if slot.is_null() {
            return Err("the page navigated away before the script finished".into());
        }
        if begin.elapsed() > timeout {
            return Err("the script did not finish in time".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Navigates (or goes back/forward/reloads) and waits for the page to load.
pub fn agent_navigate(
    app: &AppHandle,
    pane: PaneId,
    url: Option<&str>,
    action: Option<&str>,
    timeout: Duration,
) -> Result<Value, String> {
    let wv = ensure(app, pane)?;
    let token = next_id();
    let _ = eval_json(&wv, &format!("(window.__termpane_nav = {token})"), timeout);
    match (url, action) {
        (Some(u), _) => navigate(app, pane, u)?,
        (None, Some(a)) => go(app, pane, a)?,
        (None, None) => return Err("give a url or an action".into()),
    }
    wait_loaded(&wv, Some(token), timeout);
    page_summary(app, pane, 0, timeout)
}

/// URL, title, load state, debug mode and the first `max_text` characters of
/// the page's visible text.
pub fn page_summary(app: &AppHandle, pane: PaneId, max_text: usize, timeout: Duration) -> Result<Value, String> {
    let mut page = run_body(
        app,
        pane,
        &format!(
            "return {{ url: location.href, title: document.title, readyState: document.readyState, \
             text: {max_text} > 0 && document.body ? document.body.innerText.slice(0, {max_text}) : undefined }};"
        ),
        timeout,
    )?;
    page["debug"] = json!(debug_on(app, pane));
    Ok(page)
}

/// The last `limit` console entries (and uncaught errors) of the page.
pub fn console(app: &AppHandle, pane: PaneId, limit: usize, clear: bool, timeout: Duration) -> Result<Value, String> {
    if !debug_on(app, pane) {
        return Err(DEBUG_OFF.into());
    }
    run_body(
        app,
        pane,
        &format!(
            "const d = window.__termpane_debug; if (!d) return []; \
             const out = d.log.slice(-{limit}); if ({clear}) d.log.length = 0; return out;"
        ),
        timeout,
    )
}

/// fetch/XHR calls seen while debugging (status, timing, errors), plus the
/// page's resource loads from the Resource Timing API (always available).
pub fn network(
    app: &AppHandle,
    pane: PaneId,
    limit: usize,
    clear: bool,
    resources: bool,
    timeout: Duration,
) -> Result<Value, String> {
    let debug = debug_on(app, pane);
    let mut out = run_body(
        app,
        pane,
        &format!(
            "const d = window.__termpane_debug; \
             const requests = d ? d.net.slice(-{limit}) : null; if (d && {clear}) d.net.length = 0; \
             const resources = {resources} ? performance.getEntriesByType('resource').slice(-{limit}).map((e) => ({{ \
               type: e.initiatorType, url: e.name, ms: Math.round(e.duration), bytes: e.transferSize, \
               status: e.responseStatus || undefined }})) : undefined; \
             return {{ requests, resources }};"
        ),
        timeout,
    )?;
    if !debug {
        out["requests"] = json!(DEBUG_OFF);
    }
    Ok(out)
}

// Visible, interactive elements (and headings), one per line, each with a
// ref the click/fill/press_key tools take. Refs last until the next snapshot
// or navigation.
const SNAPSHOT: &str = r##"
const max = __MAX__;
const refs = (window.__termpane_refs = new Map());
let next = 1, truncated = false;
const lines = [];
const clean = (t, n = 80) => String(t || "").replace(/\s+/g, " ").trim().slice(0, n);
const shown = (el) => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; };
const nameOf = (el) => clean(
  el.getAttribute("aria-label") || el.labels?.[0]?.innerText || el.getAttribute("alt") ||
  el.getAttribute("title") || (el.tagName === "INPUT" ? "" : el.innerText) || el.getAttribute("placeholder") || "");
const roleOf = (el) => {
  const explicit = el.getAttribute("role");
  if (explicit && explicit !== "presentation" && explicit !== "none") return explicit;
  const t = el.tagName.toLowerCase();
  if (t === "a") return el.hasAttribute("href") ? "link" : null;
  if (t === "button" || t === "summary") return "button";
  if (t === "select") return "combobox";
  if (t === "textarea") return "textbox";
  if (t === "input") {
    const type = (el.type || "text").toLowerCase();
    if (type === "hidden") return null;
    if (["button", "submit", "reset", "image"].includes(type)) return "button";
    if (type === "checkbox" || type === "radio") return type;
    return "textbox";
  }
  if (/^h[1-6]$/.test(t)) return "heading" + t[1];
  if (el.isContentEditable && !el.parentElement?.isContentEditable) return "textbox";
  if (t === "img" && el.alt) return "img";
  if (t === "dialog" && el.open) return "dialog";
  if (el.hasAttribute("onclick") || (el.hasAttribute("tabindex") && el.tabIndex >= 0)) return "clickable";
  return null;
};
const walk = (el, depth) => {
  if (lines.length >= max) { truncated = true; return; }
  if (["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE"].includes(el.tagName)) return;
  const style = getComputedStyle(el);
  if (style.display === "none" || style.visibility === "hidden") return;
  let d = depth;
  const role = el === document.body ? null : roleOf(el);
  if (role && shown(el)) {
    const ref = next++;
    refs.set(ref, new WeakRef(el));
    let line = `${"  ".repeat(Math.min(depth, 12))}[${ref}] ${role}`;
    const name = nameOf(el);
    if (name) line += ` "${name}"`;
    if (el.tagName === "A") line += ` -> ${clean(el.getAttribute("href"), 120)}`;
    if (["INPUT", "TEXTAREA", "SELECT"].includes(el.tagName)) {
      if (el.name) line += ` name=${el.name}`;
      if (el.type === "checkbox" || el.type === "radio") { if (el.checked) line += " checked"; }
      else if (el.value && el.type !== "password") line += ` value="${clean(el.value, 60)}"`;
      if (el.required) line += " required";
    }
    if (el.disabled) line += " disabled";
    if (el === document.activeElement) line += " focused";
    lines.push(line);
    d = depth + 1;
    if (role === "link" || role === "button" || role.startsWith("heading")) return;
  }
  for (const c of el.children) walk(c, d);
  if (el.shadowRoot) for (const c of el.shadowRoot.children) walk(c, d);
};
if (document.body) walk(document.body, 0);
return { url: location.href, title: document.title, elements: lines.join("\n"), truncated };
"##;

pub fn snapshot(app: &AppHandle, pane: PaneId, max: usize, timeout: Duration) -> Result<Value, String> {
    run_body(app, pane, &SNAPSHOT.replace("__MAX__", &max.to_string()), timeout)
}

// The element a click/fill/press_key names: a snapshot ref or a CSS selector.
const TARGET: &str = r##"
const pick = (ref, selector) => {
  if (ref != null) {
    const el = window.__termpane_refs?.get(ref)?.deref();
    if (!el || !el.isConnected) throw new Error(`ref ${ref} is gone: take a new browser_snapshot`);
    return el;
  }
  if (selector) {
    const el = document.querySelector(selector);
    if (!el) throw new Error(`no element matches ${selector}`);
    return el;
  }
  return null;
};
const describe = (el) => `${el.tagName.toLowerCase()}${el.id ? "#" + el.id : ""} "${String(el.innerText || el.value || el.getAttribute("aria-label") || "").replace(/\s+/g, " ").trim().slice(0, 60)}"`;
"##;

/// `ref` / `selector` as JS literals.
fn target_args(target: &Value) -> (String, String) {
    let r = target["ref"].as_u64().map_or("null".to_string(), |r| r.to_string());
    let s = target["selector"].as_str().map_or("null".to_string(), |s| json!(s).to_string());
    (r, s)
}

pub fn click(app: &AppHandle, pane: PaneId, target: &Value, timeout: Duration) -> Result<Value, String> {
    let (r, s) = target_args(target);
    let body = format!(
        r#"{TARGET}
const el = pick({r}, {s});
if (!el) throw new Error("give ref or selector");
el.scrollIntoView({{ block: "center", inline: "center" }});
const rect = el.getBoundingClientRect();
const at = {{ bubbles: true, cancelable: true, composed: true, view: window, button: 0,
  clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2 }};
for (const type of ["pointerover", "pointerenter", "mouseover", "pointerdown", "mousedown"])
  el.dispatchEvent(type.startsWith("pointer") ? new PointerEvent(type, at) : new MouseEvent(type, at));
el.focus?.({{ preventScroll: true }});
for (const type of ["pointerup", "mouseup"])
  el.dispatchEvent(type.startsWith("pointer") ? new PointerEvent(type, at) : new MouseEvent(type, at));
el.click();
return `clicked ${{describe(el)}}`;"#
    );
    run_body(app, pane, &body, timeout)
}

pub fn fill(app: &AppHandle, pane: PaneId, target: &Value, value: &str, submit: bool, timeout: Duration) -> Result<Value, String> {
    let (r, s) = target_args(target);
    let v = json!(value);
    let body = format!(
        r#"{TARGET}
const el = pick({r}, {s});
if (!el) throw new Error("give ref or selector");
const v = {v};
el.scrollIntoView({{ block: "center" }});
el.focus?.();
if (el.tagName === "SELECT") {{
  const opt = [...el.options].find((o) => o.value === v || o.text.trim() === v);
  if (!opt) throw new Error(`no option ${{v}}; options: ${{[...el.options].map((o) => o.text.trim()).join(", ")}}`);
  el.value = opt.value;
}} else if (el.type === "checkbox" || el.type === "radio") {{
  const want = !["false", "0", "off", "no", ""].includes(v.toLowerCase());
  if (el.checked !== want) el.click();
}} else if (el.isContentEditable) {{
  el.textContent = v;
}} else {{
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value").set.call(el, v);
}}
el.dispatchEvent(new Event("input", {{ bubbles: true }}));
el.dispatchEvent(new Event("change", {{ bubbles: true }}));
if ({submit}) {{
  if (el.form) el.form.requestSubmit ? el.form.requestSubmit() : el.form.submit();
  else for (const type of ["keydown", "keypress", "keyup"])
    el.dispatchEvent(new KeyboardEvent(type, {{ key: "Enter", code: "Enter", keyCode: 13, which: 13, bubbles: true, cancelable: true }}));
}}
return `filled ${{describe(el)}}`;"#
    );
    run_body(app, pane, &body, timeout)
}

pub fn press_key(app: &AppHandle, pane: PaneId, target: &Value, key: &str, timeout: Duration) -> Result<Value, String> {
    let (r, s) = target_args(target);
    let k = json!(key);
    let body = format!(
        r#"{TARGET}
const el = pick({r}, {s}) || document.activeElement || document.body;
el.focus?.();
const key = {k};
const code = key.length === 1 ? (/[a-z]/i.test(key) ? "Key" + key.toUpperCase() : /[0-9]/.test(key) ? "Digit" + key : key) : key;
const keyCode = {{ Enter: 13, Escape: 27, Tab: 9, Backspace: 8, ArrowUp: 38, ArrowDown: 40, ArrowLeft: 37, ArrowRight: 39, " ": 32 }}[key] ?? key.toUpperCase().charCodeAt(0);
const init = {{ key, code, keyCode, which: keyCode, bubbles: true, cancelable: true, composed: true }};
const down = el.dispatchEvent(new KeyboardEvent("keydown", init));
if (key.length === 1 || key === "Enter") el.dispatchEvent(new KeyboardEvent("keypress", init));
el.dispatchEvent(new KeyboardEvent("keyup", init));
if (down && key === "Enter" && el.form && el.tagName === "INPUT") el.form.requestSubmit ? el.form.requestSubmit() : el.form.submit();
return `pressed ${{key}} on ${{describe(el)}}`;"#
    );
    run_body(app, pane, &body, timeout)
}

/// Waits (inside the page) until `text` appears / a `selector` matches — or,
/// with `gone`, until it no longer does.
pub fn wait_for(
    app: &AppHandle,
    pane: PaneId,
    text: Option<&str>,
    selector: Option<&str>,
    gone: bool,
    within: Duration,
    timeout: Duration,
) -> Result<Value, String> {
    if text.is_none() && selector.is_none() {
        return Err("give text or selector".into());
    }
    let t = json!(text).to_string();
    let s = json!(selector).to_string();
    let ms = within.as_millis();
    let body = format!(
        r#"const text = {t}, selector = {s}, gone = {gone};
const present = () => (selector ? !!document.querySelector(selector) : true) &&
  (text ? (document.body?.innerText || "").includes(text) : true);
const begin = performance.now();
while (performance.now() - begin < {ms}) {{
  if (present() !== gone) return {{ found: !gone, ms: Math.round(performance.now() - begin) }};
  await new Promise((r) => setTimeout(r, 100));
}}
throw new Error(`timed out after {ms} ms waiting for ${{gone ? "absence of " : ""}}${{selector ?? JSON.stringify(text)}}`);"#
    );
    // A click that submits a form navigates mid-wait: wait for the new page
    // and look again there.
    let begin = Instant::now();
    loop {
        match run_body(app, pane, &body, timeout) {
            Err(e) if begin.elapsed() < within && (e.contains("navigated away") || e.contains("still loading")) => {
                wait_loaded(&ensure(app, pane)?, None, within.saturating_sub(begin.elapsed()));
            }
            other => return other,
        }
    }
}

/// A PNG of what the page shows, saved under the temp dir; returns its path
/// and size.
#[cfg(target_os = "macos")]
pub fn screenshot(app: &AppHandle, pane: PaneId, timeout: Duration) -> Result<Value, String> {
    let wv = ensure(app, pane)?;
    let (tx, rx) = std::sync::mpsc::channel::<Result<(Vec<u8>, f64, f64), String>>();
    wv.with_webview(move |platform| unsafe {
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
        use objc2_foundation::{NSDictionary, NSError};
        use objc2_web_kit::WKWebView;
        let view: &WKWebView = &*platform.inner().cast::<WKWebView>();
        let tx = tx.clone();
        let done = block2::RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            let result = if image.is_null() {
                Err(if error.is_null() {
                    "no image".to_string()
                } else {
                    (*error).localizedDescription().to_string()
                })
            } else {
                let image = &*image;
                let size = image.size();
                image
                    .TIFFRepresentation()
                    .and_then(|tiff| NSBitmapImageRep::imageRepWithData(&tiff))
                    .and_then(|rep| {
                        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
                    })
                    .map(|png| (png.to_vec(), size.width, size.height))
                    .ok_or_else(|| "could not encode the PNG".to_string())
            };
            let _ = tx.send(result);
        });
        view.takeSnapshotWithConfiguration_completionHandler(None, &done);
    })
    .map_err(|e| e.to_string())?;
    let (png, w, h) = rx.recv_timeout(timeout).map_err(|_| "no screenshot in time".to_string())??;
    let dir = std::env::temp_dir().join("termpane-screenshots");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%3f");
    let path = dir.join(format!("{stamp}.png"));
    std::fs::write(&path, &png).map_err(|e| e.to_string())?;
    Ok(json!({ "path": path.to_string_lossy(), "width": w.round(), "height": h.round(), "bytes": png.len() }))
}

#[cfg(not(target_os = "macos"))]
pub fn screenshot(_app: &AppHandle, _pane: PaneId, _timeout: Duration) -> Result<Value, String> {
    Err("screenshots are only available on macOS for now".into())
}
