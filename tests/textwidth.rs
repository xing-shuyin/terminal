//! `run_pieces` in `src/termview.rs` draws a batched ASCII run as one string
//! from the run's first column, which is only exact while a monospaced glyph
//! advances by exactly `Metrics::cell` — spaces included. These tests pin that
//! assumption for the terminal font, in every style a run can be drawn with.

use cpui::{Font, FontSet, FontSystem};

const SAMPLES: [&str; 6] = [
    " ",
    "a",
    "aaaaaaaa",
    "AGY     AGY     AGY     ",
    "the quick brown fox jumps over the lazy dog 0123456789",
    "`~!@#$%^&*()-_=+[]{};:'\",.<>/?\\|",
];

#[test]
fn a_monospaced_run_advances_one_cell_per_character() {
    let fonts = FontSystem::new(&FontSet::default()).expect("fonts");
    let base = Font::mono(13.0);
    for font in [base, base.bold(), base.italic(), base.bold().italic()] {
        let cell = fonts.metrics(font).cell;
        for sample in SAMPLES {
            let chars = sample.chars().count() as f32;
            assert_eq!(
                fonts.measure(font, sample),
                chars * cell,
                "{sample:?} does not advance {chars} cells"
            );
        }
    }
}
