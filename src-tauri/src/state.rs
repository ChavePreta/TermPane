use crate::model::{
    BrowserInfo, ClaudeInfo, GitInfo, LayoutSnapshot, PortInfo, PaneId, PaneSnapshot, SplitDir, TabGroup, TerminalId,
    TerminalSnapshot,
};
use crate::pty::SharedPty;
use chrono::{DateTime, Utc};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;

/// Árvore de layout interna — folhas referenciam PaneIds, dados ficam num HashMap separado.
#[derive(Debug, Clone)]
pub enum LayoutNode {
    Leaf(PaneId),
    Split {
        dir: SplitDir,
        children: Vec<LayoutNode>,
        ratios: Vec<f32>,
    },
}

impl LayoutNode {
    pub fn snapshot(&self) -> LayoutSnapshot {
        match self {
            LayoutNode::Leaf(id) => LayoutSnapshot::Leaf { id: id.to_string() },
            LayoutNode::Split { dir, children, ratios } => LayoutSnapshot::Split {
                dir: *dir,
                children: children.iter().map(|c| c.snapshot()).collect(),
                ratios: ratios.clone(),
            },
        }
    }

    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_leaves(&mut out);
        out
    }

    fn collect_leaves(&self, acc: &mut Vec<PaneId>) {
        match self {
            LayoutNode::Leaf(id) => acc.push(*id),
            LayoutNode::Split { children, .. } => {
                for c in children {
                    c.collect_leaves(acc);
                }
            }
        }
    }

    /// Replaces the target Leaf with a Split containing [target, new_pane]. Returns `true` if found.
    pub fn split_at(&mut self, target: PaneId, new_pane: PaneId, dir: SplitDir) -> bool {
        match self {
            LayoutNode::Leaf(id) if *id == target => {
                let new_split = LayoutNode::Split {
                    dir,
                    children: vec![LayoutNode::Leaf(target), LayoutNode::Leaf(new_pane)],
                    ratios: vec![0.5, 0.5],
                };
                *self = new_split;
                true
            }
            LayoutNode::Leaf(_) => false,
            LayoutNode::Split { children, .. } => {
                for c in children.iter_mut() {
                    if c.split_at(target, new_pane, dir) {
                        return true;
                    }
                }
                false
            }
        }
    }

    /// Replaces the target Leaf with a Split containing [target, subtree].
    /// Used by drag-to-merge — `subtree` is the donor terminal's whole layout.
    pub fn split_at_with_subtree(
        &mut self,
        target: PaneId,
        subtree: LayoutNode,
        dir: SplitDir,
    ) -> bool {
        match self {
            LayoutNode::Leaf(id) if *id == target => {
                let target_id = *id;
                *self = LayoutNode::Split {
                    dir,
                    children: vec![LayoutNode::Leaf(target_id), subtree],
                    ratios: vec![0.5, 0.5],
                };
                true
            }
            LayoutNode::Leaf(_) => false,
            LayoutNode::Split { children, .. } => {
                // We need to consume `subtree` in only one branch. Walk imperatively.
                let mut subtree_opt = Some(subtree);
                for c in children.iter_mut() {
                    if c.contains(target) {
                        let s = subtree_opt.take().expect("subtree consumed in one branch only");
                        return c.split_at_with_subtree(target, s, dir);
                    }
                }
                false
            }
        }
    }

    fn contains(&self, target: PaneId) -> bool {
        match self {
            LayoutNode::Leaf(id) => *id == target,
            LayoutNode::Split { children, .. } => children.iter().any(|c| c.contains(target)),
        }
    }

    /// Flips the orientation of the nearest Split ancestor that contains `target`.
    /// Returns `true` on success. No-op (returns `false`) when `target` is the sole
    /// leaf at the root (no enclosing split).
    pub fn flip_parent_of(&mut self, target: PaneId) -> bool {
        match self {
            LayoutNode::Leaf(_) => false,
            LayoutNode::Split { dir, children, .. } => {
                // Try deeper first — we want the closest enclosing split.
                for c in children.iter_mut() {
                    if c.flip_parent_of(target) {
                        return true;
                    }
                }
                if children.iter().any(|c| matches!(c, LayoutNode::Leaf(id) if *id == target)) {
                    *dir = dir.flipped();
                    return true;
                }
                false
            }
        }
    }

    /// Removes the target Leaf. Returns (found, whole_node_should_be_removed).
    /// When a Split is left with a single child, it collapses to that child.
    pub fn remove_leaf(&mut self, target: PaneId) -> RemoveOutcome {
        match self {
            LayoutNode::Leaf(id) if *id == target => RemoveOutcome::RemoveThisNode,
            LayoutNode::Leaf(_) => RemoveOutcome::NotFound,
            LayoutNode::Split { dir: _, children, ratios } => {
                let mut found_idx: Option<usize> = None;
                for (i, c) in children.iter_mut().enumerate() {
                    match c.remove_leaf(target) {
                        RemoveOutcome::NotFound => continue,
                        RemoveOutcome::RemoveThisNode => {
                            found_idx = Some(i);
                            break;
                        }
                        RemoveOutcome::Modified => return RemoveOutcome::Modified,
                    }
                }
                let Some(i) = found_idx else { return RemoveOutcome::NotFound };
                children.remove(i);
                if ratios.len() > i {
                    ratios.remove(i);
                }
                if children.is_empty() {
                    return RemoveOutcome::RemoveThisNode;
                }
                if children.len() == 1 {
                    // Collapse to the only remaining child.
                    let only = children.pop().unwrap();
                    *self = only;
                    return RemoveOutcome::Modified;
                }
                // Renormalize ratios.
                let sum: f32 = ratios.iter().sum();
                if sum > 0.0 {
                    for r in ratios.iter_mut() {
                        *r /= sum;
                    }
                }
                RemoveOutcome::Modified
            }
        }
    }

    /// Sibling of the target Leaf (for focus after close). DFS — first leaf that is not the target.
    pub fn first_other_leaf(&self, exclude: PaneId) -> Option<PaneId> {
        self.leaves().into_iter().find(|p| *p != exclude)
    }

    pub fn set_ratios(&mut self, parent_node_path: &[usize], new_ratios: Vec<f32>) -> bool {
        let mut node = self;
        for &i in parent_node_path {
            match node {
                LayoutNode::Split { children, .. } => {
                    if i >= children.len() {
                        return false;
                    }
                    node = &mut children[i];
                }
                _ => return false,
            }
        }
        match node {
            LayoutNode::Split { ratios, children, .. } if ratios.len() == new_ratios.len()
                && children.len() == new_ratios.len() =>
            {
                *ratios = new_ratios;
                true
            }
            _ => false,
        }
    }
}

