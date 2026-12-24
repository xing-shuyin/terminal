# Source language: a message missing from another language falls back to it.
menu-file = File
menu-new-tab = New Terminal
menu-open-project = Open Project Folder…
menu-quit = Quit
menu-terminal = Terminal
menu-close-tab = Close Terminal
menu-restart-tab = Restart Terminal
menu-clear = Clear
menu-copy = Copy
menu-paste = Paste
menu-select-all = Select All
menu-view = View
menu-sidebar = Command Bar
menu-language = Language
menu-open-in-terminal = Open in Terminal
menu-remove-project = Remove Project

sidebar-projects = Projects
sidebar-commands = Commands
sidebar-no-projects = No projects yet. Click + to add a folder.
tooltip-add-project = Add project folder…
tooltip-new-tab-here = New terminal in this project

section-project-commands = Project Commands
commands-empty = No project commands
tooltip-refresh-commands = Detect commands again
tooltip-add-command = Add command
placeholder-command-name = Name, e.g. dev
placeholder-command-line = Command, e.g. npm run dev
placeholder-command-cwd = Folder (defaults to the project folder)
tooltip-pick-dir = Choose folder
dialog-command-cwd = Command folder
source-saved = Saved
tooltip-run = Run
tooltip-edit = Edit
tooltip-delete = Delete

ai-available = { $count } available
ai-scanning = Checking…
ai-none = No AI CLI found
ai-add-button = Add AI CLI…
ai-installed = installed
ai-not-installed = Not installed
tooltip-ai-args = Custom arguments
tooltip-remove = Remove

action-new-tab = New Terminal
action-open-project = Open Project Folder…
action-cancel = Cancel
action-save = Save
action-clear = Clear
action-add = Add
action-remove = Remove

tooltip-new-tab-shortcut = New terminal (⌘T)
tooltip-restart-tab = Restart terminal
tooltip-rename-tab = Rename terminal
tooltip-close-tab = Close terminal
tooltip-hide-sidebar = Hide command bar
tooltip-show-sidebar = Show command bar
tab-failed = { $title } · failed
tab-exited = { $title } · exited

empty-hint = Pick a project and a command, or just start a new terminal session
status-running = Running
status-exited-code = Exited { $code }
status-exited = Exited
status-not-started = Not started

dialog-rename-tab = Rename Terminal
dialog-ai-args-title = { $name } · custom arguments
dialog-ai-args-hint = Extra command-line arguments, appended to the executable. Leave empty to run it as is.
dialog-ai-add-title = Add AI CLI
dialog-ai-add-hint = Enter a display name and the executable to look for on PATH.
placeholder-ai-name = Name, e.g. My Agent
placeholder-ai-bin = Executable, e.g. my-agent
dialog-remove-project-title = Remove project “{ $name }”?
dialog-remove-project-body = The project and its saved commands are removed from the list. Open terminals are not affected.
dialog-pick-project = Choose project folder

terminal-aria = Terminal
terminal-not-started = The terminal has not started
terminal-scrolled = ↑ { $lines } lines · type to return to the latest

toast-project-added = Added project { $name }
toast-dir-missing = Folder not found: { $path }
toast-name-command-required = Name and command are required
toast-no-project-dir = No project folder to save into
ai-add-error-empty = Name and executable are required
ai-add-error-duplicate = { $bin } is already in the list
ai-add-error-not-found = { $bin } was not found on PATH
error-create-config-dir = Cannot create the config folder: { $error }
error-serialize-store = Cannot serialize the project list: { $error }
error-write-file = Cannot write { $path }: { $error }
error-save-file = Cannot save { $path }: { $error }
error-open-pty = Cannot open a pseudo terminal: { $error }
error-spawn-shell = Cannot start the shell: { $error }
error-pty-writer = Cannot write to the pseudo terminal: { $error }
error-pty-reader = Cannot read the pseudo terminal: { $error }
error-reader-thread = Cannot start the terminal reader thread: { $error }
