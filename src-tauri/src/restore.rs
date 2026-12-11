//! Save & restore tabs across real app deaths (reboot, crash, quit).
//!
//! Each instance (every window is its own process) rewrites
//! `sessions/<pid>.json` whenever its tabs change, and holds an exclusive
//! `flock` on `sessions/<pid>.lock` for its whole lifetime. On launch, any
//! session file whose lock can be taken belongs to an instance that is gone, so
//! it is claimed (restored into this window) and deleted. A live second window
//! keeps its lock, so its tabs are never duplicated.
//!
//! Restored tabs come back suspended (no shell yet); opening one starts a shell
//! in each pane's saved directory, typing `claude --resume <session>` into a
//! pane that was running Claude Code.

use crate::model::{SplitDir, TabGroup, TerminalId};
use crate::state::{AppState, LayoutNode, PaneData, Terminal};
use chrono::Utc;
use nix::fcntl::{Flock, FlockArg};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedWorkspace {
    pub terminals: Vec<SavedTerminal>,
    pub active: Option<usize>,
    #[serde(default)]
    pub groups: Vec<SavedGroup>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedGroup {
    pub name: String,
    pub color: String,
    pub collapsed: bool,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedTerminal {
    pub label: String,
    /// Index of the parent in `SavedWorkspace::terminals` (always earlier).
    pub parent: Option<usize>,
    pub marked_unread: bool,
    #[serde(default = "default_true")]
    pub auto_label: bool,
    /// Index into `SavedWorkspace::groups`.
    #[serde(default)]
    pub group: Option<usize>,
    pub layout: SavedLayout,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SavedLayout {
    Leaf {
        cwd: Option<String>,
        claude_session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        browser_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_command: Option<String>,
        #[serde(skip)]
        shell_pid: Option<u32>,
    },
    Split {
        dir: SplitDir,
        ratios: Vec<f32>,
        children: Vec<SavedLayout>,
    },
}

fn sessions_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("TermPane").join("sessions"))
}

static OWN_LOCK: OnceLock<Flock<File>> = OnceLock::new();
static SAVE_PATH: OnceLock<PathBuf> = OnceLock::new();

fn write_snapshot(state: &AppState, path: &std::path::Path) -> Option<String> {
    let json = serde_json::to_string_pretty(&capture(state)).ok()?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &json).and_then(|_| std::fs::rename(&tmp, path)).ok()?;
    Some(json)
}

/// Writes this instance's tabs right away (before a restart, so the last few
/// seconds of changes are not lost).
pub fn save_now(state: &AppState) {
    if let Some(path) = SAVE_PATH.get() {
        let _ = write_snapshot(state, path);
    }
}

/// Waits (bounded) until the instance `pid` has released its session lock,
/// i.e. has exited, so its tabs can be claimed.
pub fn wait_for_instance_exit(pid: u32, timeout: Duration) {
    let Some(dir) = sessions_dir() else { return };
    let path = dir.join(format!("{pid}.lock"));
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        let Ok(f) = File::options().read(true).write(true).open(&path) else { return };
        if Flock::lock(f, FlockArg::LockExclusiveNonblock).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    tracing::warn!("previous instance {pid} still holds its session lock");
}

/// Takes this instance's lock and starts the background saver.
pub fn start_saver(app: AppHandle) {
    let Some(dir) = sessions_dir() else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let pid = std::process::id();
    if let Ok(f) = File::create(dir.join(format!("{pid}.lock"))) {
        if let Ok(lock) = Flock::lock(f, FlockArg::LockExclusiveNonblock) {
            let _ = OWN_LOCK.set(lock);
        }
    }
    let path = dir.join(format!("{pid}.json"));
    let _ = SAVE_PATH.set(path.clone());
    std::thread::Builder::new()
        .name("session-saver".into())
        .spawn(move || {
            let mut last: Option<String> = None;
            loop {
                std::thread::sleep(Duration::from_secs(3));
                let state = app.state::<AppState>();
                let Ok(json) = serde_json::to_string_pretty(&capture(&state)) else { continue };
                if last.as_deref() == Some(json.as_str()) {
                    continue;
                }
                last = write_snapshot(&state, &path);
            }
        })
        .expect("failed to start session saver");
}

fn capture(state: &AppState) -> SavedWorkspace {
    let groups = state.groups();
    let mut ws = state.with_terminals(|terminals, active| {
        let index: HashMap<TerminalId, usize> =
            terminals.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        SavedWorkspace {
            groups: groups
                .iter()
                .map(|g| SavedGroup { name: g.name.clone(), color: g.color.clone(), collapsed: g.collapsed })
                .collect(),
            terminals: terminals
                .iter()
                .map(|t| SavedTerminal {
                    label: t.label.clone(),
                    parent: t.parent_id.and_then(|p| index.get(&p).copied()),
                    marked_unread: t.marked_unread,
                    auto_label: t.auto_label,
                    group: t
                        .group_id
                        .as_deref()
                        .and_then(|gid| groups.iter().position(|g| g.id == gid)),
                    layout: save_layout(&t.layout, t),
                })
                .collect(),
            active: active.and_then(|a| index.get(&a).copied()),
        }
    });
    for t in ws.terminals.iter_mut() {
        fill_cwds(&mut t.layout);
    }
    ws
}