pub enum RemoveOutcome {
    NotFound,
    /// The node should be removed by the caller.
    RemoveThisNode,
    /// The node was mutated in place; nothing else to do.
    Modified,
}

pub struct PaneData {
    /// None while the tab is suspended: no shell runs; `cwd` and
    /// `resume_session` say how to bring it back.
    pub pty: Option<SharedPty>,
    /// Claude session to resume when a suspended pane wakes.
    pub resume_session: Option<String>,
    /// The command a suspended pane was running (display only).
    pub last_command: Option<String>,
    pub foreground_command: Option<String>,
    pub exit_code: Option<i32>,
    pub claude: Option<ClaudeInfo>,
    pub git: Option<GitInfo>,
    pub ports: Vec<PortInfo>,
    pub dev_container: Option<String>,
    pub cwd: Option<String>,
    /// A browser pane: never has a PTY, and is not "suspended" for lacking one.
    pub browser: Option<BrowserInfo>,
}

impl PaneData {
    pub fn new(pty: SharedPty) -> Self {
        let mut data = Self::suspended(None, None);
        data.pty = Some(pty);
        data
    }

    pub fn suspended(cwd: Option<String>, resume_session: Option<String>) -> Self {
        Self {
            pty: None,
            resume_session,
            last_command: None,
            foreground_command: None,
            exit_code: None,
            claude: None,
            git: None,
            ports: Vec::new(),
            dev_container: None,
            cwd,
            browser: None,
        }
    }

    pub fn browser(url: String) -> Self {
        let mut data = Self::suspended(None, None);
        data.browser = Some(BrowserInfo { url, title: None, debug: false, suspended: false });
        data
    }
}

pub struct Terminal {
    pub id: TerminalId,
    pub label: String,
    pub created_at: DateTime<Utc>,
    pub panes: HashMap<PaneId, PaneData>,
    pub layout: LayoutNode,
    pub active_pane: PaneId,
    /// Sub-tab nesting. `Inner::terminals` is kept in depth-first order (a
    /// parent is followed by its whole subtree), so the flat list is already
    /// the sidebar's display order.
    pub parent_id: Option<TerminalId>,
    pub marked_unread: bool,
    /// The label was chosen by TermPane (Term#N, a resumed session's title),
    /// not the user, so it may follow the Claude session's title. A rename by
    /// the user turns this off.
    pub auto_label: bool,
    /// Tab group (top-level tabs only; a sub-tab goes with its parent).
    pub group_id: Option<String>,
}

impl Terminal {
    pub fn is_suspended(&self) -> bool {
        self.panes.values().all(|p| match &p.browser {
            Some(b) => b.suspended,
            None => p.pty.is_none(),
        })
    }

    pub fn snapshot(&self) -> TerminalSnapshot {
        TerminalSnapshot {
            id: self.id.to_string(),
            label: self.label.clone(),
            created_at: self.created_at,
            layout: self.layout.snapshot(),
            panes: self
                .panes
                .iter()
                .map(|(id, data)| PaneSnapshot {
                    id: id.to_string(),
                    foreground_command: data.foreground_command.clone(),
                    exit_code: data.exit_code,
                    claude: data.claude.clone(),
                    git: data.git.clone(),
                    ports: data.ports.clone(),
                    dev_container: data.dev_container.clone(),
                    cwd: data.cwd.clone(),
                    resume_session: data.resume_session.clone(),
                    last_command: data.last_command.clone(),
                    browser: data.browser.clone(),
                })
                .collect(),
            active_pane: self.active_pane.to_string(),
            parent_id: self.parent_id.map(|p| p.to_string()),
            marked_unread: self.marked_unread,
            group_id: self.group_id.clone(),
            suspended: self.is_suspended(),
        }
    }
}

#[derive(Default)]
pub struct Inner {
    pub terminals: Vec<Terminal>,
    pub active: Option<TerminalId>,
    pub next_label_index: u32,
    /// Group definitions; members are the terminals whose `group_id` names one.
    pub groups: Vec<TabGroup>,
}

pub struct AppState {
    inner: RwLock<Inner>,
    // Serializes state.json writes so concurrent terminal creation can't lose a
    // label-index increment via interleaved load-modify-save. (Cross-process —
    // a second window — is still last-writer-wins; the atomic rename keeps that
    // from corrupting the file.)
    persist_lock: Mutex<()>,
}

