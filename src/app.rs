//! The application: project sidebar, command rail, terminal tabs and status.

use std::path::{Path, PathBuf};

use cpui::{App, Color, FileDialog, Font, IconName, Place, Rect, Style, Ui, Waker, t};

use crate::detect::{self, AiCli, DetectedCommand};
use crate::i18n;
use crate::project::{CustomAi, Project, SavedCommand, Store, home, valid_ssh_destination};
use crate::ssh_browse::{self, RemoteEntry};
use crate::termview::TermTab;

cpui::actions! {
    /// Commands of the terminal, bound to keys in `main`.
    pub enum Command {
        NewTab = "new-tab",
        CloseTab = "close-tab",
        NextTab = "next-tab",
        PrevTab = "prev-tab",
        ToggleSidebar = "toggle-sidebar",
        RestartTab = "restart-tab",
        ClearTerminal = "clear-terminal",
        SplitRight = "split-right",
        SplitDown = "split-down",
        ClosePane = "close-pane",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SplitDirection {
    Horizontal,
    Vertical,
}

/// A binary tree of terminal panes. Each leaf shows one tab; every tab can also
/// have its own full-window tab, so switching tabs never destroys a split.
#[derive(Clone, Debug)]
enum SplitTree {
    Leaf(u64),
    Pair {
        first: Box<SplitTree>,
        second: Box<SplitTree>,
        direction: SplitDirection,
    },
}

impl SplitTree {
    fn leaves(&self) -> Vec<u64> {
        match self {
            SplitTree::Leaf(id) => vec![*id],
            SplitTree::Pair { first, second, .. } => {
                let mut ids = first.leaves();
                ids.extend(second.leaves());
                ids
            }
        }
    }

    fn contains(&self, id: u64) -> bool {
        match self {
            SplitTree::Leaf(tab) => *tab == id,
            SplitTree::Pair { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    /// Replaces the leaf showing `from` with `to`.
    fn replace(&mut self, from: u64, to: u64) {
        match self {
            SplitTree::Leaf(id) if *id == from => *id = to,
            SplitTree::Leaf(_) => {}
            SplitTree::Pair { first, second, .. } => {
                first.replace(from, to);
                second.replace(from, to);
            }
        }
    }

    /// Removes the leaf showing `id`, collapsing its parent into the sibling.
    /// Returns `false` if `id` was not present.
    fn remove(&mut self, id: u64) -> bool {
        match self {
            SplitTree::Leaf(tab) => *tab == id,
            SplitTree::Pair { first, second, .. } => {
                if first.contains(id) {
                    if matches!(**first, SplitTree::Leaf(_)) {
                        *self = (**second).clone();
                    } else {
                        return first.remove(id);
                    }
                    true
                } else if second.contains(id) {
                    if matches!(**second, SplitTree::Leaf(_)) {
                        *self = (**first).clone();
                    } else {
                        return second.remove(id);
                    }
                    true
                } else {
                    false
                }
            }
        }
    }
}

/// A split view of one tab, with its own per-split state.
#[derive(Clone, Debug)]
struct SplitView {
    tree: SplitTree,
    /// Width or height of the first pane on the root split, in logical px.
    root_size: f32,
    /// Next tab to place in a newly created pane.
    next_tab: u64,
}

#[derive(Default, Clone)]
struct Draft {
    name: String,
    command: String,
    cwd: String,
}

#[derive(Clone, Copy)]
enum EditTarget {
    New,
    Saved { project: usize, index: usize },
}

pub struct TermApp {
    store: Store,
    active_project: Option<String>,
    detected: Vec<DetectedCommand>,
    detected_for: Option<PathBuf>,
    tabs: Vec<TermTab>,
    active_tab: Option<u64>,
    next_tab_id: u64,
    sidebar_open: bool,
    sidebar_width: f32,
    /// The project row under the pointer in the previous frame, so its +
    /// button can replace the badge while hovered.
    project_hover: Option<usize>,
    draft: Draft,
    editing: Option<EditTarget>,
    removing_project: Option<usize>,
    renaming_tab: Option<u64>,
    rename_draft: String,
    pick_project: bool,
    toast: Option<String>,
    booted: bool,
    ai_clis: Vec<AiCli>,
    ai_scan: Option<std::sync::mpsc::Receiver<Vec<AiCli>>>,
    ai_scan_enabled: bool,
    ai_args_editing: Option<String>,
    ai_args_draft: String,
    /// Name and binary being typed in the "add AI CLI" dialog.
    ai_add_draft: (String, String),
    /// Whether the "add AI CLI" dialog is open.
    ai_add_open: bool,
    /// Errors in those fields, shown under them.
    ai_add_error: Option<String>,
    /// Receiver for the background SSH directory listing.
    ssh_browse_rx: Option<std::sync::mpsc::Receiver<Result<Vec<RemoteEntry>, String>>>,
    /// Destination typed in the "new SSH project" dialog.
    ssh_draft: String,
    ssh_draft_error: Option<String>,
    ssh_add_open: bool,
    /// One-shot focus request for the destination field after a validation error.
    ssh_add_refocus: bool,
    /// Remote directory browser state, while connecting to an SSH project.
    ssh_browse: Option<SshBrowse>,
    /// Independent split layouts, one per tab.
    splits: std::collections::BTreeMap<u64, SplitView>,
    /// Currently focused pane in the active tab's split layout.
    focused_pane: Option<u64>,
    /// Set when a pane's terminal canvas takes a pointer press, for focus tracking.
    pane_clicked: Option<u64>,
}

struct SshBrowse {
    dest: String,
    dir: String,
    input: String,
    entries: Vec<RemoteEntry>,
    error: Option<String>,
    loading: bool,
}

impl TermApp {
    pub fn new() -> TermApp {
        Self::from_store(Store::load())
    }

    /// Builds the app on a given project list, without reading or writing the
    /// one on disk until something changes.
    fn from_store(store: Store) -> TermApp {
        let active_project = store
            .last_project
            .clone()
            .filter(|p| store.find(p).is_some());
        TermApp {
            store,
            active_project,
            detected: Vec::new(),
            detected_for: None,
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 1,
            sidebar_open: true,
            sidebar_width: 310.0,
            project_hover: None,
            draft: Draft::default(),
            editing: None,
            removing_project: None,
            renaming_tab: None,
            rename_draft: String::new(),
            pick_project: false,
            toast: None,
            booted: false,
            ai_clis: detect::ai_cli_catalog(&[]),
            ai_scan: None,
            ai_scan_enabled: true,
            ai_args_editing: None,
            ai_args_draft: String::new(),
            ai_add_draft: (String::new(), String::new()),
            ai_add_open: false,
            ai_add_error: None,
            ssh_browse_rx: None,
            ssh_draft: String::new(),
            ssh_draft_error: None,
            ssh_add_open: false,
            ssh_add_refocus: false,
            ssh_browse: None,
            splits: std::collections::BTreeMap::new(),
            focused_pane: None,
            pane_clicked: None,
        }
    }

    fn boot(&mut self, ui: &mut Ui<'_>) {
        // A language picked in the menu wins over the system's, and applies before
        // the first frame lays any text out.
        if let Some(tag) = self.store.language.as_deref() {
            ui.set_language(tag);
        }
        if self.active_project.is_none()
            && let Some(first) = self.store.projects.first()
        {
            self.active_project = Some(first.key());
        }
        self.detected_for = None;
        self.refresh_detected();
        let cwd = self
            .project_dir()
            .or_else(|| std::env::current_dir().ok())
            .filter(|p| p.is_dir())
            .unwrap_or_else(home);
        let title = self.tab_title(&cwd);
        self.open_tab(ui, title, cwd, None, None);
        if self.ai_scan_enabled {
            self.start_ai_scan(ui.waker());
        }
    }

    fn start_ai_scan(&mut self, waker: Waker) {
        let custom: Vec<(String, String)> = self
            .store
            .ai_custom
            .iter()
            .map(|ai| (ai.name.clone(), ai.bin.clone()))
            .collect();
        let (sender, receiver) = std::sync::mpsc::channel();
        let scanned = custom.clone();
        std::thread::spawn(move || {
            let result = detect::scan_ai_clis(&scanned);
            let _ = sender.send(result);
            waker.wake();
        });
        self.ai_clis = detect::ai_cli_catalog(&custom);
        self.ai_scan = Some(receiver);
    }

    fn poll_ai_scan(&mut self) {
        let Some(receiver) = &self.ai_scan else {
            return;
        };
        if let Ok(result) = receiver.try_recv() {
            self.ai_clis = result;
            self.ai_scan = None;
        }
    }

    fn active_project_index(&self) -> Option<usize> {
        self.active_project
            .as_deref()
            .and_then(|key| self.store.find(key))
    }

    fn active_ssh_dest(&self) -> Option<String> {
        self.active_project_index()
            .and_then(|index| self.store.projects[index].ssh.clone())
    }

    fn project_dir(&self) -> Option<PathBuf> {
        if let Some(index) = self.active_project_index() {
            return Some(self.store.projects[index].dir());
        }
        self.active_tab
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .map(|tab| tab.cwd.clone())
    }

    fn refresh_detected(&mut self) {
        let dir = self.project_dir().map(|dir| detect::project_root(&dir));
        if dir == self.detected_for {
            return;
        }
        self.detected = match &dir {
            Some(dir) => detect::detect(dir),
            None => Vec::new(),
        };
        self.detected_for = dir;
    }

    fn save_store(&mut self) {
        if let Err(error) = self.store.save() {
            self.toast = Some(error);
        }
    }

    /// Switches the interface language, framework text included, and remembers the
    /// choice for the next start.
    fn set_language(&mut self, ui: &mut Ui<'_>, tag: &str) {
        if ui.set_language(tag) {
            self.store.language = Some(tag.to_string());
            self.save_store();
        }
    }

    fn set_active_project(&mut self, path: Option<String>) {
        if self.active_project == path {
            return;
        }
        self.active_project = path;
        self.store.last_project = self.active_project.clone();
        self.save_store();
        self.detected_for = None;
        self.editing = None;
    }

    /// Makes `id` the active tab and follows it: the project selection and
    /// the commands panel switch to whatever that terminal runs in.
    fn select_tab(&mut self, id: Option<u64>) {
        self.active_tab = id;
        self.focused_pane = None;
        self.sync_project_to_active_tab();
    }

    /// Selects the project of the active terminal, or none when it runs
    /// outside every project: the commands panel then describes its own
    /// directory, which is what the terminal on screen is about.
    fn sync_project_to_active_tab(&mut self) {
        let Some(cwd) = self
            .active_tab
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .map(|tab| tab.cwd.clone())
        else {
            return;
        };
        let ssh = self
            .active_tab
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .and_then(|tab| tab.ssh.clone());
        let key = match ssh {
            Some(ssh) => self.store.find_ssh(&ssh, &cwd.to_string_lossy()).map(|_| {
                Project::new_ssh(String::new(), ssh, cwd.to_string_lossy().into_owned()).key()
            }),
            None => self
                .store
                .project_for_dir(&cwd)
                .map(|index| self.store.projects[index].key()),
        };
        self.set_active_project(key);
    }

    fn add_project(&mut self, ui: &mut Ui<'_>, path: PathBuf) {
        let path_string = path.to_string_lossy().to_string();
        if self.store.find(&path_string).is_none() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| path_string.clone());
            self.store
                .projects
                .push(Project::new(name.clone(), path_string.clone()));
            self.toast = Some(t!("toast-project-added", name = &name).to_string());
        }
        self.set_active_project(Some(path_string));
        self.open_shell_in(ui, path, None);
    }

    fn add_ssh_project(&mut self, ui: &mut Ui<'_>, dest: &str) {
        let dest = dest.trim().to_string();
        let error = if dest.is_empty() {
            Some(t!("ssh-error-empty").to_string())
        } else if !valid_ssh_destination(&dest) {
            Some(t!("ssh-error-invalid", dest = &dest).to_string())
        } else {
            let key = Project::new_ssh(String::new(), dest.clone(), String::new()).key();
            if self.store.find(&key).is_some() {
                Some(t!("ssh-error-duplicate", dest = &dest).to_string())
            } else {
                None
            }
        };
        if let Some(error) = error {
            self.ssh_draft_error = Some(error);
            self.ssh_add_refocus = true;
            return;
        }
        let key = Project::new_ssh(String::new(), dest.clone(), String::new()).key();
        self.store
            .projects
            .push(Project::new_ssh(dest.clone(), dest.clone(), String::new()));
        self.toast = Some(t!("toast-ssh-project-added", dest = &dest).to_string());
        self.ssh_add_open = false;
        self.ssh_draft.clear();
        self.ssh_draft_error = None;
        ui.close_dialog("ssh-add");
        self.save_store();
        self.set_active_project(Some(key));
        // Saved without a directory: the user picks it on first connect.
        self.start_ssh_browse(dest, "/".to_string());
    }

    fn start_ssh_browse(&mut self, dest: String, dir: String) {
        let (sender, receiver) = std::sync::mpsc::channel();
        let helper_dest = dest.clone();
        let helper_dir = dir.clone();
        std::thread::spawn(move || {
            let _ = sender.send(ssh_browse::list_dir(&helper_dest, &helper_dir));
        });
        self.ssh_browse = Some(SshBrowse {
            dest,
            dir,
            input: String::new(),
            entries: Vec::new(),
            error: None,
            loading: true,
        });
        self.ssh_browse_rx = Some(receiver);
    }

    fn poll_ssh_browse(&mut self, waker: Waker) {
        let Some(receiver) = &self.ssh_browse_rx else {
            return;
        };
        match receiver.try_recv() {
            Ok(result) => {
                self.ssh_browse_rx = None;
                if let Some(browse) = &mut self.ssh_browse {
                    browse.loading = false;
                    match result {
                        Ok(entries) => {
                            browse.entries = entries;
                            browse.error = None;
                        }
                        Err(error) => {
                            browse.error = Some(error);
                            browse.entries.clear();
                        }
                    }
                }
                waker.wake();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.ssh_browse_rx = None;
                if let Some(browse) = &mut self.ssh_browse {
                    browse.loading = false;
                }
            }
        }
    }

    fn open_shell_in(&mut self, ui: &mut Ui<'_>, cwd: PathBuf, ssh: Option<String>) {
        let title = self.tab_title(&cwd);
        self.open_tab(ui, title, cwd, None, ssh);
    }

    /// Connects to a saved SSH project: opens the remote directory browser,
    /// where the user picks the project directory for this connection.
    fn connect_ssh_project(&mut self, index: usize) {
        let Some(project) = self.store.projects.get(index) else {
            return;
        };
        let Some(ssh) = project.ssh.clone() else {
            return;
        };
        let dir = if project.path.is_empty() {
            "/".to_string()
        } else {
            project.path.clone()
        };
        self.set_active_project(Some(
            Project::new_ssh(String::new(), ssh.clone(), dir.clone()).key(),
        ));
        self.start_ssh_browse(ssh, dir);
    }

    /// Opens a terminal tab in the chosen remote directory and remembers it
    /// as the directory of this SSH project.
    fn finish_ssh_browse(&mut self, ui: &mut Ui<'_>, dir: String) {
        let Some(browse) = self.ssh_browse.take() else {
            return;
        };
        self.ssh_browse_rx = None;
        let dest = browse.dest;
        let path = PathBuf::from(&dir);
        let title = self.tab_title(&path);
        // Update the saved SSH project's directory, or bind it if its directory
        // was empty.
        let bound = self
            .store
            .projects
            .iter()
            .position(|p| p.ssh.as_deref() == Some(dest.as_str()));
        if let Some(index) = bound {
            let project = &mut self.store.projects[index];
            if project.path != dir {
                project.path = dir.clone();
                // Any saved commands were relative to the old remote directory.
                project.commands.clear();
                self.detected_for = None;
                self.save_store();
            }
            self.set_active_project(Some(
                Project::new_ssh(String::new(), dest.clone(), dir.clone()).key(),
            ));
        }
        self.open_tab(ui, title, path, None, Some(dest));
    }

    /// `folder N`: the project folder's name, then a number unique among open tabs.
    fn tab_title(&self, cwd: &Path) -> String {
        let folder = cwd
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| cwd.to_string_lossy().to_string());
        let prefix = format!("{folder} ");
        let mut n = 1;
        while self.tabs.iter().any(|t| t.title == format!("{prefix}{n}")) {
            n += 1;
        }
        format!("{prefix}{n}")
    }

    fn new_shell_tab(&mut self, ui: &mut Ui<'_>) {
        if let Some(index) = self.active_project_index()
            && self.store.projects[index].ssh.is_some()
        {
            self.connect_ssh_project(index);
            return;
        }
        let cwd = self
            .project_dir()
            .or_else(|| std::env::current_dir().ok())
            .filter(|p| p.is_dir())
            .unwrap_or_else(home);
        self.open_shell_in(ui, cwd, None);
    }

    fn open_tab(
        &mut self,
        ui: &mut Ui<'_>,
        title: impl Into<String>,
        cwd: PathBuf,
        command: Option<String>,
        ssh: Option<String>,
    ) {
        if ssh.is_none() && !cwd.is_dir() {
            self.toast =
                Some(t!("toast-dir-missing", path = cwd.display().to_string()).to_string());
            return;
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let waker = ui.waker();
        let mut tab = TermTab::new(id, title, cwd, command, ssh, waker);
        tab.font_size = ui.theme().font_size;
        self.tabs.push(tab);
        // If the active tab is split, a newly opened command or terminal joins
        // that split instead of silently replacing the view behind it.
        if let Some(active) = self.active_tab
            && let Some(view) = self.splits.get_mut(&active)
        {
            let new_tab = view.next_tab;
            view.next_tab += 1;
            let target = view.tree.leaves().last().copied().unwrap_or(active);
            self.replace_pane_tab(active, target, new_tab);
            self.focused_pane = Some(new_tab);
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == new_tab) {
                tab.focus_requested = true;
            }
            return;
        }
        self.select_tab(Some(id));
    }

    fn close_tab(&mut self, id: u64) {
        if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
            self.tabs.remove(index);
            for view in self.splits.values_mut() {
                view.tree.remove(id);
            }
            self.splits.remove(&id);
            if self.active_tab == Some(id) {
                let next = index.min(self.tabs.len().saturating_sub(1));
                let next_id = self.tabs.get(next).map(|t| t.id);
                self.select_tab(next_id);
            }
        }
    }

    fn restart_tab(&mut self, ui: &mut Ui<'_>, id: u64) {
        let waker = ui.waker();
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.restart(waker);
            tab.focus_requested = true;
        }
    }

    fn cycle_tab(&mut self, delta: isize) {
        if self.tabs.is_empty() {
            return;
        }
        let current = self
            .active_tab
            .and_then(|id| self.tabs.iter().position(|t| t.id == id))
            .unwrap_or(0) as isize;
        let len = self.tabs.len() as isize;
        let next = (current + delta).rem_euclid(len) as usize;
        let id = self.tabs[next].id;
        self.select_tab(Some(id));
        self.tabs[next].focus_requested = true;
    }

    fn active_tab_mut(&mut self) -> Option<&mut TermTab> {
        let id = self.active_pane_tab();
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    /// The tab shown in the currently focused pane, or the active tab when unsplit.
    fn active_pane_tab(&self) -> u64 {
        self.focused_pane.or(self.active_tab).unwrap_or(0)
    }

    /// The tab shown in the split layout that owns `tab_id`.
    fn split_source(&self, tab_id: u64) -> Option<u64> {
        self.splits
            .iter()
            .find(|(_, view)| view.tree.contains(tab_id))
            .map(|(&owner, _)| owner)
    }

    /// Replaces the tab shown in one leaf of `owner`'s split layout.
    fn replace_pane_tab(&mut self, owner: u64, from: u64, to: u64) {
        if let Some(view) = self.splits.get_mut(&owner) {
            view.tree.replace(from, to);
        }
    }

    /// Splits the focused pane of the active tab, opening a new shell beside it.
    fn split_pane(&mut self, waker: Waker, direction: SplitDirection) {
        let Some(source) = self
            .tabs
            .iter()
            .find(|t| t.id == self.active_pane_tab())
            .map(|t| (t.cwd.clone(), t.ssh.clone()))
        else {
            return;
        };
        let (cwd, ssh) = source;
        let owner = self.active_pane_tab();
        let split_of = self.split_source(owner).unwrap_or(owner);
        let new_id = self.next_tab_id;
        self.next_tab_id += 1;
        let title = self.tab_title(&cwd);
        let mut new_tab = TermTab::new(new_id, title, cwd, None, ssh, waker);
        new_tab.font_size = self
            .tabs
            .iter()
            .find(|t| t.id == owner)
            .map_or(13.0, |t| t.font_size);
        new_tab.focus_requested = true;
        self.tabs.push(new_tab);

        if let Some(view) = self.splits.get_mut(&split_of) {
            view.tree.replace(owner, new_id);
            view.tree = SplitTree::Pair {
                first: Box::new(view.tree.clone()),
                second: Box::new(SplitTree::Leaf(new_id)),
                direction,
            };
            view.next_tab = self.next_tab_id;
        } else {
            self.splits.insert(
                owner,
                SplitView {
                    tree: SplitTree::Pair {
                        first: Box::new(SplitTree::Leaf(owner)),
                        second: Box::new(SplitTree::Leaf(new_id)),
                        direction,
                    },
                    root_size: 420.0,
                    next_tab: self.next_tab_id,
                },
            );
        }
        self.active_tab = Some(split_of);
        self.focused_pane = Some(new_id);
        self.sync_project_to_active_tab();
    }

    /// Closes the focused pane, or exits the split layout when one pane remains.
    /// Removes one pane and collapses its tree; returns `true` if a split changed.
    fn close_pane(&mut self) -> bool {
        let focused = self.active_pane_tab();
        let Some(owner) = self.split_source(focused) else {
            self.close_tab(focused);
            return false;
        };
        let Some(view) = self.splits.get(&owner).cloned() else {
            return false;
        };
        self.close_tab(focused);
        if view.tree.leaves().len() == 2 {
            // Last pane of the split: collapse to the single surviving tab.
            self.splits.remove(&owner);
            self.focused_pane = None;
            self.active_tab = view.tree.leaves().into_iter().find(|&id| id != focused);
            if let Some(tab) = self.tabs.iter_mut().find(|t| Some(t.id) == self.active_tab) {
                tab.focus_requested = true;
            }
            self.sync_project_to_active_tab();
        } else {
            self.focused_pane = None;
            if let Some(view) = self.splits.get_mut(&owner) {
                view.tree.remove(focused);
            }
        }
        true
    }

    fn run_command(&mut self, ui: &mut Ui<'_>, name: String, command: String, cwd: Option<String>) {
        let dir = cwd
            .filter(|c| !c.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| self.project_dir())
            .unwrap_or_else(home);
        if let Some(existing) = self
            .tabs
            .iter()
            .position(|t| t.title == name && t.cwd == dir)
        {
            let id = self.tabs[existing].id;
            let waker = ui.waker();
            let tab = &mut self.tabs[existing];
            tab.command = Some(command);
            tab.cwd = dir;
            tab.restart(waker);
            tab.focus_requested = true;
            self.select_tab(Some(id));
            return;
        }
        self.open_tab(ui, name, dir, Some(command), None);
    }

    fn start_new_draft(&mut self) {
        self.editing = Some(EditTarget::New);
        self.draft = Draft::default();
    }

    fn start_edit_draft(&mut self, project: usize, index: usize) {
        if let Some(cmd) = self
            .store
            .projects
            .get(project)
            .and_then(|p| p.commands.get(index))
        {
            self.draft = Draft {
                name: cmd.name.clone(),
                command: cmd.command.clone(),
                cwd: cmd.cwd.clone().unwrap_or_default(),
            };
            self.editing = Some(EditTarget::Saved { project, index });
        }
    }

    fn save_draft(&mut self) {
        let name = self.draft.name.trim().to_string();
        let command = self.draft.command.trim().to_string();
        if name.is_empty() || command.is_empty() {
            self.toast = Some(t!("toast-name-command-required").to_string());
            return;
        }
        let cwd = {
            let cwd = self.draft.cwd.trim();
            if cwd.is_empty() {
                None
            } else {
                Some(cwd.to_string())
            }
        };
        let entry = SavedCommand { name, command, cwd };
        match self.editing {
            Some(EditTarget::New) => {
                let index = match self.active_project_index() {
                    Some(index) => index,
                    None => {
                        // No project yet: save into the directory the terminal runs in.
                        let Some(dir) = self.project_dir() else {
                            self.toast = Some(t!("toast-no-project-dir").to_string());
                            return;
                        };
                        let name = dir
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| dir.to_string_lossy().to_string());
                        let path = dir.to_string_lossy().to_string();
                        self.store.projects.push(Project::new(name, path.clone()));
                        self.active_project = Some(path.clone());
                        self.store.last_project = Some(path);
                        self.store.projects.len() - 1
                    }
                };
                self.store.projects[index].commands.push(entry);
            }
            Some(EditTarget::Saved { project, index }) => {
                if let Some(cmd) = self
                    .store
                    .projects
                    .get_mut(project)
                    .and_then(|p| p.commands.get_mut(index))
                {
                    *cmd = entry;
                }
            }
            None => return,
        }
        self.editing = None;
        self.draft = Draft::default();
        self.save_store();
    }

    fn delete_saved(&mut self, project: usize, index: usize) {
        if let Some(cmds) = self
            .store
            .projects
            .get_mut(project)
            .map(|p| &mut p.commands)
            && index < cmds.len()
        {
            cmds.remove(index);
            self.save_store();
        }
    }

    /// Adds the CLI typed in the "add AI CLI" dialog, if its name is new and its
    /// binary is on PATH; the dialog stays open with an error otherwise.
    fn add_ai_cli(&mut self, ui: &mut Ui<'_>) {
        let name = self.ai_add_draft.0.trim().to_string();
        let bin = self.ai_add_draft.1.trim().to_string();
        if name.is_empty() || bin.is_empty() {
            self.ai_add_error = Some(t!("ai-add-error-empty").to_string());
            return;
        }
        if self.ai_clis.iter().any(|cli| cli.bin == bin)
            || self.store.ai_custom.iter().any(|ai| ai.bin == bin)
        {
            self.ai_add_error = Some(t!("ai-add-error-duplicate", bin = &bin).to_string());
            return;
        }
        if !detect::find_ai_cli(&bin) {
            self.ai_add_error = Some(t!("ai-add-error-not-found", bin = &bin).to_string());
            return;
        }
        self.store.ai_custom.push(CustomAi { name, bin });
        self.save_store();
        self.ai_add_open = false;
        self.ai_add_error = None;
        ui.close_dialog("ai-add");
        self.start_ai_scan(ui.waker());
    }

    fn copy_selection(&mut self, ui: &mut Ui<'_>) {
        let text = self
            .active_tab
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .map(|t| t.selection_text.clone())
            .filter(|t| !t.is_empty());
        if let Some(text) = text {
            ui.copy_text(&text);
        }
    }

    fn paste_clipboard(&mut self, ui: &mut Ui<'_>) {
        if let Some(text) = crate::shell_env::clipboard_paste_text(ui)
            && let Some(tab) = self.active_tab_mut()
        {
            tab.write(text.as_bytes());
        }
    }

    fn handle_actions(&mut self, ui: &mut Ui<'_>) {
        if ui.action(Command::NewTab) {
            self.new_shell_tab(ui);
        }
        if ui.action(Command::CloseTab)
            && let Some(id) = self.active_tab
        {
            self.close_tab(id);
        }
        if ui.action(Command::RestartTab)
            && let Some(id) = self.active_tab
        {
            self.restart_tab(ui, id);
        }
        if ui.action(Command::NextTab) {
            self.cycle_tab(1);
        }
        if ui.action(Command::PrevTab) {
            self.cycle_tab(-1);
        }
        if ui.action(Command::ToggleSidebar) {
            self.sidebar_open = !self.sidebar_open;
        }
        if ui.action(Command::ClearTerminal)
            && let Some(tab) = self.active_tab_mut()
        {
            tab.write(b"\x0c");
        }
        let waker = ui.waker();
        if ui.action(Command::SplitRight) {
            self.split_pane(waker.clone(), SplitDirection::Horizontal);
        }
        if ui.action(Command::SplitDown) {
            self.split_pane(waker.clone(), SplitDirection::Vertical);
        }
        if ui.action(Command::ClosePane) {
            self.close_pane();
        }
    }

    fn menus(&mut self, ui: &mut Ui<'_>) {
        ui.menu_bar().children(|ui| {
            ui.menu(t!("menu-file")).children(|ui| {
                ui.menu_item(t!("menu-new-tab")).action(Command::NewTab);
                if ui.menu_item(t!("menu-open-project")).clicked() {
                    self.pick_project = true;
                }
                if ui.menu_item(t!("menu-new-ssh-project")).clicked() {
                    self.ssh_draft.clear();
                    self.ssh_draft_error = None;
                    self.ssh_add_open = true;
                    ui.open_dialog("ssh-add");
                }
                ui.menu_separator();
                if ui.menu_item(t!("menu-quit")).clicked() {
                    ui.quit();
                }
            });
            ui.menu(t!("menu-pane")).children(|ui| {
                ui.menu_item(t!("menu-split-right"))
                    .action(Command::SplitRight);
                ui.menu_item(t!("menu-split-down"))
                    .action(Command::SplitDown);
                ui.menu_separator();
                ui.menu_item(t!("menu-close-pane"))
                    .action(Command::ClosePane);
            });
            ui.menu(t!("menu-terminal")).children(|ui| {
                ui.menu_item(t!("menu-close-tab")).action(Command::CloseTab);
                ui.menu_item(t!("menu-restart-tab"))
                    .action(Command::RestartTab);
                ui.menu_item(t!("menu-clear"))
                    .action(Command::ClearTerminal);
                ui.menu_separator();
                if ui.menu_item(t!("menu-copy")).clicked() {
                    self.copy_selection(ui);
                }
                if ui.menu_item(t!("menu-paste")).clicked() {
                    self.paste_clipboard(ui);
                }
            });
            ui.menu(t!("menu-view")).children(|ui| {
                ui.menu_item(t!("menu-sidebar"))
                    .action(Command::ToggleSidebar);
                ui.menu_separator();
                ui.submenu(t!("menu-language")).children(|ui| {
                    let current = cpui::i18n::language();
                    for tag in cpui::i18n::languages() {
                        let active = current.as_deref() == Some(tag.as_str());
                        if ui.menu_item(i18n::endonym(&tag)).checked(active).clicked() {
                            self.set_language(ui, &tag);
                        }
                    }
                });
            });
        });
    }

    fn collect_file_dialogs(&mut self, ui: &mut Ui<'_>) {
        if std::mem::take(&mut self.pick_project) {
            ui.show_file_dialog(
                "pick-project",
                FileDialog::open_folder().title(t!("dialog-pick-project").to_string()),
            );
        }
        let picked_project = ui
            .file_dialog_result("pick-project")
            .and_then(|paths| paths.first().cloned());
        if let Some(path) = picked_project {
            self.add_project(ui, path);
        }
        let picked_cwd = ui
            .file_dialog_result("pick-command-cwd")
            .and_then(|paths| paths.first().cloned());
        if let Some(path) = picked_cwd {
            self.draft.cwd = path.to_string_lossy().to_string();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .h_fill()
            .bg(theme.background.mix(theme.muted, 0.35))
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .px(10)
                    .pt(10)
                    .pb(4)
                    .gap(4)
                    .items_center()
                    .children(|ui| {
                        ui.text(t!("sidebar-projects"))
                            .text_sm()
                            .muted()
                            .font_bold()
                            .letter_spacing(0.4);
                        ui.spacer();
                        if ui
                            .button("")
                            .ghost()
                            .small()
                            .icon(IconName::FolderPlus)
                            .icon_only()
                            .tooltip(t!("tooltip-add-project"))
                            .clicked()
                        {
                            self.pick_project = true;
                        }
                        if ui
                            .button("")
                            .ghost()
                            .small()
                            .icon(IconName::Globe)
                            .icon_only()
                            .tooltip(t!("tooltip-add-ssh-project"))
                            .clicked()
                        {
                            self.ssh_draft.clear();
                            self.ssh_draft_error = None;
                            self.ssh_add_open = true;
                            ui.open_dialog("ssh-add");
                        }
                    });

                let mut selected = self.active_project.clone();
                let mut remove = None;
                let mut open = None;
                let mut connect = None;
                let mut hovered_now = None;
                ui.scroll().w_fill().max_h(200).children(|ui| {
                    if self.store.projects.is_empty() {
                        ui.text(t!("sidebar-no-projects")).text_sm().muted().mx(10);
                    }
                    for index in 0..self.store.projects.len() {
                        let Some(project) = self.store.projects.get(index) else {
                            continue;
                        };
                        let key = project.key();
                        let name = project.name.clone();
                        let ssh = project.ssh.clone();
                        let path = project.path.clone();
                        let saved = project.commands.len();
                        let mut item = ui
                            .sidebar_item(&mut selected, Some(key.clone()), name)
                            .icon(if ssh.is_some() {
                                IconName::Server
                            } else {
                                IconName::Folder
                            });
                        if saved > 0 && self.project_hover != Some(index) {
                            item = item.badge(saved);
                        }
                        let response = item.response();
                        // One frame behind the pointer, because a row's hover is only known
                        // after it lays out: the + replaces the badge while the row is hovered,
                        // and stays while the pointer is on the + itself.
                        if self.project_hover == Some(index) {
                            let size = theme.control_height_sm;
                            let rect = response.rect();
                            let place = Place::At(
                                rect.x + rect.w - size - 4.0,
                                rect.y + (rect.h - size) / 2.0,
                            );
                            let ((clicked, hovered), _) = ui
                                .overlay_for(&response, place)
                                .children_with_response(|ui| {
                                    let button = ui
                                        .button("")
                                        .ghost()
                                        .small()
                                        .icon(if ssh.is_some() {
                                            IconName::Play
                                        } else {
                                            IconName::Plus
                                        })
                                        .icon_only()
                                        .tooltip(if ssh.is_some() {
                                            t!("action-connect").to_string()
                                        } else {
                                            t!("tooltip-new-tab-here").to_string()
                                        })
                                        .response();
                                    (button.clicked(), button.hovered())
                                });
                            if clicked {
                                if ssh.is_some() {
                                    connect = Some(index);
                                } else {
                                    open = Some(path.clone());
                                }
                            }
                            if hovered {
                                hovered_now = Some(index);
                            }
                        }
                        if response.hovered() {
                            hovered_now = Some(index);
                        }
                        if ssh.is_some() && response.clicked() {
                            connect = Some(index);
                        }
                        ui.context_menu(&response).children(|ui| {
                            if ui.menu_item(t!("menu-open-in-terminal")).clicked() {
                                if ssh.is_some() {
                                    connect = Some(index);
                                } else {
                                    open = Some(path.clone());
                                }
                            }
                            if ui.menu_item(t!("menu-remove-project")).clicked() {
                                remove = Some(index);
                            }
                        });
                        // Flat SSH tag on its own line, under the project name.
                        if let Some(dest) = &ssh {
                            let tag = t!("badge-ssh").to_string();
                            let color = ui.theme().accent;
                            ui.row().px(8).pb(5).gap(6).items_center().children(|ui| {
                                ui.canvas(26.0, 15.0).paint(|p| {
                                    let t = *p.theme();
                                    p.rounded(Rect::new(0.0, 0.0, 26.0, 15.0), 2.0, t.muted);
                                    let font = Font::ui(9.0);
                                    let w = p.measure(font, &tag);
                                    p.text(font, ((26.0 - w) / 2.0, 2.0), &tag, color);
                                });
                                ui.text(dest).mono().text_sm().muted().truncate();
                            });
                        }
                    }
                });
                self.project_hover = hovered_now;
                if selected != self.active_project {
                    self.set_active_project(selected);
                }
                if let Some(path) = open {
                    self.open_shell_in(ui, PathBuf::from(path), None);
                }
                if let Some(index) = connect {
                    self.connect_ssh_project(index);
                }
                if let Some(index) = remove {
                    self.removing_project = Some(index);
                    ui.open_dialog("remove-project");
                }

                ui.separator();
                self.commands_panel(ui);
            });
    }

    fn commands_panel(&mut self, ui: &mut Ui<'_>) {
        ui.row()
            .w_fill()
            .px(10)
            .pt(6)
            .pb(4)
            .gap(4)
            .items_center()
            .children(|ui| {
                ui.text(t!("sidebar-commands"))
                    .text_sm()
                    .muted()
                    .font_bold()
                    .letter_spacing(0.4);
                ui.spacer();
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::Refresh)
                    .icon_only()
                    .tooltip(t!("tooltip-refresh-commands"))
                    .clicked()
                {
                    self.detected_for = None;
                    self.start_ai_scan(ui.waker());
                }
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .icon_only()
                    .tooltip(t!("tooltip-add-command"))
                    .clicked()
                {
                    self.start_new_draft();
                }
            });

        let ssh_dest = self.active_ssh_dest();
        if self.editing.is_some() {
            ui.column().w_fill().px(10).pb(8).gap(6).children(|ui| {
                ui.text_input(&mut self.draft.name)
                    .w_fill()
                    .placeholder(t!("placeholder-command-name"));
                ui.text_input(&mut self.draft.command)
                    .w_fill()
                    .placeholder(t!("placeholder-command-line"))
                    .mono();
                ui.row().w_fill().gap(4).children(|ui| {
                    ui.text_input(&mut self.draft.cwd)
                        .w_fill()
                        .placeholder(t!("placeholder-command-cwd"))
                        .mono();
                    if ssh_dest.is_none()
                        && ui
                            .button("")
                            .ghost()
                            .small()
                            .icon(IconName::FolderOpen)
                            .icon_only()
                            .tooltip(t!("tooltip-pick-dir"))
                            .clicked()
                    {
                        ui.show_file_dialog(
                            "pick-command-cwd",
                            FileDialog::open_folder().title(t!("dialog-command-cwd").to_string()),
                        );
                    }
                });
                ui.row().gap(6).justify_end().children(|ui| {
                    if ui.button(t!("action-cancel")).small().clicked() {
                        self.editing = None;
                    }
                    if ui.button(t!("action-save")).small().primary().clicked() {
                        self.save_draft();
                    }
                });
            });
            ui.separator();
        }

        if let Some(dest) = &ssh_dest {
            ui.column().px(10).pb(6).gap(6).children(|ui| {
                ui.row().w_fill().items_center().gap(4).children(|ui| {
                    ui.icon(IconName::Terminal);
                    ui.text(dest).mono().text_sm().truncate();
                    ui.spacer();
                    let glyph = if self.ssh_browse.is_some() {
                        IconName::Close
                    } else {
                        IconName::Play
                    };
                    if ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(glyph)
                        .icon_only()
                        .tooltip(t!("action-connect"))
                        .clicked()
                    {
                        if self.ssh_browse.is_some() {
                            self.ssh_browse = None;
                            self.ssh_browse_rx = None;
                        } else if let Some(index) = self.active_project_index() {
                            self.connect_ssh_project(index);
                        }
                    }
                });
                ui.text(t!("commands-empty")).text_sm().muted();
            });
            return;
        }

        let saved: Vec<SavedCommand> = self
            .active_project_index()
            .and_then(|index| self.store.projects.get(index))
            .map(|p| p.commands.clone())
            .unwrap_or_default();
        let detected = self.detected.clone();
        let ai_clis = self.ai_clis.clone();
        let scanning = self.ai_scan.is_some();
        let mut run: Option<(String, String, Option<String>)> = None;
        let mut ai_run: Option<String> = None;
        let mut ai_edit: Option<String> = None;
        let mut edit: Option<(usize, usize)> = None;
        let mut delete: Option<(usize, usize)> = None;
        let mut ai_remove: Option<String> = None;
        let mut add_ai = false;

        ui.scroll().fill().pb(8).children(|ui| {
            ui.collapsible(t!("section-project-commands"))
                .default_open(true)
                .children(|ui| {
                    // CPUI pads a collapsible body under its arrow. Pull it back to
                    // the sidebar edge so the run icons align with the project icons.
                    ui.column().w_fill().ml(-24.0).children(|ui| {
                        if saved.is_empty() && detected.is_empty() {
                            ui.text(t!("commands-empty")).text_sm().muted().mx(10);
                        }
                        let project = self.active_project_index().unwrap_or(0);
                        let saved_source = t!("source-saved").to_string();
                        for (index, cmd) in saved.iter().enumerate() {
                            let action =
                                command_row(ui, &cmd.name, &cmd.command, &saved_source, true);
                            match action {
                                Some(RowAction::Run) => {
                                    run = Some((
                                        cmd.name.clone(),
                                        cmd.command.clone(),
                                        cmd.cwd.clone(),
                                    ));
                                }
                                Some(RowAction::Edit) => edit = Some((project, index)),
                                Some(RowAction::Delete) => delete = Some((project, index)),
                                None => {}
                            }
                        }
                        for cmd in &detected {
                            if command_row(ui, &cmd.name, &cmd.command, cmd.source, false).is_some()
                            {
                                run = Some((cmd.name.clone(), cmd.command.clone(), None));
                            }
                        }
                    });
                });
            ui.collapsible("AI CLI").default_open(true).children(|ui| {
                ui.column().w_fill().ml(-24.0).children(|ui| {
                    // Only what is actually installed: a long list of "not installed"
                    // entries is noise, and anything missing can be added by hand.
                    let available: Vec<&AiCli> =
                        ai_clis.iter().filter(|cli| cli.installed).collect();
                    if available.is_empty() {
                        ui.text(if scanning {
                            t!("ai-scanning")
                        } else {
                            t!("ai-none")
                        })
                        .text_sm()
                        .muted()
                        .mx(10);
                    } else {
                        ui.sidebar_label(t!("ai-available", count = available.len()));
                    }
                    for cli in available {
                        let args = self
                            .store
                            .ai_args
                            .get(&cli.bin)
                            .map(String::as_str)
                            .unwrap_or("");
                        match ai_cli_row(ui, cli, args, scanning) {
                            Some(AiAction::Run) => ai_run = Some(cli.bin.clone()),
                            Some(AiAction::Edit) => ai_edit = Some(cli.bin.clone()),
                            Some(AiAction::Remove) => ai_remove = Some(cli.bin.clone()),
                            None => {}
                        }
                    }
                    if ui
                        .button(t!("ai-add-button"))
                        .ghost()
                        .small()
                        .icon(IconName::Plus)
                        .clicked()
                    {
                        add_ai = true;
                    }
                });
            });
        });

        if let Some((project, index)) = edit {
            self.start_edit_draft(project, index);
        }
        if let Some((project, index)) = delete {
            self.delete_saved(project, index);
        }
        if let Some((name, command, cwd)) = run {
            self.run_command(ui, name, command, cwd);
        }
        if let Some(bin) = ai_run {
            let args = self.store.ai_args.get(&bin).cloned().unwrap_or_default();
            // Run the scanned executable by its full path: the shell's PATH may not
            // include it (fnm/nvm), which is exactly when `claude` is not found.
            let exe = self
                .ai_clis
                .iter()
                .find(|cli| cli.bin == bin)
                .and_then(|cli| cli.exe.clone())
                .map(|exe| exe.to_string_lossy().to_string())
                .unwrap_or_else(|| bin.clone());
            let command = if args.trim().is_empty() {
                format!("\"{exe}\"")
            } else {
                format!("\"{exe}\" {args}")
            };
            self.run_command(ui, bin, command, None);
        }
        if let Some(bin) = ai_edit {
            self.ai_args_draft = self.store.ai_args.get(&bin).cloned().unwrap_or_default();
            self.ai_args_editing = Some(bin);
            ui.open_dialog("ai-args");
        }
        if let Some(bin) = ai_remove {
            self.store.ai_custom.retain(|ai| ai.bin != bin);
            self.store.ai_args.remove(&bin);
            self.save_store();
            self.detected_for = None;
            self.start_ai_scan(ui.waker());
        }
        if add_ai {
            self.ai_add_draft = (String::new(), String::new());
            self.ai_add_error = None;
            self.ai_add_open = true;
            ui.open_dialog("ai-add");
        }
    }

    fn tab_bar(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .items_center()
            .gap(4)
            .px(8)
            .py(5)
            .children(|ui| {
                let tabs: Vec<(u64, String, Color, bool)> = self
                    .tabs
                    .iter()
                    .map(|tab| {
                        let dot = if tab.spawn_error.is_some() {
                            theme.danger
                        } else if tab.running() {
                            theme.success
                        } else {
                            theme.muted_foreground
                        };
                        (
                            tab.id,
                            Self::tab_label(tab),
                            dot,
                            self.active_tab == Some(tab.id),
                        )
                    })
                    .collect();
                let mut select = None;
                let mut close = None;
                for (id, label, dot, active) in tabs {
                    let mut style = Style::row()
                        .items_center()
                        .gap(5)
                        .pl(8.0)
                        .pr(2.0)
                        .py(3.0)
                        .border(1, theme.background);
                    if active {
                        style = style.bg(theme.surface).border(1, theme.border);
                    }
                    let (closed, response) = ui
                        .container(style)
                        .hover(|s| s.bg(theme.muted))
                        .children_with_response(|ui| {
                            ui.canvas(6.0, 6.0).paint(|p| {
                                p.rounded(Rect::new(0.0, 0.0, 6.0, 6.0), 3.0, dot);
                            });
                            ui.text(&label).text_sm().truncate();
                            ui.button("")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .clicked()
                        });
                    if closed {
                        close = Some(id);
                    } else if response.clicked() {
                        select = Some(id);
                    }
                }
                if let Some(id) = select {
                    self.select_tab(Some(id));
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.focus_requested = true;
                    }
                }
                if let Some(id) = close {
                    self.close_tab(id);
                }
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .icon_only()
                    .tooltip(t!("tooltip-new-tab-shortcut"))
                    .clicked()
                {
                    self.new_shell_tab(ui);
                }
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::SplitView)
                    .icon_only()
                    .tooltip(t!("tooltip-split-right"))
                    .clicked()
                {
                    self.split_pane(ui.waker(), SplitDirection::Horizontal);
                }
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::PanelBottom)
                    .icon_only()
                    .tooltip(t!("tooltip-split-down"))
                    .clicked()
                {
                    self.split_pane(ui.waker(), SplitDirection::Vertical);
                }
                if self.split_source(self.active_pane_tab()).is_some()
                    && ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .icon_only()
                        .tooltip(t!("tooltip-close-pane"))
                        .clicked()
                {
                    self.close_pane();
                }
                ui.spacer();
                if let Some(id) = self.active_tab {
                    if ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::RotateCcw)
                        .icon_only()
                        .tooltip(t!("tooltip-restart-tab"))
                        .clicked()
                    {
                        self.restart_tab(ui, id);
                    }
                    if ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::Edit)
                        .icon_only()
                        .tooltip(t!("tooltip-rename-tab"))
                        .clicked()
                    {
                        self.rename_draft = self
                            .tabs
                            .iter()
                            .find(|t| t.id == id)
                            .map(|t| t.title.clone())
                            .unwrap_or_default();
                        self.renaming_tab = Some(id);
                        ui.open_dialog("rename-tab");
                    }
                    if ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .icon_only()
                        .tooltip(t!("tooltip-close-tab"))
                        .clicked()
                    {
                        self.close_tab(id);
                    }
                }
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::Menu)
                    .icon_only()
                    .tooltip(if self.sidebar_open {
                        t!("tooltip-hide-sidebar")
                    } else {
                        t!("tooltip-show-sidebar")
                    })
                    .clicked()
                {
                    self.sidebar_open = !self.sidebar_open;
                }
            });
    }

    fn tab_label(tab: &TermTab) -> String {
        if tab.running() {
            return tab.title.clone();
        }
        if tab.spawn_error.is_some() {
            return t!("tab-failed", title = &tab.title).to_string();
        }
        match tab.exit {
            Some(Some(code)) => format!("{} · {code}", tab.title),
            Some(None) => t!("tab-exited", title = &tab.title).to_string(),
            None => tab.title.clone(),
        }
    }

    fn main_area(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().min_w(0).children(|ui| {
            self.tab_bar(ui);
            ui.separator();
            self.pane_clicked = None;
            let mut restart = None;
            let mut close = None;
            let split = self
                .active_tab
                .and_then(|owner| self.splits.get(&owner).cloned());
            if let Some(owner) = self.active_tab
                && let Some(mut view) = split
            {
                self.show_split(
                    ui,
                    owner,
                    &view.tree,
                    &mut view.root_size,
                    &mut restart,
                    &mut close,
                );
                if let Some(current) = self.splits.get_mut(&owner) {
                    current.root_size = view.root_size;
                }
            } else {
                ui.column().fill().children(|ui| match self.active_tab {
                    Some(id) => self.show_tab(ui, id),
                    None => self.empty_state(ui),
                });
            }
            if let Some(id) = restart {
                self.restart_tab(ui, id);
            }
            if let Some(id) = close {
                if self.split_source(id).is_some() {
                    self.close_pane_of(self.active_tab.unwrap_or(id), id);
                } else {
                    self.close_tab(id);
                }
            }
            self.status_bar(ui);
        });
    }

    /// Declares one split tree, wiring the divider and the focused pane.
    fn show_split(
        &mut self,
        ui: &mut Ui<'_>,
        owner: u64,
        tree: &SplitTree,
        root_size: &mut f32,
        restart: &mut Option<u64>,
        close: &mut Option<u64>,
    ) {
        match tree {
            SplitTree::Leaf(id) => {
                let mut clicked = false;
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == *id) {
                    let outcome = tab.show(ui);
                    if outcome.restart {
                        *restart = Some(*id);
                    }
                    if outcome.close {
                        *close = Some(*id);
                    }
                    clicked = outcome.clicked;
                }
                if clicked {
                    self.pane_clicked = Some(*id);
                    self.focus_pane(owner, *id);
                }
            }
            SplitTree::Pair {
                first,
                second,
                direction,
            } => {
                let vertical = *direction == SplitDirection::Vertical;
                let mut size = *root_size;
                let split = ui.resizable(&mut size).min(140).min_rest(140);
                let split = if vertical { split.vertical() } else { split };
                split
                    .first(|ui| self.show_split(ui, owner, first, root_size, restart, close))
                    .second(|ui| self.show_split(ui, owner, second, root_size, restart, close));
                *root_size = size;
            }
        }
    }

    /// Shows one terminal tab and handles its context menu (restart/close).
    fn show_tab(&mut self, ui: &mut Ui<'_>, id: u64) {
        let mut restart = false;
        let mut close = false;
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            let outcome = tab.show(ui);
            restart = outcome.restart;
            close = outcome.close;
        }
        if restart {
            self.restart_tab(ui, id);
        }
        if close {
            self.close_tab(id);
        }
    }

    fn focus_pane(&mut self, owner: u64, id: u64) {
        if self.focused_pane != Some(id) {
            self.focused_pane = Some(id);
            self.active_tab = Some(owner);
            self.sync_project_to_active_tab();
        }
    }

    fn close_pane_of(&mut self, owner: u64, id: u64) {
        if self.active_pane_tab() == id {
            self.close_pane();
        } else {
            self.close_tab(id);
            if let Some(view) = self.splits.get_mut(&owner) {
                view.tree.remove(id);
            }
        }
    }

    fn empty_state(&mut self, ui: &mut Ui<'_>) {
        ui.column()
            .fill()
            .items_center()
            .justify_center()
            .gap(10)
            .children(|ui| {
                ui.icon(IconName::Terminal);
                ui.heading("Terminal");
                ui.text(t!("empty-hint")).muted();
                ui.row().gap(8).children(|ui| {
                    if ui
                        .button(t!("action-new-tab"))
                        .primary()
                        .icon(IconName::Plus)
                        .clicked()
                    {
                        self.new_shell_tab(ui);
                    }
                    if ui
                        .button(t!("action-open-project"))
                        .outline()
                        .icon(IconName::FolderOpen)
                        .clicked()
                    {
                        self.pick_project = true;
                    }
                    if ui
                        .button(t!("menu-new-ssh-project"))
                        .outline()
                        .icon(IconName::Server)
                        .clicked()
                    {
                        self.ssh_draft.clear();
                        self.ssh_draft_error = None;
                        self.ssh_add_open = true;
                        ui.open_dialog("ssh-add");
                    }
                });
            });
    }

    fn status_bar(&mut self, ui: &mut Ui<'_>) {
        let active = self
            .active_tab
            .and_then(|id| self.tabs.iter().find(|t| t.id == id));
        let cwd = active
            .map(|t| t.cwd.to_string_lossy().to_string())
            .or_else(|| self.project_dir().map(|p| p.to_string_lossy().to_string()))
            .unwrap_or_default();
        let size = active.and_then(|t| t.screen_size());
        let running = active.is_some_and(|t| t.running());
        let exit = active.and_then(|t| t.exit);
        let scroll = active.map(|t| t.scroll).unwrap_or(0);
        let read_error = active
            .and_then(|t| t.session.as_ref())
            .and_then(|s| s.read_error());
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .px(10)
            .py(4)
            .gap(12)
            .items_center()
            .bg(theme.background.mix(theme.muted, 0.35))
            .children(|ui| {
                ui.icon(IconName::Folder);
                ui.text(&cwd).text_sm().muted().truncate();
                ui.spacer();
                if let Some((rows, cols)) = size {
                    ui.text(format_args!("{cols}×{rows}")).text_sm().muted();
                }
                if scroll > 0 {
                    ui.text(format_args!("↑{scroll}")).text_sm().muted();
                }
                let (dot, label) = if running {
                    (theme.success, t!("status-running").to_string())
                } else if let Some(code) = exit {
                    (
                        theme.muted_foreground,
                        match code {
                            Some(code) => t!("status-exited-code", code = code).to_string(),
                            None => t!("status-exited").to_string(),
                        },
                    )
                } else {
                    (theme.muted_foreground, t!("status-not-started").to_string())
                };
                ui.canvas(8.0, 8.0).paint(|p| {
                    p.rounded(Rect::new(0.0, 0.0, 8.0, 8.0), 4.0, dot);
                });
                ui.text(label).text_sm().muted();
                if let Some(error) = &read_error {
                    ui.text(format_args!("PTY: {error}"))
                        .text_sm()
                        .text_color(theme.danger)
                        .truncate();
                }
            });
    }

    fn dialogs(&mut self, ui: &mut Ui<'_>) {
        if self.ssh_add_open {
            let mut done = false;
            ui.dialog("ssh-add")
                .title(t!("dialog-ssh-project-title"))
                .children(|ui| {
                    ui.text(t!("dialog-ssh-project-hint")).text_sm().muted();
                    let mut draft = std::mem::take(&mut self.ssh_draft);
                    let field = ui
                        .text_input(&mut draft)
                        .autofocus()
                        .mono()
                        .placeholder(t!("placeholder-ssh-destination"))
                        .response();
                    let submitted = field.submitted();
                    if std::mem::take(&mut self.ssh_add_refocus) {
                        ui.focus(&field);
                    }
                    self.ssh_draft = draft;
                    if let Some(error) = &self.ssh_draft_error {
                        let error = error.clone();
                        let danger = ui.theme().danger;
                        ui.text(error).text_sm().text_color(danger);
                    }
                    ui.row().gap(8).justify_end().children(|ui| {
                        if ui.button(t!("action-cancel")).clicked() {
                            done = true;
                        }
                        if ui.button(t!("action-save")).primary().clicked() || submitted {
                            let dest = self.ssh_draft.clone();
                            self.add_ssh_project(ui, &dest);
                        }
                    });
                });
            if done || ui.dialog_dismissed("ssh-add") {
                self.ssh_add_open = false;
                self.ssh_draft_error = None;
                ui.close_dialog("ssh-add");
            }
        }

        if let Some(mut browse) = self.ssh_browse.take() {
            let mut nav: Option<String> = None;
            let mut choose: Option<String> = None;
            let mut cancel = false;
            let handled = ui
                .dialog("ssh-browse")
                .title(t!("tooltip-ssh-browse", ssh = &browse.dest))
                .children(|ui| {
                    ui.text(t!("ssh-browse-hint", ssh = &browse.dest))
                        .text_sm()
                        .muted();
                    let title = t!("ssh-browse-select").to_string();
                    let mut input = browse.input.clone();
                    let submitted = ui
                        .text_input(&mut input)
                        .autofocus()
                        .mono()
                        .placeholder("/path/to/project")
                        .submitted();
                    browse.input.clone_from(&input);
                    if submitted {
                        let target = if browse.input.trim().is_empty() {
                            browse.dir.clone()
                        } else {
                            ssh_browse::join_remote(&browse.dir, browse.input.trim())
                        };
                        nav = Some(target);
                        return;
                    }
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text("/").text_sm().mono().muted();
                        ui.text(browse.dir.trim_start_matches('/'))
                            .text_sm()
                            .mono()
                            .truncate();
                    });
                    if let Some(error) = &browse.error {
                        let error = error.clone();
                        let danger = ui.theme().danger;
                        ui.text(error).text_sm().text_color(danger);
                    }
                    ui.scroll().h(200).w_fill().children(|ui| {
                        if browse.loading {
                            ui.text(t!("ai-scanning")).text_sm().muted();
                        } else {
                            if ui
                                .button(format!("📁 {}", t!("ssh-browse-parent")))
                                .ghost()
                                .small()
                                .clicked()
                            {
                                nav = Some(ssh_browse::join_remote(&browse.dir, ".."));
                                return;
                            }
                            if browse.entries.is_empty() && browse.error.is_none() {
                                ui.text(t!("ssh-browse-empty")).text_sm().muted();
                            }
                            for entry in &browse.entries {
                                let path = ssh_browse::join_remote(&browse.dir, &entry.name);
                                if ui
                                    .button(format!("📁 {}", entry.name))
                                    .ghost()
                                    .small()
                                    .clicked()
                                {
                                    nav = Some(path);
                                    return;
                                }
                            }
                        }
                    });
                    ui.row().gap(8).justify_end().children(|ui| {
                        if ui.button(t!("action-cancel")).clicked() {
                            cancel = true;
                        }
                        if ui.button(&title).primary().clicked() {
                            choose = Some(browse.dir.clone());
                        }
                    });
                });
            if cancel || ui.dialog_dismissed("ssh-browse") {
                self.ssh_browse_rx = None;
                ui.close_dialog("ssh-browse");
            } else if let Some(dir) = choose {
                ui.close_dialog("ssh-browse");
                self.finish_ssh_browse(ui, dir);
            } else if let Some(dir) = nav {
                let dest = browse.dest.clone();
                self.ssh_browse = Some(browse);
                self.start_ssh_browse(dest, dir);
            } else if handled.is_some() {
                self.ssh_browse = Some(browse);
            }
        }

        if let Some(id) = self.renaming_tab {
            let mut done = false;
            ui.dialog("rename-tab")
                .title(t!("dialog-rename-tab"))
                .children(|ui| {
                    let submitted = ui
                        .text_input(&mut self.rename_draft)
                        .autofocus()
                        .submitted();
                    ui.row().gap(8).justify_end().children(|ui| {
                        if ui.button(t!("action-cancel")).clicked() {
                            done = true;
                        }
                        if ui.button(t!("action-save")).primary().clicked() || submitted {
                            let title = self.rename_draft.trim().to_string();
                            if !title.is_empty()
                                && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
                            {
                                tab.title = title;
                            }
                            done = true;
                        }
                    });
                });
            if done || ui.dialog_dismissed("rename-tab") {
                self.renaming_tab = None;
                if done {
                    ui.close_dialog("rename-tab");
                }
            }
        }

        if let Some(bin) = self.ai_args_editing.clone() {
            let name = self
                .ai_clis
                .iter()
                .find(|cli| cli.bin == bin)
                .map(|cli| cli.name.clone())
                .unwrap_or_else(|| bin.clone())
                .to_string();
            let mut done = false;
            ui.dialog("ai-args")
                .title(t!("dialog-ai-args-title", name = &name))
                .children(|ui| {
                    ui.text(t!("dialog-ai-args-hint")).text_sm().muted();
                    let submitted = ui
                        .text_input(&mut self.ai_args_draft)
                        .mono()
                        .placeholder("--model opus --dangerously-skip-permissions")
                        .submitted();
                    ui.row().gap(8).justify_end().children(|ui| {
                        if ui.button(t!("action-clear")).clicked() {
                            self.ai_args_draft.clear();
                        }
                        if ui.button(t!("action-cancel")).clicked() {
                            done = true;
                        }
                        if ui.button(t!("action-save")).primary().clicked() || submitted {
                            let args = self.ai_args_draft.trim().to_string();
                            if args.is_empty() {
                                self.store.ai_args.remove(&bin);
                            } else {
                                self.store.ai_args.insert(bin.clone(), args);
                            }
                            self.save_store();
                            done = true;
                        }
                    });
                });
            if done || ui.dialog_dismissed("ai-args") {
                self.ai_args_editing = None;
                if done {
                    ui.close_dialog("ai-args");
                }
            }
        }

        if self.ai_add_open {
            let mut done = false;
            ui.dialog("ai-add")
                .title(t!("dialog-ai-add-title"))
                .children(|ui| {
                    ui.text(t!("dialog-ai-add-hint")).text_sm().muted();
                    let mut name = std::mem::take(&mut self.ai_add_draft.0);
                    let mut bin = std::mem::take(&mut self.ai_add_draft.1);
                    ui.text_input(&mut name)
                        .placeholder(t!("placeholder-ai-name"));
                    let submitted = ui
                        .text_input(&mut bin)
                        .placeholder(t!("placeholder-ai-bin"))
                        .mono()
                        .submitted();
                    self.ai_add_draft = (name, bin);
                    if let Some(error) = &self.ai_add_error {
                        let error = error.clone();
                        let danger = ui.theme().danger;
                        ui.text(error).text_sm().text_color(danger);
                    }
                    ui.row().gap(8).justify_end().children(|ui| {
                        if ui.button(t!("action-cancel")).clicked() {
                            done = true;
                        }
                        if ui.button(t!("action-add")).primary().clicked() || submitted {
                            self.add_ai_cli(ui);
                        }
                    });
                });
            if done || ui.dialog_dismissed("ai-add") {
                self.ai_add_open = false;
                self.ai_add_error = None;
                ui.close_dialog("ai-add");
            }
        }

        if let Some(index) = self.removing_project {
            let name = self
                .store
                .projects
                .get(index)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            let path = self.store.projects.get(index).map(|p| p.path.clone());
            let confirmed = ui
                .alert_dialog(
                    "remove-project",
                    t!("dialog-remove-project-title", name = &name),
                )
                .description(t!("dialog-remove-project-body"))
                .confirm(t!("action-remove"))
                .danger()
                .confirmed();
            if confirmed {
                if index < self.store.projects.len() {
                    self.store.projects.remove(index);
                }
                if self.active_project == path {
                    self.active_project = self.store.projects.first().map(|p| p.path.clone());
                    self.store.last_project = self.active_project.clone();
                }
                self.removing_project = None;
                self.detected_for = None;
                self.save_store();
            } else if ui.dialog_dismissed("remove-project") {
                self.removing_project = None;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum RowAction {
    Run,
    Edit,
    Delete,
}

fn command_row(
    ui: &mut Ui<'_>,
    name: &str,
    command: &str,
    source: &str,
    editable: bool,
) -> Option<RowAction> {
    let mut action = None;
    let radius = ui.theme().radius;
    let muted = ui.theme().muted;
    let (_, response) = ui
        .row()
        .w_fill()
        .gap(6)
        .items_center()
        .px(4)
        .py(3)
        .rounded(radius)
        .hover(|style| style.bg(muted))
        .children_with_response(|ui| {
            if ui
                .button("")
                .ghost()
                .small()
                .icon(IconName::Play)
                .icon_only()
                .tooltip(t!("tooltip-run"))
                .clicked()
            {
                action = Some(RowAction::Run);
            }
            ui.column().gap(1).min_w(0).children(|ui| {
                ui.text(name).mono().text_sm().truncate();
                ui.text(command).text_sm().muted().truncate();
            });
            ui.spacer();
            if !source.is_empty() {
                ui.text(source).text_sm().muted();
            }
            if editable {
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::Edit)
                    .icon_only()
                    .tooltip(t!("tooltip-edit"))
                    .clicked()
                {
                    action = Some(RowAction::Edit);
                }
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::Trash)
                    .icon_only()
                    .tooltip(t!("tooltip-delete"))
                    .clicked()
                {
                    action = Some(RowAction::Delete);
                }
            }
        });
    if action.is_none() && response.clicked() {
        action = Some(RowAction::Run);
    }
    action
}

