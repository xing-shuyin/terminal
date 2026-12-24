//! Terminal: a project-aware terminal built on CPUI.

// A GUI program, not a console one: without this Windows opens a black console
// window beside the app. Debug builds keep it, for panics and prints.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod detect;
mod i18n;
mod keys;
mod palette;
mod project;
mod session;
mod shell_env;
mod ssh_browse;
mod termview;

use cpui::{Bitmap, Keymap, Options};

use app::{Command, TermApp};

fn main() -> Result<(), cpui::Error> {
    // Installed before the first frame, so the framework's own dialogs start in
    // the same language as the app.
    i18n::translations().install();
    let keymap = Keymap::new()
        .bind("mod-t", Command::NewTab)
        .bind("mod-w", Command::CloseTab)
        .bind("mod-shift-]", Command::NextTab)
        .bind("mod-shift-[", Command::PrevTab)
        .bind("mod-b", Command::ToggleSidebar)
        .bind("mod-shift-r", Command::RestartTab)
        .bind("mod-k", Command::ClearTerminal)
        .bind("mod-d", Command::SplitRight)
        .bind("mod-shift-d", Command::SplitDown)
        .bind("mod-shift-w", Command::ClosePane);
    let options = Options::new("Terminal")
        .size(1200, 760)
        .min_size(720, 480)
        .keymap(keymap)
        // Flat, calm chrome: small radii, crisp 1px dividers, no motion glow.
        .themes(
            cpui::Theme::light().with_radius(3.0),
            cpui::Theme::dark().with_radius(3.0),
        );
    let options = match Bitmap::from_png(include_bytes!("../assets/icon.png")) {
        Ok(icon) => options.icon(icon),
        Err(_) => options,
    };
    cpui::run(options, TermApp::new())
}