impl AppState {
    pub fn new() -> Self {
        let restored = crate::persist::load();
        Self {
            inner: RwLock::new(Inner {
                terminals: Vec::new(),
                active: None,
                next_label_index: restored.next_label_index,
                groups: Vec::new(),
            }),
            persist_lock: Mutex::new(()),
        }
    }

    pub fn allocate_label(&self, prefix: &str) -> String {
        let idx = {
            let mut g = self.inner.write();
            g.next_label_index += 1;
            g.next_label_index
        };
        self.persist_label_index();
        format!("{}#{}", prefix, idx)
    }

    /// Persists the label counter to state.json. Serialized via `persist_lock`,
    /// and always writes the *live* in-memory index (the monotonic max) rather
    /// than a captured value, so two concurrent opens converge on the same final
    /// value instead of one clobbering the other's increment. Load-modify-save
    /// preserves fields this call site doesn't own (e.g. app_version).
    fn persist_label_index(&self) {
        let _persist = self.persist_lock.lock();
        let current = self.inner.read().next_label_index;
        let mut snapshot = crate::persist::load();
        snapshot.schema_version = 1;
        snapshot.next_label_index = current;
        if let Err(e) = crate::persist::save(&snapshot) {
            tracing::debug!("persist save failed: {e}");
        }
    }

    /// Adds a terminal: at the end for a top-level one, or right after its
    /// parent's subtree for a sub-tab (keeping the depth-first order).
    pub fn insert(&self, mut terminal: Terminal) {
        let mut g = self.inner.write();
        let id = terminal.id;
        if terminal.parent_id.is_some()
            || terminal.group_id.as_ref().is_some_and(|gid| !g.groups.iter().any(|x| &x.id == gid))
        {
            terminal.group_id = None;
        }
        let pos = match terminal.parent_id {
            Some(parent) => match g.terminals.iter().position(|t| t.id == parent) {
                Some(p) => subtree_end(&g.terminals, p),
                None => {
                    terminal.parent_id = None;
                    g.terminals.len()
                }
            },
            None => terminal
                .group_id
                .as_deref()
                .and_then(|gid| group_end(&g.terminals, gid))
                .unwrap_or(g.terminals.len()),
        };
        g.terminals.insert(pos, terminal);
        if g.active.is_none() {
            g.active = Some(id);
        }
    }

    /// Renames a terminal. `by_user` pins the label (it stops following the
    /// Claude session's title). Returns `true` if found.
    pub fn rename_terminal(&self, id: TerminalId, label: String, by_user: bool) -> bool {
        let mut g = self.inner.write();
        if let Some(t) = g.terminals.iter_mut().find(|t| t.id == id) {
            t.label = label;
            if by_user {
                t.auto_label = false;
            }
            return true;
        }
        false
    }

    /// Whether the terminal's label may still be replaced automatically.
    pub fn is_auto_label(&self, id: TerminalId) -> bool {
        self.inner.read().terminals.iter().any(|t| t.id == id && t.auto_label)
    }

