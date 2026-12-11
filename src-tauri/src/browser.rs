//! Browser panes: a native child webview of the main window, laid over the
//! pane's placeholder in the page. The frontend reports the placeholder's
//! rect (`browser_place`); the webview is created on the first placement and
//! closed with its pane. Pages loaded here are remote origins, so the IPC ACL
//! keeps them away from TermPane's commands. What agents can do with a
//! browser pane lives in `browser_agent.rs`.

use crate::model::{BrowserInfo, PaneId};
use crate::state::AppState;
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Url, Webview, WebviewBuilder, WebviewUrl};

pub(crate) fn label(pane: PaneId) -> String {
    format!("browser-{pane}")
}

pub(crate) fn webview(app: &AppHandle, pane: PaneId) -> Option<Webview> {
    app.get_webview(&label(pane))
}

/// What the user typed in the address bar → a URL. A bare host gets
/// `http://` when it is local, `https://` otherwise.
pub fn parse_url(raw: &str) -> Result<Url, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(Url::parse("about:blank").expect("static url"));
    }
    let full = if s.contains("://") || s.starts_with("about:") {
        s.to_string()
    } else if ["localhost", "127.", "0.0.0.0", "[::1]"].iter().any(|p| s.starts_with(p)) {
        format!("http://{s}")
    } else {
        format!("https://{s}")
    };
    let url = Url::parse(&full).map_err(|e| format!("invalid url: {e}"))?;
    match url.scheme() {
        "http" | "https" | "about" => Ok(url),
        other => Err(format!("unsupported scheme: {other}")),
    }
}

pub(crate) fn record(app: &AppHandle, pane: PaneId, update: impl FnOnce(&mut BrowserInfo)) {
    let state = app.state::<AppState>();
    if let Some(tid) = state.update_browser(pane, update) {
        if let Some(snap) = state.terminal_snapshot(tid) {
            let _ = app.emit("terminal:updated", snap);
        }
    }
}

pub(crate) fn create(app: &AppHandle, pane: PaneId, x: f64, y: f64, w: f64, h: f64) -> Result<Webview, String> {
    let state = app.state::<AppState>();
    let info = state.browser_of(pane).ok_or_else(|| format!("pane {pane} is not a browser"))?;
    if info.suspended {
        return Err("the tab is suspended".into());
    }
    let url = parse_url(&info.url)?;
    let window = app.get_window("main").ok_or("window 'main' not found")?;
    let nav_app = app.clone();
    let title_app = app.clone();
    let popup_app = app.clone();
    let builder = WebviewBuilder::new(label(pane), WebviewUrl::External(url))
        .on_page_load(move |_wv, payload| {
            if payload.event() == PageLoadEvent::Finished {
                let url = payload.url().to_string();
                record(&nav_app, pane, |b| b.url = url);
            }
        })
        .on_document_title_changed(move |_wv, title| {
            let title = Some(title).filter(|t| !t.trim().is_empty());
            record(&title_app, pane, |b| b.title = title);
        })
        // No popup windows: a `target=_blank` link opens in the same pane.
        .on_new_window(move |url, _features| {
            if let Some(wv) = webview(&popup_app, pane) {
                let _ = wv.navigate(url);
            }
            NewWindowResponse::Deny
        });
    let wv = window
        .add_child(builder, LogicalPosition::new(x, y), LogicalSize::new(w, h))
        .map_err(|e| e.to_string())?;
    // Only our own debug hook, and only while debugging: this also keeps
    // Tauri's IPC scripts out of the pages.
    crate::browser_agent::apply_debug_script(&wv, info.debug)?;
    Ok(wv)
}

/// Puts a browser pane's webview over `rect` (logical px, relative to the
/// window's content), creating it if needed; `None` hides it.
pub fn place(app: &AppHandle, pane: PaneId, rect: Option<(f64, f64, f64, f64)>) -> Result<(), String> {
    let existing = webview(app, pane);
    let Some((x, y, w, h)) = rect else {
        if let Some(wv) = existing {
            wv.hide().map_err(|e| e.to_string())?;
        }
        return Ok(());
    };
    let (w, h) = (w.max(1.0), h.max(1.0));
    let wv = match existing {
        Some(wv) => {
            set_frame(&wv, x, y, w, h)?;
            wv
        }
        None => {
            let wv = create(app, pane, x, y, w, h)?;
            set_frame(&wv, x, y, w, h)?;
            wv
        }
    };
    wv.show().map_err(|e| e.to_string())
}