#[derive(Clone, Copy)]
enum AiAction {
    Run,
    Edit,
    /// For a user-added CLI: forget it.
    Remove,
}

/// A row of the AI CLI catalog: installed ones run on click, others are
/// greyed out. The gear edits the extra arguments of an installed one.
fn ai_cli_row(ui: &mut Ui<'_>, cli: &AiCli, args: &str, scanning: bool) -> Option<AiAction> {
    let theme = ui.theme();
    let radius = theme.radius;
    let muted = theme.muted;
    let installed = cli.installed;
    let mut action = None;
    let (_, response) = ui
        .row()
        .w_fill()
        .gap(6)
        .items_center()
        .px(4)
        .py(3)
        .rounded(radius)
        .disabled(!installed)
        .hover(|style| style.bg(muted))
        .children_with_response(|ui| {
            if ui
                .button("")
                .ghost()
                .small()
                .icon(IconName::Play)
                .icon_only()
                .tooltip(t!("tooltip-run"))
                .clicked()
            {
                action = Some(AiAction::Run);
            }
            ui.column().gap(1).min_w(0).children(|ui| {
                let name_color = if installed {
                    theme.foreground
                } else {
                    theme.muted_foreground
                };
                ui.text(&cli.name)
                    .text_sm()
                    .text_color(name_color)
                    .truncate();
                let line = if args.is_empty() {
                    cli.bin.to_string()
                } else {
                    format!("{} {args}", cli.bin)
                };
                ui.text(line).text_sm().muted().truncate();
            });
            ui.spacer();
            if installed {
                let label = cli
                    .version
                    .clone()
                    .unwrap_or_else(|| t!("ai-installed").to_string());
                ui.text(label).text_sm().text_color(theme.success);
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::Settings)
                    .icon_only()
                    .tooltip(t!("tooltip-ai-args"))
                    .clicked()
                {
                    action = Some(AiAction::Edit);
                }
                if cli.custom
                    && ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::Trash)
                        .icon_only()
                        .tooltip(t!("tooltip-remove"))
                        .clicked()
                {
                    action = Some(AiAction::Remove);
                }
            } else if scanning {
                ui.text(t!("ai-scanning")).text_sm().muted();
            } else {
                ui.text(t!("ai-not-installed")).text_sm().muted();
            }
        });
    if action.is_none() && response.clicked() {
        action = Some(AiAction::Run);
    }
    action
}