    /// Applies the monitor's slow-tick context (git, ports) to a pane.
    /// Returns the owning terminal when anything changed.
    pub fn set_pane_context(
        &self,
        pane_id: PaneId,
        git: Option<GitInfo>,
        ports: Vec<PortInfo>,
        dev_container: Option<String>,
        cwd: Option<String>,
    ) -> Option<TerminalId> {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if let Some(p) = t.panes.get_mut(&pane_id) {
                if p.git == git
                    && p.ports == ports
                    && p.dev_container == dev_container
                    && p.cwd == cwd
                {
                    return None;
                }
                p.git = git;
                p.ports = ports;
                p.dev_container = dev_container;
                p.cwd = cwd;
                return Some(t.id);
            }
        }
        None
    }

    /// Reorders terminals to match the provided order. Returns `true`
    /// if `ids` is exactly a permutation of the current set.
    pub fn reorder(&self, ids: &[TerminalId]) -> bool {
        let mut g = self.inner.write();
        if ids.len() != g.terminals.len() {
            return false;
        }
        // Verifica que cada id existe exatamente uma vez.
        let mut new_order: Vec<Terminal> = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(pos) = g.terminals.iter().position(|t| t.id == *id) {
                new_order.push(g.terminals.remove(pos));
            } else {
                // Some id is not part of the current set — restore and abort.
                g.terminals.extend(new_order);
                return false;
            }
        }
        g.terminals = new_order;
        normalize_tree_order(&mut g.terminals);
        true
    }

    /// Read access to the whole list (depth-first order) and the active id.
    pub fn with_terminals<R>(&self, f: impl FnOnce(&[Terminal], Option<TerminalId>) -> R) -> R {
        let g = self.inner.read();
        f(&g.terminals, g.active)
    }

    /// Direct sub-tabs of a terminal.
    pub fn children_of(&self, id: TerminalId) -> Vec<TerminalId> {
        let g = self.inner.read();
        g.terminals.iter().filter(|t| t.parent_id == Some(id)).map(|t| t.id).collect()
    }

    /// Removes a whole terminal (the caller kills its panes). Its sub-tabs are
    /// promoted to its own parent rather than closed with it.
    pub fn remove_terminal(&self, id: TerminalId) -> Option<Terminal> {
        let mut g = self.inner.write();
        let pos = g.terminals.iter().position(|t| t.id == id)?;
        let term = g.terminals.remove(pos);
        for t in g.terminals.iter_mut() {
            if t.parent_id == Some(id) {
                t.parent_id = term.parent_id;
                t.group_id = term.group_id.clone();
            }
        }
        if g.active == Some(id) {
            g.active = g.terminals.first().map(|t| t.id);
        }
        prune_groups(&mut g);
        Some(term)
    }

    /// Moves a terminal under `parent` (None = top level) and applies the given
    /// display order, then restores the depth-first invariant. Refuses to make a
    /// terminal a descendant of itself.
    pub fn move_terminal(
        &self,
        id: TerminalId,
        parent: Option<TerminalId>,
        group: Option<String>,
        order: &[TerminalId],
    ) -> bool {
        let mut g = self.inner.write();
        let group = group.filter(|gid| parent.is_none() && g.groups.iter().any(|x| &x.id == gid));
        if let Some(p) = parent {
            if p == id || is_descendant(&g.terminals, p, id) {
                return false;
            }
            if !g.terminals.iter().any(|t| t.id == p) {
                return false;
            }
        }
        let Some(t) = g.terminals.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        t.parent_id = parent;
        t.group_id = group;
        if order.len() == g.terminals.len() {
            let mut reordered = Vec::with_capacity(order.len());
            for oid in order {
                if let Some(pos) = g.terminals.iter().position(|t| t.id == *oid) {
                    reordered.push(g.terminals.remove(pos));
                }
            }
            reordered.append(&mut g.terminals);
            g.terminals = reordered;
        }
        normalize_tree_order(&mut g.terminals);
        prune_groups(&mut g);
        true
    }

    // --- Suspend / resume -------------------------------------------------------

    /// The directory a suspended pane comes back in (or a live pane's last
    /// known one).
    pub fn stored_cwd_of(&self, pane_id: PaneId) -> Option<String> {
        let g = self.inner.read();
        g.terminals.iter().find_map(|t| t.panes.get(&pane_id)).and_then(|p| p.cwd.clone())
    }

    /// Takes the PTYs out of a terminal's panes, keeping for each the
    /// directory and Claude session to come back to (`resume` maps pane →
    /// (cwd, session)). Returns the PTYs for the caller to kill.
    pub fn suspend_terminal(
        &self,
        id: TerminalId,
        resume: &HashMap<PaneId, (Option<String>, Option<String>)>,
    ) -> Vec<SharedPty> {
        let mut g = self.inner.write();
        let Some(t) = g.terminals.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        let mut ptys = Vec::new();
        for (pid, p) in t.panes.iter_mut() {
            let Some(pty) = p.pty.take() else { continue };
            ptys.push(pty);
            if let Some((cwd, session)) = resume.get(pid) {
                if cwd.is_some() {
                    p.cwd = cwd.clone();
                }
                p.resume_session = session.clone();
            }
            // A Claude session comes back through `resume_session` instead.
            p.last_command = p.foreground_command.take().filter(|_| p.resume_session.is_none());
            p.exit_code = None;
            p.claude = None;
            p.ports.clear();
        }
        ptys
    }

    /// The panes of a suspended terminal and how to bring each back.
    pub fn resume_plan(&self, id: TerminalId) -> Vec<(PaneId, Option<String>, Option<String>)> {
        let g = self.inner.read();
        let Some(t) = g.terminals.iter().find(|t| t.id == id) else {
            return Vec::new();
        };
        t.panes
            .iter()
            .filter(|(_, p)| p.pty.is_none() && p.browser.is_none())
            .map(|(pid, p)| (*pid, p.cwd.clone(), p.resume_session.clone()))
            .collect()
    }

    /// Gives a suspended pane its new PTY. Returns false (and the caller kills
    /// the PTY) if the pane is gone or already running.
    pub fn attach_pty(&self, pane_id: PaneId, pty: SharedPty) -> bool {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if let Some(p) = t.panes.get_mut(&pane_id) {
                if p.pty.is_some() {
                    return false;
                }
                p.pty = Some(pty);
                p.resume_session = None;
                p.last_command = None;
                return true;
            }
        }
        false
    }

    // --- Tab groups -----------------------------------------------------------

    pub fn groups(&self) -> Vec<TabGroup> {
        self.inner.read().groups.clone()
    }

    /// Starts a group holding `terminal` (made top level first).
    pub fn create_group(&self, terminal: TerminalId, name: String, color: String) -> Option<String> {
        let mut g = self.inner.write();
        let t = g.terminals.iter_mut().find(|t| t.id == terminal)?;
        let id = uuid::Uuid::new_v4().to_string();
        t.parent_id = None;
        t.group_id = Some(id.clone());
        g.groups.push(TabGroup {
            id: id.clone(),
            name,
            color,
            collapsed: false,
        });
        normalize_tree_order(&mut g.terminals);
        prune_groups(&mut g);
        Some(id)
    }

    /// Restores a saved group definition (members are set on their terminals).
    pub fn add_group(&self, group: TabGroup) {
        self.inner.write().groups.push(group);
    }

    pub fn update_group(
        &self,
        id: &str,
        name: Option<String>,
        color: Option<String>,
        collapsed: Option<bool>,
    ) -> bool {
        let mut g = self.inner.write();
        let Some(group) = g.groups.iter_mut().find(|x| x.id == id) else {
            return false;
        };
        if let Some(n) = name {
            group.name = n;
        }
        if let Some(c) = color {
            group.color = c;
        }
        if let Some(c) = collapsed {
            group.collapsed = c;
        }
        true
    }

    /// Puts a tab (with its sub-tabs) at the end of `group`, or with None takes
    /// it out of its group, right after the group's tabs.
    pub fn set_terminal_group(&self, id: TerminalId, group: Option<String>) -> bool {
        let mut g = self.inner.write();
        let Some(pos) = g.terminals.iter().position(|t| t.id == id) else {
            return false;
        };
        let target = match group {
            Some(gid) => {
                if !g.groups.iter().any(|x| x.id == gid) {
                    return false;
                }
                Some(gid)
            }
            None => None,
        };
        let anchor = target.clone().or_else(|| g.terminals[pos].group_id.clone());
        let end = subtree_end(&g.terminals, pos);
        let mut block: Vec<Terminal> = g.terminals.drain(pos..end).collect();
        block[0].parent_id = None;
        block[0].group_id = target;
        let at = anchor
            .as_deref()
            .and_then(|gid| group_end(&g.terminals, gid))
            .unwrap_or(pos.min(g.terminals.len()));
        g.terminals.splice(at..at, block);
        normalize_tree_order(&mut g.terminals);
        prune_groups(&mut g);
        true
    }

    /// Moves a whole group (its tabs with their sub-tabs) to just before the
    /// top-level tab `before` (None = the end).
    pub fn move_group(&self, id: &str, before: Option<TerminalId>) -> bool {
        let mut g = self.inner.write();
        if !g.groups.iter().any(|x| x.id == id) {
            return false;
        }
        let mut block = Vec::new();
        let mut rest = Vec::new();
        let mut in_group = false;
        for t in std::mem::take(&mut g.terminals) {
            if t.parent_id.is_none() {
                in_group = t.group_id.as_deref() == Some(id);
            }
            if in_group {
                block.push(t);
            } else {
                rest.push(t);
            }
        }
        let at = before
            .and_then(|b| rest.iter().position(|t| t.id == b))
            .unwrap_or(rest.len());
        rest.splice(at..at, block);
        g.terminals = rest;
        normalize_tree_order(&mut g.terminals);
        true
    }

    /// Dissolves a group; its tabs stay where they are.
    pub fn ungroup(&self, id: &str) -> bool {
        let mut g = self.inner.write();
        let before = g.groups.len();
        g.groups.retain(|x| x.id != id);
        for t in g.terminals.iter_mut() {
            if t.group_id.as_deref() == Some(id) {
                t.group_id = None;
            }
        }
        g.groups.len() != before
    }

    pub fn terminal_order(&self) -> Vec<String> {
        self.inner.read().terminals.iter().map(|t| t.id.to_string()).collect()
    }

    pub fn set_unread(&self, id: TerminalId, unread: bool) -> bool {
        let mut g = self.inner.write();
        match g.terminals.iter_mut().find(|t| t.id == id) {
            Some(t) => {
                t.marked_unread = unread;
                true
            }
            None => false,
        }
    }

    /// Applies `f` to a pane's Claude record. Returns the owning terminal and the
    /// new record when it actually changed.
    pub fn update_claude(
        &self,
        pane_id: PaneId,
        f: impl FnOnce(&mut Option<ClaudeInfo>),
    ) -> Option<(TerminalId, Option<ClaudeInfo>)> {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if let Some(p) = t.panes.get_mut(&pane_id) {
                let before = p.claude.clone();
                f(&mut p.claude);
                if p.claude == before {
                    return None;
                }
                return Some((t.id, p.claude.clone()));
            }
        }
        None
    }

    pub fn claude_of(&self, pane_id: PaneId) -> Option<ClaudeInfo> {
        let g = self.inner.read();
        g.terminals
            .iter()
            .find_map(|t| t.panes.get(&pane_id))
            .and_then(|p| p.claude.clone())
    }

    /// Every pane's Claude record, for cross-session checks (shared files).
    pub fn all_claude(&self) -> Vec<(PaneId, ClaudeInfo)> {
        let g = self.inner.read();
        let mut out = Vec::new();
        for t in &g.terminals {
            for (pid, p) in &t.panes {
                if let Some(c) = &p.claude {
                    out.push((*pid, c.clone()));
                }
            }
        }
        out
    }

    pub fn active_pane(&self) -> Option<PaneId> {
        let g = self.inner.read();
        let active = g.active?;
        g.terminals.iter().find(|t| t.id == active).map(|t| t.active_pane)
    }

    pub fn terminal_of_pane(&self, pane_id: PaneId) -> Option<TerminalId> {
        let g = self.inner.read();
        g.terminals.iter().find(|t| t.panes.contains_key(&pane_id)).map(|t| t.id)
    }

    pub fn active_pane_of(&self, id: TerminalId) -> Option<PaneId> {
        let g = self.inner.read();
        g.terminals.iter().find(|t| t.id == id).map(|t| t.active_pane)
    }

    /// Resolves a tab reference — a terminal id or (case-insensitively) a label.
    pub fn find_terminal(&self, reference: &str) -> Option<TerminalId> {
        let g = self.inner.read();
        if let Ok(id) = reference.parse::<TerminalId>() {
            if g.terminals.iter().any(|t| t.id == id) {
                return Some(id);
            }
        }
        g.terminals
            .iter()
            .find(|t| t.label.eq_ignore_ascii_case(reference.trim()))
            .map(|t| t.id)
    }

    pub fn snapshots(&self) -> Vec<TerminalSnapshot> {
        self.inner.read().terminals.iter().map(|t| t.snapshot()).collect()
    }

    pub fn terminal_snapshot(&self, id: TerminalId) -> Option<TerminalSnapshot> {
        self.inner
            .read()
            .terminals
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.snapshot())
    }

    /// Marks a tab's browser panes suspended (or not); returns the panes that
    /// changed.
    pub fn set_browsers_suspended(&self, id: TerminalId, suspended: bool) -> Vec<PaneId> {
        let mut g = self.inner.write();
        let Some(t) = g.terminals.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        let mut changed = Vec::new();
        for (pid, p) in t.panes.iter_mut() {
            if let Some(b) = p.browser.as_mut().filter(|b| b.suspended != suspended) {
                b.suspended = suspended;
                b.debug = false;
                changed.push(*pid);
            }
        }
        changed
    }

    /// Browser panes whose webview may be live (their tab isn't suspended).
    pub fn live_browser_panes(&self) -> Vec<(TerminalId, PaneId)> {
        let g = self.inner.read();
        let mut out = Vec::new();
        for t in &g.terminals {
            for (pid, p) in &t.panes {
                if p.browser.as_ref().is_some_and(|b| !b.suspended) {
                    out.push((t.id, *pid));
                }
            }
        }
        out
    }

    pub fn browser_of(&self, pane_id: PaneId) -> Option<BrowserInfo> {
        let g = self.inner.read();
        g.terminals
            .iter()
            .find_map(|t| t.panes.get(&pane_id))
            .and_then(|p| p.browser.clone())
    }

    /// Records where a browser pane is (after a page load or a title change).
    /// Returns the tab when something changed.
    pub fn update_browser(
        &self,
        pane_id: PaneId,
        update: impl FnOnce(&mut BrowserInfo),
    ) -> Option<TerminalId> {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if let Some(info) = t.panes.get_mut(&pane_id).and_then(|p| p.browser.as_mut()) {
                let before = info.clone();
                update(info);
                let mut changed = *info != before;
                // A tab that is only this browser, named by TermPane, shows
                // the page's title.
                if let (true, LayoutNode::Leaf(_), Some(title)) =
                    (t.auto_label, &t.layout, info.title.clone())
                {
                    if t.label != title {
                        t.label = title;
                        changed = true;
                    }
                }
                return changed.then_some(t.id);
            }
        }
        None
    }

    pub fn pty_of(&self, pane_id: PaneId) -> Option<SharedPty> {
        let g = self.inner.read();
        for t in &g.terminals {
            if let Some(p) = t.panes.get(&pane_id) {
                return p.pty.clone();
            }
        }
        None
    }

    /// Applies a split: creates a new pane (pty) on the right terminal and updates the layout.
    pub fn split(
        &self,
        pane_id: PaneId,
        new_pane_id: PaneId,
        new_pane: PaneData,
        dir: SplitDir,
    ) -> Option<TerminalId> {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if t.panes.contains_key(&pane_id) {
                if t.layout.split_at(pane_id, new_pane_id, dir) {
                    t.panes.insert(new_pane_id, new_pane);
                    t.active_pane = new_pane_id;
                    return Some(t.id);
                }
                return None;
            }
        }
        None
    }

    /// Removes a pane. If it was the last pane in the terminal, returns
    /// `CloseResult::TerminalEmpty` so the caller can delete the terminal.
    pub fn close_pane(&self, pane_id: PaneId) -> CloseResult {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if !t.panes.contains_key(&pane_id) {
                continue;
            }
            let next_active = t.layout.first_other_leaf(pane_id);
            let outcome = t.layout.remove_leaf(pane_id);
            let pane_data = t.panes.remove(&pane_id);

            match outcome {
                RemoveOutcome::RemoveThisNode | RemoveOutcome::NotFound
                    if t.panes.is_empty() =>
                {
                    return CloseResult::TerminalEmpty {
                        terminal_id: t.id,
                        removed_pane: pane_data,
                    };
                }
                _ => {
                    if t.active_pane == pane_id {
                        if let Some(np) = next_active {
                            t.active_pane = np;
                        }
                    }
                    return CloseResult::PaneRemoved {
                        terminal_id: t.id,
                        removed_pane: pane_data,
                    };
                }
            }
        }
        CloseResult::NotFound
    }

    pub fn focus_pane(&self, pane_id: PaneId) -> Option<TerminalId> {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if t.panes.contains_key(&pane_id) {
                t.active_pane = pane_id;
                return Some(t.id);
            }
        }
        None
    }

    pub fn set_layout_ratios(
        &self,
        terminal_id: TerminalId,
        path: Vec<usize>,
        ratios: Vec<f32>,
    ) -> bool {
        let mut g = self.inner.write();
        if let Some(t) = g.terminals.iter_mut().find(|t| t.id == terminal_id) {
            return t.layout.set_ratios(&path, ratios);
        }
        false
    }

    /// "<terminal label>: <command>" for every pane currently running a
    /// foreground process. Empty when only idle shells are open.
    pub fn running_foreground_commands(&self) -> Vec<String> {
        let g = self.inner.read();
        let mut out = Vec::new();
        for t in &g.terminals {
            for p in t.panes.values() {
                if let Some(cmd) = &p.foreground_command {
                    out.push(format!("{}: {}", t.label, cmd));
                }
            }
        }
        out
    }

    /// Shell PID of an arbitrary pane.
    pub fn shell_pid_of(&self, pane_id: PaneId) -> Option<u32> {
        let g = self.inner.read();
        for t in &g.terminals {
            if let Some(p) = t.panes.get(&pane_id) {
                return p.pty.as_ref().and_then(|pty| pty.shell_pid);
            }
        }
        None
    }

    pub fn all_pane_ids(&self) -> Vec<(TerminalId, PaneId, Option<u32>, Option<i32>)> {
        let g = self.inner.read();
        let mut out = Vec::new();
        for t in &g.terminals {
            for (pid, p) in &t.panes {
                if let Some(pty) = &p.pty {
                    out.push((t.id, *pid, pty.shell_pid, pty.foreground_pgid()));
                }
            }
        }
        out
    }

    pub fn active(&self) -> Option<TerminalId> {
        self.inner.read().active
    }

    pub fn set_active(&self, id: TerminalId) -> bool {
        let mut g = self.inner.write();
        if g.terminals.iter().any(|t| t.id == id) {
            g.active = Some(id);
            true
        } else {
            false
        }
    }

    /// Updates a pane's foreground_command. Returns `true` if it changed.
    pub fn set_foreground(&self, pane_id: PaneId, cmd: Option<String>) -> bool {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if let Some(p) = t.panes.get_mut(&pane_id) {
                if p.foreground_command != cmd {
                    p.foreground_command = cmd;
                    return true;
                }
                return false;
            }
        }
        false
    }
}

