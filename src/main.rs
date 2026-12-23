//! CPTerm: a project-aware terminal built on CPUI.

mod app;
mod detect;
mod keys;
mod palette;
mod project;
mod session;
mod termview;

use cpui::{Keymap, Options};

use app::{Command, TermApp};

fn main() -> Result<(), cpui::Error> {
    let keymap = Keymap::new()
        .bind("mod-t", Command::NewTab)
        .bind("mod-w", Command::CloseTab)
        .bind("mod-shift-]", Command::NextTab)
        .bind("mod-shift-[", Command::PrevTab)
        .bind("mod-b", Command::ToggleSidebar)
        .bind("mod-shift-r", Command::RestartTab)
        .bind("mod-k", Command::ClearTerminal);
    let options = Options::new("CPTerm")
        .size(1200, 760)
        .min_size(720, 480)
        .keymap(keymap);
    cpui::run(options, TermApp::new())
}
