//! The application: project sidebar, command rail, terminal tabs and status.

use std::path::{Path, PathBuf};

use cpui::{App, Color, FileDialog, IconName, Place, Rect, Style, Ui, Waker, t};

use crate::detect::{self, AiCli, DetectedCommand};
use crate::i18n;
use crate::project::{CustomAi, Project, SavedCommand, Store, home};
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
    }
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
            self.active_project = Some(first.path.clone());
        }
        self.detected_for = None;
        self.refresh_detected();
        let cwd = self
            .project_dir()
            .or_else(|| std::env::current_dir().ok())
            .filter(|p| p.is_dir())
            .unwrap_or_else(home);
        let title = self.tab_title(&cwd);
        self.open_tab(ui, title, cwd, None);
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
            .and_then(|path| self.store.find(path))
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
        let path = self
            .store
            .project_for_dir(&cwd)
            .map(|index| self.store.projects[index].path.clone());
        self.set_active_project(path);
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
        self.open_shell_in(ui, path);
    }

    fn open_shell_in(&mut self, ui: &mut Ui<'_>, cwd: PathBuf) {
        let title = self.tab_title(&cwd);
        self.open_tab(ui, title, cwd, None);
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
        let cwd = self
            .project_dir()
            .or_else(|| std::env::current_dir().ok())
            .filter(|p| p.is_dir())
            .unwrap_or_else(home);
        self.open_shell_in(ui, cwd);
    }

    fn open_tab(
        &mut self,
        ui: &mut Ui<'_>,
        title: impl Into<String>,
        cwd: PathBuf,
        command: Option<String>,
    ) {
        if !cwd.is_dir() {
            self.toast =
                Some(t!("toast-dir-missing", path = cwd.display().to_string()).to_string());
            return;
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let waker = ui.waker();
        let mut tab = TermTab::new(id, title, cwd, command, waker);
        tab.font_size = ui.theme().font_size;
        self.tabs.push(tab);
        self.select_tab(Some(id));
    }

    fn close_tab(&mut self, id: u64) {
        if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
            self.tabs.remove(index);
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
        let id = self.active_tab?;
        self.tabs.iter_mut().find(|t| t.id == id)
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
        self.open_tab(ui, name, dir, Some(command));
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
        if let Some(text) = ui.clipboard_text()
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
    }

    fn menus(&mut self, ui: &mut Ui<'_>) {
        ui.menu_bar().children(|ui| {
            ui.menu(t!("menu-file")).children(|ui| {
                ui.menu_item(t!("menu-new-tab")).action(Command::NewTab);
                if ui.menu_item(t!("menu-open-project")).clicked() {
                    self.pick_project = true;
                }
                ui.menu_separator();
                if ui.menu_item(t!("menu-quit")).clicked() {
                    ui.quit();
                }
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
            .bg(theme.background.mix(theme.muted, 0.65))
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .px(10)
                    .pt(10)
                    .pb(4)
                    .gap(4)
                    .items_center()
                    .children(|ui| {
                        ui.text(t!("sidebar-projects")).font_bold();
                        ui.spacer();
                        if ui
                            .button("")
                            .ghost()
                            .small()
                            .icon(IconName::FolderPlus)
                            .tooltip(t!("tooltip-add-project"))
                            .clicked()
                        {
                            self.pick_project = true;
                        }
                    });

                let projects: Vec<(String, String)> = self
                    .store
                    .projects
                    .iter()
                    .map(|p| (p.name.clone(), p.path.clone()))
                    .collect();
                let mut selected = self.active_project.clone();
                let mut remove = None;
                let mut open = None;
                let mut hovered_now = None;
                ui.scroll().w_fill().max_h(200).children(|ui| {
                    if projects.is_empty() {
                        ui.text(t!("sidebar-no-projects")).text_sm().muted().mx(10);
                    }
                    for (index, (name, path)) in projects.iter().enumerate() {
                        let saved = self
                            .store
                            .projects
                            .get(index)
                            .map(|p| p.commands.len())
                            .unwrap_or(0);
                        let mut item = ui
                            .sidebar_item(&mut selected, Some(path.clone()), name)
                            .icon(IconName::Folder);
                        if saved > 0 {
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
                                        .icon(IconName::Plus)
                                        .tooltip(t!("tooltip-new-tab-here"))
                                        .response();
                                    (button.clicked(), button.hovered())
                                });
                            if clicked {
                                open = Some(path.clone());
                            }
                            if hovered {
                                hovered_now = Some(index);
                            }
                        }
                        if response.hovered() {
                            hovered_now = Some(index);
                        }
                        ui.context_menu(&response).children(|ui| {
                            if ui.menu_item(t!("menu-open-in-terminal")).clicked() {
                                open = Some(path.clone());
                            }
                            if ui.menu_item(t!("menu-remove-project")).clicked() {
                                remove = Some(index);
                            }
                        });
                    }
                });
                self.project_hover = hovered_now;
                if selected != self.active_project {
                    self.set_active_project(selected);
                }
                if let Some(path) = open {
                    self.open_shell_in(ui, PathBuf::from(path));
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
                ui.text(t!("sidebar-commands")).font_bold();
                ui.spacer();
                if ui
                    .button("")
                    .ghost()
                    .small()
                    .icon(IconName::Refresh)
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
                    .tooltip(t!("tooltip-add-command"))
                    .clicked()
                {
                    self.start_new_draft();
                }
            });

        if self.editing.is_some() {
            ui.column().px(10).pb(8).gap(6).children(|ui| {
                ui.text_input(&mut self.draft.name)
                    .placeholder(t!("placeholder-command-name"));
                ui.text_input(&mut self.draft.command)
                    .placeholder(t!("placeholder-command-line"))
                    .mono();
                ui.row().gap(4).children(|ui| {
                    ui.text_input(&mut self.draft.cwd)
                        .placeholder(t!("placeholder-command-cwd"))
                        .mono();
                    if ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::FolderOpen)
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

        ui.scroll().fill().px(6).pb(8).children(|ui| {
            ui.collapsible(t!("section-project-commands"))
                .default_open(true)
                .children(|ui| {
                    if saved.is_empty() && detected.is_empty() {
                        ui.text(t!("commands-empty")).text_sm().muted().mx(10);
                    }
                    let project = self.active_project_index().unwrap_or(0);
                    let saved_source = t!("source-saved").to_string();
                    for (index, cmd) in saved.iter().enumerate() {
                        let action = command_row(ui, &cmd.name, &cmd.command, &saved_source, true);
                        match action {
                            Some(RowAction::Run) => {
                                run =
                                    Some((cmd.name.clone(), cmd.command.clone(), cmd.cwd.clone()));
                            }
                            Some(RowAction::Edit) => edit = Some((project, index)),
                            Some(RowAction::Delete) => delete = Some((project, index)),
                            None => {}
                        }
                    }
                    for cmd in &detected {
                        if command_row(ui, &cmd.name, &cmd.command, cmd.source, false).is_some() {
                            run = Some((cmd.name.clone(), cmd.command.clone(), None));
                        }
                    }
                });
            ui.collapsible("AI CLI").default_open(true).children(|ui| {
                // Only what is actually installed: a long list of "not installed"
                // entries is noise, and anything missing can be added by hand.
                let available: Vec<&AiCli> = ai_clis.iter().filter(|cli| cli.installed).collect();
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
        let radius = theme.radius;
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
                        .py(1.0)
                        .rounded(radius)
                        .border(
                            1,
                            if active {
                                theme.border
                            } else {
                                theme.background
                            },
                        );
                    if active {
                        style = style.bg(theme.surface);
                    }
                    let (closed, response) = ui
                        .container(style)
                        .hover(|s| s.bg(theme.muted))
                        .children_with_response(|ui| {
                            ui.canvas(8.0, 8.0).paint(|p| {
                                p.rounded(Rect::new(0.0, 0.0, 8.0, 8.0), 4.0, dot);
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
                    .tooltip(t!("tooltip-new-tab-shortcut"))
                    .clicked()
                {
                    self.new_shell_tab(ui);
                }
                ui.spacer();
                if let Some(id) = self.active_tab {
                    if ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::RotateCcw)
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
            ui.column().fill().children(|ui| match self.active_tab {
                Some(id) => {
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
                None => self.empty_state(ui),
            });
            self.status_bar(ui);
        });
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
            .bg(theme.surface)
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

    use cpui::{Context, Key, Offscreen, Shortcut, Theme};

    use super::TermApp;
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