pub enum CloseResult {
    NotFound,
    /// Pane removed; terminal is still alive.
    PaneRemoved {
        terminal_id: TerminalId,
        removed_pane: Option<PaneData>,
    },
    /// Removed pane was the last one; the caller should close the terminal.
    TerminalEmpty {
        terminal_id: TerminalId,
        removed_pane: Option<PaneData>,
    },
}

pub struct ExtractResult {
    pub source_terminal_id: TerminalId,
}

pub struct MergeResult {
    pub target_terminal_id: TerminalId,
    pub removed_source_id: TerminalId,
}

impl AppState {
    /// Returns the PTY handles of every live pane in the given terminal, in
    /// layout (leaf) order. Used by broadcast input.
    pub fn ptys_of_terminal(&self, terminal_id: TerminalId) -> Vec<SharedPty> {
        let g = self.inner.read();
        let Some(t) = g.terminals.iter().find(|t| t.id == terminal_id) else {
            return Vec::new();
        };
        t.layout
            .leaves()
            .into_iter()
            .filter_map(|pid| t.panes.get(&pid).and_then(|p| p.pty.clone()))
            .collect()
    }

    /// Merges the source terminal into the target terminal as a sibling of
    /// `target_pane_id`. The source's layout subtree is inserted next to the
    /// target leaf inside a new Split with the given direction; all source
    /// PaneData entries move into the target's `panes` map; the source
    /// terminal is removed from the list. PTYs keep running.
    pub fn merge_terminal_into_pane(
        &self,
        source_terminal_id: TerminalId,
        target_pane_id: PaneId,
        dir: SplitDir,
    ) -> Option<MergeResult> {
        let mut g = self.inner.write();
        let target_pos = g
            .terminals
            .iter()
            .position(|t| t.panes.contains_key(&target_pane_id))?;
        let target_terminal_id = g.terminals[target_pos].id;
        // Refuse no-op (drop on a pane that belongs to the source itself).
        if target_terminal_id == source_terminal_id {
            return None;
        }
        // Take the source terminal out of the vec first.
        let source_pos = g.terminals.iter().position(|t| t.id == source_terminal_id)?;
        let source = g.terminals.remove(source_pos);
        // `target_pos` may have shifted if the source was earlier in the vec.
        let target_pos = g
            .terminals
            .iter()
            .position(|t| t.id == target_terminal_id)?;

        // Insert the source's subtree at the target leaf. The pane was just
        // confirmed to live in the target — this assertion is for the type
        // checker, not a runtime invariant we expect to fail.
        let _ok = g.terminals[target_pos]
            .layout
            .split_at_with_subtree(target_pane_id, source.layout, dir);
        debug_assert!(_ok);

        // Move panes over (PaneIds are UUIDs — collisions are not possible).
        for (pid, data) in source.panes {
            g.terminals[target_pos].panes.insert(pid, data);
        }

        for t in g.terminals.iter_mut() {
            if t.parent_id == Some(source_terminal_id) {
                t.parent_id = source.parent_id;
                t.group_id = source.group_id.clone();
            }
        }
        normalize_tree_order(&mut g.terminals);
        prune_groups(&mut g);

        if g.active == Some(source_terminal_id) {
            g.active = Some(target_terminal_id);
        }

        Some(MergeResult {
            target_terminal_id,
            removed_source_id: source_terminal_id,
        })
    }