/// Sets the child's frame in its superview's own coordinates. That superview
/// can span the whole window, title bar included (full-size content view),
/// while the page's (0, 0) sits below the title bar, so page coordinates are
/// shifted by the title bar's height first.
#[cfg(target_os = "macos")]
fn set_frame(wv: &Webview, x: f64, y: f64, w: f64, h: f64) -> Result<(), String> {
    wv.with_webview(move |platform| unsafe {
        use objc2_app_kit::NSView;
        use objc2_foundation::{NSPoint, NSRect, NSSize};
        let view: &NSView = &*platform.inner().cast::<NSView>();
        let Some(parent) = view.superview() else { return };
        let parent_h = parent.frame().size.height;
        let title_inset = view
            .window()
            .map(|win| {
                let layout = win.contentLayoutRect();
                (parent_h - (layout.origin.y + layout.size.height)).max(0.0)
            })
            .unwrap_or(0.0);
        let page_y = y + title_inset;
        let top = if parent.isFlipped() { page_y } else { parent_h - page_y - h };
        view.setFrame(NSRect::new(NSPoint::new(x, top), NSSize::new(w, h)));
        tracing::debug!("browser frame: asked y={y} inset={title_inset} set={:?}", view.frame());
    })
    .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "macos"))]
fn set_frame(wv: &Webview, x: f64, y: f64, w: f64, h: f64) -> Result<(), String> {
    wv.set_position(LogicalPosition::new(x, y)).map_err(|e| e.to_string())?;
    wv.set_size(LogicalSize::new(w, h)).map_err(|e| e.to_string())
}

pub fn navigate(app: &AppHandle, pane: PaneId, raw: &str) -> Result<(), String> {
    let url = parse_url(raw)?;
    let target = url.to_string();
    record(app, pane, |b| b.url = target);
    if let Some(wv) = webview(app, pane) {
        wv.navigate(url).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn go(app: &AppHandle, pane: PaneId, action: &str) -> Result<(), String> {
    let Some(wv) = webview(app, pane) else { return Ok(()) };
    match action {
        "back" => wv.eval("history.back()"),
        "forward" => wv.eval("history.forward()"),
        "reload" => wv.reload(),
        "focus" => wv.set_focus(),
        other => return Err(format!("unknown browser action: {other}")),
    }
    .map_err(|e| e.to_string())
}

pub fn close(app: &AppHandle, pane: PaneId) {
    content_pids().lock().remove(&pane);
    if let Some(wv) = webview(app, pane) {
        let _ = wv.close();
    }
}

type Pids = parking_lot::Mutex<std::collections::HashMap<PaneId, u32>>;

/// The WebContent process of each browser pane, as last seen. WebKit swaps
/// processes on cross-site navigations, so the monitor keeps refreshing it.
fn content_pids() -> &'static Pids {
    static PIDS: std::sync::OnceLock<Pids> = std::sync::OnceLock::new();
    PIDS.get_or_init(Default::default)
}

/// The pane's WebContent pid as of the last refresh, and asks for a fresh
/// one (answered on the main thread, picked up next time).
pub fn content_pid(app: &AppHandle, pane: PaneId) -> Option<u32> {
    let wv = webview(app, pane)?;
    refresh_content_pid(&wv, pane);
    content_pids().lock().get(&pane).copied()
}

#[cfg(target_os = "macos")]
fn refresh_content_pid(wv: &Webview, pane: PaneId) {
    let _ = wv.with_webview(move |platform| unsafe {
        use objc2::runtime::AnyObject;
        let view = platform.inner().cast::<AnyObject>();
        // Private WebKit SPI (no public way to get it); 0 until the page's
        // process has launched.
        let pid: i32 = objc2::msg_send![&*view, _webProcessIdentifier];
        if pid > 0 {
            content_pids().lock().insert(pane, pid as u32);
        }
    });
}

#[cfg(not(target_os = "macos"))]
fn refresh_content_pid(_wv: &Webview, _pane: PaneId) {}