fn save_layout(node: &LayoutNode, t: &Terminal) -> SavedLayout {
    match node {
        LayoutNode::Leaf(id) => {
            let pane = t.panes.get(id);
            let live = pane.and_then(|p| p.claude.as_ref()).filter(|c| c.is_live());
            let suspended = pane.filter(|p| p.pty.is_none());
            SavedLayout::Leaf {
                cwd: live
                    .and_then(|c| c.cwd.clone())
                    .or_else(|| suspended.and_then(|p| p.cwd.clone())),
                claude_session: live
                    .map(|c| c.session_id.clone())
                    .or_else(|| suspended.and_then(|p| p.resume_session.clone())),
                browser_url: pane.and_then(|p| p.browser.as_ref()).map(|b| b.url.clone()),
                last_command: match (suspended, live) {
                    (Some(p), _) => p.last_command.clone(),
                    (None, None) => pane.and_then(|p| p.foreground_command.clone()),
                    (None, Some(_)) => None,
                },
                shell_pid: pane.and_then(|p| p.pty.as_ref()).and_then(|pty| pty.shell_pid),
            }
        }
        LayoutNode::Split { dir, children, ratios } => SavedLayout::Split {
            dir: *dir,
            ratios: ratios.clone(),
            children: children.iter().map(|c| save_layout(c, t)).collect(),
        },
    }
}

fn fill_cwds(node: &mut SavedLayout) {
    match node {
        SavedLayout::Leaf { cwd, shell_pid, .. } => {
            if cwd.is_none() {
                *cwd = shell_pid.and_then(crate::commands::cwd_of_pid);
            }
        }
        SavedLayout::Split { children, .. } => children.iter_mut().for_each(fill_cwds),
    }
}

/// Claims the session files of instances that are no longer running. With
/// `restore` off they are discarded instead.
pub fn claim_orphans(restore: bool) -> Vec<SavedWorkspace> {
    let Some(dir) = sessions_dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let own = std::process::id().to_string();
    let mut out = Vec::new();
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "lock") {
            continue;
        }
        if path.file_stem().is_some_and(|s| s.to_string_lossy() == own) {
            continue;
        }
        let Ok(f) = File::options().read(true).write(true).open(&path) else { continue };
        let Ok(lock) = Flock::lock(f, FlockArg::LockExclusiveNonblock) else { continue };
        let json_path = path.with_extension("json");
        if restore {
            if let Some(ws) = std::fs::read_to_string(&json_path)
                .ok()
                .and_then(|s| serde_json::from_str::<SavedWorkspace>(&s).ok())
            {
                if !ws.terminals.is_empty() {
                    out.push(ws);
                }
            }
        }
        let _ = std::fs::remove_file(&json_path);
        let _ = std::fs::remove_file(&path);
        drop(lock);
    }
    out
}

/// Recreates saved tabs in this instance. Returns how many were restored.
pub fn restore(app: &AppHandle, workspaces: Vec<SavedWorkspace>) -> usize {
    let state = app.state::<AppState>();
    let mut restored = 0;
    let mut first_active: Option<TerminalId> = None;
    for ws in workspaces {
        let group_ids: Vec<String> = ws
            .groups
            .into_iter()
            .map(|g| {
                let id = uuid::Uuid::new_v4().to_string();
                state.add_group(TabGroup { id: id.clone(), name: g.name, color: g.color, collapsed: g.collapsed });
                id
            })
            .collect();
        let mut ids: Vec<Option<TerminalId>> = Vec::with_capacity(ws.terminals.len());
        for (i, saved) in ws.terminals.into_iter().enumerate() {
            let mut panes = HashMap::new();
            let Some(layout) = build_layout(&saved.layout, &mut panes) else {
                ids.push(None);
                continue;
            };
            let active_pane = *layout.leaves().first().expect("layout has a leaf");
            let id = TerminalId::new();
            state.insert(Terminal {
                id,
                label: saved.label,
                created_at: Utc::now(),
                panes,
                layout,
                active_pane,
                parent_id: saved.parent.and_then(|p| ids.get(p).copied().flatten()),
                marked_unread: saved.marked_unread,
                auto_label: saved.auto_label,
                group_id: saved.group.and_then(|g| group_ids.get(g).cloned()),
            });
            if first_active.is_none() && ws.active == Some(i) {
                first_active = Some(id);
            }
            ids.push(Some(id));
            restored += 1;
        }
    }
    if let Some(a) = first_active {
        state.set_active(a);
    }
    restored
}

fn build_layout(
    saved: &SavedLayout,
    panes: &mut HashMap<crate::model::PaneId, PaneData>,
) -> Option<LayoutNode> {
    match saved {
        // Suspended: the shell starts when the tab is first opened.
        SavedLayout::Leaf { browser_url: Some(url), .. } => {
            let pane_id = crate::model::PaneId::new();
            let mut data = PaneData::browser(url.clone());
            if let Some(b) = data.browser.as_mut() {
                b.suspended = true;
            }
            panes.insert(pane_id, data);
            Some(LayoutNode::Leaf(pane_id))
        }
        SavedLayout::Leaf { cwd, claude_session, last_command, .. } => {
            let pane_id = crate::model::PaneId::new();
            let cwd = cwd.clone().filter(|c| std::path::Path::new(c).is_dir());
            let mut data = PaneData::suspended(cwd, claude_session.clone());
            data.last_command = last_command.clone();
            panes.insert(pane_id, data);
            Some(LayoutNode::Leaf(pane_id))
        }
        SavedLayout::Split { dir, ratios, children } => {
            let built: Vec<LayoutNode> =
                children.iter().filter_map(|c| build_layout(c, panes)).collect();
            match built.len() {
                0 => None,
                1 => built.into_iter().next(),
                n => Some(LayoutNode::Split {
                    dir: *dir,
                    ratios: if ratios.len() == n { ratios.clone() } else { vec![1.0 / n as f32; n] },
                    children: built,
                }),
            }
        }
    }
}