    /// Flips the orientation of the split that directly contains `pane_id`.
    /// No-op if the pane is the sole leaf in its terminal.
    pub fn flip_parent_split(&self, pane_id: PaneId) -> Option<TerminalId> {
        let mut g = self.inner.write();
        for t in g.terminals.iter_mut() {
            if t.panes.contains_key(&pane_id) {
                return t.layout.flip_parent_of(pane_id).then_some(t.id);
            }
        }
        None
    }

    /// Moves a pane out of its current terminal into a brand-new terminal that
    /// will live next to the source in the list. Returns `None` if the pane is
    /// not found or is the sole pane in its terminal (in which case extraction
    /// is a no-op).
    pub fn extract_pane(
        &self,
        pane_id: PaneId,
        new_terminal_id: TerminalId,
        label: String,
    ) -> Option<ExtractResult> {
        let mut g = self.inner.write();
        let source_pos = g
            .terminals
            .iter()
            .position(|t| t.panes.contains_key(&pane_id))?;

        // Refuse to extract if it's the only pane — would be a no-op rename.
        if g.terminals[source_pos].panes.len() < 2 {
            return None;
        }

        let source_terminal_id = g.terminals[source_pos].id;
        let next_active = g.terminals[source_pos]
            .layout
            .first_other_leaf(pane_id);

        // Remove the leaf from the source's layout and move the PaneData out.
        let _ = g.terminals[source_pos].layout.remove_leaf(pane_id);
        let pane_data = g.terminals[source_pos].panes.remove(&pane_id)?;

        if g.terminals[source_pos].active_pane == pane_id {
            if let Some(np) = next_active {
                g.terminals[source_pos].active_pane = np;
            }
        }

        let mut new_panes = HashMap::with_capacity(1);
        new_panes.insert(pane_id, pane_data);
        let new_terminal = Terminal {
            id: new_terminal_id,
            label,
            created_at: Utc::now(),
            panes: new_panes,
            layout: LayoutNode::Leaf(pane_id),
            active_pane: pane_id,
            parent_id: g.terminals[source_pos].parent_id,
            marked_unread: false,
            auto_label: true,
            group_id: g.terminals[source_pos].group_id.clone(),
        };

        // A sibling of the source: right after the source's whole subtree.
        let insert_at = subtree_end(&g.terminals, source_pos);
        g.terminals.insert(insert_at, new_terminal);

        Some(ExtractResult { source_terminal_id })
    }
}