impl App for TermApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if !self.booted {
            self.booted = true;
            self.boot(ui);
        }
        self.collect_file_dialogs(ui);
        self.menus(ui);
        self.handle_actions(ui);
        self.refresh_detected();
        self.poll_ai_scan();
        self.poll_ssh_browse(ui.waker());
        for tab in &mut self.tabs {
            tab.poll();
        }
        ui.column().fill().children(|ui| {
            ui.row().fill().children(|ui| {
                if self.sidebar_open {
                    // The split owns the width, so the sidebar itself fills its pane.
                    let mut width = self.sidebar_width;
                    ui.resizable(&mut width)
                        .min(180)
                        .max(520)
                        .first(|ui| self.sidebar(ui))
                        .second(|ui| self.main_area(ui));
                    self.sidebar_width = width;
                } else {
                    self.main_area(ui);
                }
            });
        });
        self.dialogs(ui);
        if let Some(message) = self.toast.take() {
            ui.toast(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use cpui::{Context, Key, Offscreen, Shortcut, Theme, Waker};

    use super::{SplitDirection, TermApp};
    use crate::project::Store;

    fn harness() -> (TermApp, Offscreen, Context) {
        crate::i18n::install_for_tests();
        let mut app = TermApp::from_store(Store::default());
        app.ai_scan_enabled = false;
        let target = Offscreen::new(1100.0, 720.0, 1.0).expect("offscreen target");
        let ctx = Context::new(Theme::light());
        (app, target, ctx)
    }

    #[test]
    fn frames_run_without_a_window() {
        let (mut app, mut target, mut ctx) = harness();
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        assert!(app.active_tab.is_some(), "a shell tab opens on boot");
        assert!(
            !app.detected.is_empty(),
            "the crate's own commands are detected"
        );
        assert!(
            !target.snapshot().pixels.is_empty(),
            "the frame painted pixels"
        );
    }

    /// The center of the widget labelled `label` in the last frame, if it is on screen.
    fn center_of(ctx: &Context, label: &str) -> Option<(f32, f32)> {
        let tree = ctx.accessibility();
        let bounds = tree.nodes.iter().find_map(|(_, node)| {
            (node.label() == Some(label))
                .then(|| node.bounds())
                .flatten()
        })?;
        Some((
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        ))
    }

    fn click(ctx: &mut Context, target: &mut Offscreen, app: &mut TermApp, at: (f32, f32)) {
        ctx.input.pointer = Some(at);
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(target, app);
        ctx.input.pressed = false;
        ctx.input.released = true;
        ctx.frame(target, app);
        ctx.input.released = false;
        ctx.input.down = false;
        ctx.frame(target, app);
    }

    #[test]
    fn splitting_runs_panes_side_by_side_and_closing_the_pane_restores_one() {
        let (mut app, mut target, mut ctx) = harness();
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        let initial: Vec<u64> = app.tabs.iter().map(|t| t.id).collect();
        assert_eq!(initial.len(), 1);
        let owner = initial[0];

        app.split_pane(Waker::new(|| {}), SplitDirection::Horizontal);
        assert_eq!(
            app.tabs.len(),
            2,
            "a split opens a second independent shell"
        );
        let view = app.splits.get(&owner).expect("a split layout exists");
        assert_eq!(view.tree.leaves(), vec![owner, 2]);
        assert_eq!(app.active_pane_tab(), 2);

        // Both terminals render and stay alive in the same frame.
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        assert!(
            app.tabs
                .iter()
                .all(|t| t.running() || t.spawn_error.is_some())
        );
        assert!(app.splits.contains_key(&owner));

        app.close_pane();
        assert_eq!(app.tabs.len(), 1);
        assert!(app.splits.is_empty(), "the last pane collapses the split");
        assert_eq!(app.active_tab, Some(owner));
    }

    #[test]
    fn the_view_menu_offers_every_language() {
        crate::i18n::install_for_tests();
        let _guard = crate::i18n::language_guard();
        let store = Store {
            language: Some("en-US".to_string()),
            ..Store::default()
        };
        let mut app = TermApp::from_store(store);
        app.ai_scan_enabled = false;
        let mut target = Offscreen::new(1100.0, 720.0, 1.0).expect("offscreen target");
        let mut ctx = Context::new(Theme::light());
        for _ in 0..2 {
            ctx.frame(&mut target, &mut app);
        }
        let view = center_of(&ctx, "View").expect("the View menu");
        click(&mut ctx, &mut target, &mut app, view);
        let language = center_of(&ctx, "Language").expect("the Language submenu");
        // Hovering opens a submenu.
        ctx.input.pointer = Some(language);
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        let tree = ctx.accessibility();
        let drawn: Vec<String> = tree
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect();
        for name in ["English", "简体中文"] {
            assert!(
                drawn.iter().any(|label| label == name),
                "{name} is not in the language menu: {drawn:?}"
            );
        }
    }

    #[test]
    fn the_saved_language_is_applied_on_boot() {
        crate::i18n::install_for_tests();
        let _guard = crate::i18n::language_guard();
        for (tag, labels) in [
            (
                "en-US",
                [
                    "File",
                    "Terminal",
                    "View",
                    "Project Commands",
                    "Add AI CLI…",
                ],
            ),
            (
                "zh-CN",
                ["文件", "终端", "视图", "项目命令", "添加 AI CLI…"],
            ),
        ] {
            let store: Store = serde_json::from_str(&format!(r#"{{"language":"{tag}"}}"#)).unwrap();
            assert_eq!(store.language.as_deref(), Some(tag));
            let mut app = TermApp::from_store(store);
            app.ai_scan_enabled = false;
            let mut target = Offscreen::new(1100.0, 720.0, 1.0).expect("offscreen target");
            let mut ctx = Context::new(Theme::light());
            // One frame boots and lays out, the next draws in the switched language.
            for _ in 0..2 {
                ctx.frame(&mut target, &mut app);
            }
            assert_eq!(cpui::i18n::language().as_deref(), Some(tag));
            assert_eq!(ctx.locale(), cpui::Locale::for_language(tag).unwrap());
            let tree = ctx.accessibility();
            let drawn: Vec<String> = tree
                .nodes
                .iter()
                .filter_map(|(_, node)| node.label().map(str::to_owned))
                .collect();
            for label in labels {
                assert!(
                    drawn.iter().any(|text| text == label),
                    "{tag}: {label} is not on screen: {drawn:?}"
                );
            }
        }
    }

    #[test]
    fn the_app_icon_decodes() {
        let icon = cpui::Bitmap::from_png(include_bytes!("../assets/icon.png"));
        assert!(icon.is_ok(), "the window icon must decode: {icon:?}");
    }

    #[test]
    fn typing_reaches_the_shell() {
        let (mut app, mut target, mut ctx) = harness();
        // Let the terminal take focus first.
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        ctx.input.text.push_str("echo typed-ok");
        ctx.input.push_shortcut(Shortcut::new(Key::Enter));
        ctx.frame(&mut target, &mut app);

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let contents = app
                .tabs
                .first()
                .and_then(|t| t.session.as_ref())
                .and_then(|s| s.with_parser(|p| p.screen().contents()))
                .unwrap_or_default();
            if contents.contains("typed-ok") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the typed command never reached the shell: contents={contents:?} exit={:?} error={:?} raw={:?}",
                app.tabs
                    .first_mut()
                    .and_then(|t| t.session.as_mut())
                    .and_then(|s| s.poll_exit()),
                app.tabs
                    .first()
                    .and_then(|t| t.session.as_ref())
                    .and_then(|s| s.read_error()),
                app.tabs
                    .first()
                    .and_then(|t| t.session.as_ref())
                    .map(|s| String::from_utf8_lossy(&s.raw_tail()).into_owned())
                    .unwrap_or_default(),
            );
            std::thread::sleep(Duration::from_millis(50));
            ctx.frame(&mut target, &mut app);
        }
    }

    #[test]
    #[ignore = "writes docs screenshots to the temp dir"]
    fn screenshot() {
        crate::i18n::install_for_tests();
        for (name, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            let mut app = TermApp::from_store(Store::default());
            let mut target = Offscreen::new(1100.0, 720.0, 1.0).expect("offscreen target");
            let mut ctx = Context::new(theme);
            for _ in 0..3 {
                ctx.frame(&mut target, &mut app);
            }
            // Let the AI CLI scan finish so the docs show real versions.
            let deadline = Instant::now() + Duration::from_secs(20);
            while app.ai_scan.is_some() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
                ctx.frame(&mut target, &mut app);
            }
            let snapshot = target.snapshot();
            let (w, h) = (snapshot.width, snapshot.height);
            let row_bytes = (w * 3).div_ceil(4) * 4;
            let data_size = row_bytes * h;
            let mut out = Vec::new();
            out.extend_from_slice(b"BM");
            out.extend_from_slice(&(54 + data_size).to_le_bytes());
            out.extend_from_slice(&[0u8; 4]);
            out.extend_from_slice(&54u32.to_le_bytes());
            out.extend_from_slice(&40u32.to_le_bytes());
            out.extend_from_slice(&(w as i32).to_le_bytes());
            out.extend_from_slice(&(h as i32).to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&24u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&data_size.to_le_bytes());
            out.extend_from_slice(&2835u32.to_le_bytes());
            out.extend_from_slice(&2835u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            for y in (0..h).rev() {
                let mut row = Vec::new();
                for x in 0..w {
                    let px = snapshot.pixels[(y * w + x) as usize];
                    row.push((px & 0xff) as u8);
                    row.push(((px >> 8) & 0xff) as u8);
                    row.push(((px >> 16) & 0xff) as u8);
                }
                row.resize(row_bytes as usize, 0);
                out.extend_from_slice(&row);
            }
            std::fs::write(
                std::env::temp_dir().join(format!("terminal-shot-{name}.bmp")),
                out,
            )
            .unwrap();
        }
    }
}