/// Index just past the subtree rooted at `pos` (the terminal plus every
/// descendant), relying on the depth-first order of the list.
fn subtree_end(terminals: &[Terminal], pos: usize) -> usize {
    let root = terminals[pos].id;
    let mut end = pos + 1;
    while end < terminals.len() && is_descendant(terminals, terminals[end].id, root) {
        end += 1;
    }
    end
}

/// Index just past the last tab (and its subtree) of `group`.
fn group_end(terminals: &[Terminal], group: &str) -> Option<usize> {
    let last = terminals
        .iter()
        .rposition(|t| t.parent_id.is_none() && t.group_id.as_deref() == Some(group))?;
    Some(subtree_end(terminals, last))
}

/// Drops group definitions no tab belongs to any more.
fn prune_groups(g: &mut Inner) {
    let used: std::collections::HashSet<String> =
        g.terminals.iter().filter_map(|t| t.group_id.clone()).collect();
    g.groups.retain(|x| used.contains(&x.id));
}

/// Whether `id` sits somewhere below `ancestor`.
fn is_descendant(terminals: &[Terminal], id: TerminalId, ancestor: TerminalId) -> bool {
    let mut cur = terminals.iter().find(|t| t.id == id).and_then(|t| t.parent_id);
    let mut hops = 0;
    while let Some(p) = cur {
        if p == ancestor {
            return true;
        }
        hops += 1;
        if hops > terminals.len() {
            return false;
        }
        cur = terminals.iter().find(|t| t.id == p).and_then(|t| t.parent_id);
    }
    false
}

/// Rewrites the list into depth-first order: top-level terminals in their
/// current relative order, each followed by its children (recursively, also in
/// relative order). Dangling parent ids are cleared.
fn normalize_tree_order(terminals: &mut Vec<Terminal>) {
    let ids: std::collections::HashSet<TerminalId> = terminals.iter().map(|t| t.id).collect();
    for t in terminals.iter_mut() {
        if t.parent_id.is_some_and(|p| !ids.contains(&p) || p == t.id) {
            t.parent_id = None;
        }
    }
    let mut pool: Vec<Option<Terminal>> = std::mem::take(terminals).into_iter().map(Some).collect();
    fn visit(pool: &mut [Option<Terminal>], parent: Option<TerminalId>, out: &mut Vec<Terminal>) {
        for i in 0..pool.len() {
            let matches = pool[i].as_ref().is_some_and(|t| t.parent_id == parent);
            if matches {
                let t = pool[i].take().unwrap();
                let id = t.id;
                out.push(t);
                visit(pool, Some(id), out);
            }
        }
    }
    let mut out = Vec::with_capacity(pool.len());
    visit(&mut pool, None, &mut out);
    // Anything left over sits in a parent cycle; surface it at the top level.
    for slot in pool.iter_mut() {
        if let Some(mut t) = slot.take() {
            t.parent_id = None;
            out.push(t);
        }
    }
    // A group's tabs stay together: each top-level block joins the first block
    // of its group, in their relative order.
    let mut blocks: Vec<Vec<Terminal>> = Vec::new();
    for mut t in out {
        if t.parent_id.is_some() {
            t.group_id = None;
            match blocks.last_mut() {
                Some(block) => block.push(t),
                None => blocks.push(vec![t]),
            }
        } else {
            blocks.push(vec![t]);
        }
    }
    let mut slots: Vec<Option<Vec<Terminal>>> = blocks.into_iter().map(Some).collect();
    let mut result = Vec::with_capacity(slots.len());
    for i in 0..slots.len() {
        let Some(block) = slots[i].take() else { continue };
        let group = block[0].group_id.clone();
        result.extend(block);
        if let Some(gid) = group {
            for slot in slots.iter_mut().skip(i + 1) {
                if slot.as_ref().is_some_and(|b| b[0].group_id.as_deref() == Some(gid.as_str())) {
                    result.extend(slot.take().unwrap());
                }
            }
        }
    }
    *terminals = result;
}
