//! Terminal colors: the 16 ANSI colors, the xterm 256-color cube, and the
//! default foreground and background, adapted to the CPUI theme appearance.

use cpui::{Color, Theme};

pub struct Palette {
    pub fg: Color,
    pub bg: Color,
    pub cursor: Color,
    pub selection: Color,
    pub ansi: [Color; 16],
}

impl Palette {
    pub fn for_theme(theme: &Theme) -> Palette {
        if theme.is_dark() {
            Palette {
                fg: Color::hex(0xc8d0e0),
                bg: Color::hex(0x14181f),
                cursor: Color::hex(0xd7dee9),
                selection: Color {
                    r: 0.35,
                    g: 0.55,
                    b: 0.95,
                    a: 0.32,
                },
                ansi: [
                    Color::hex(0x1b2029),
                    Color::hex(0xf07178),
                    Color::hex(0x7ec699),
                    Color::hex(0xe5b567),
                    Color::hex(0x82aaff),
                    Color::hex(0xc792ea),
                    Color::hex(0x62b8c9),
                    Color::hex(0xc8d0e0),
                    Color::hex(0x4a5260),
                    Color::hex(0xff8b92),
                    Color::hex(0x9fdfb4),
                    Color::hex(0xffcc7a),
                    Color::hex(0x9cb8ff),
                    Color::hex(0xdba8f5),
                    Color::hex(0x7fd6e8),
                    Color::hex(0xffffff),
                ],
            }
        } else {
            Palette {
                fg: Color::hex(0x24292f),
                bg: Color::hex(0xffffff),
                cursor: Color::hex(0x24292f),
                selection: Color {
                    r: 0.1,
                    g: 0.35,
                    b: 0.8,
                    a: 0.22,
                },
                ansi: [
                    Color::hex(0x24292f),
                    Color::hex(0xcf222e),
                    Color::hex(0x116329),
                    Color::hex(0x7d4e00),
                    Color::hex(0x0969da),
                    Color::hex(0x8250df),
                    Color::hex(0x1b7c83),
                    Color::hex(0x6e7781),
                    Color::hex(0x57606a),
                    Color::hex(0xa40e26),
                    Color::hex(0x1a7f37),
                    Color::hex(0x9a6700),
                    Color::hex(0x218bff),
                    Color::hex(0xa475f9),
                    Color::hex(0x3192aa),
                    Color::hex(0x8c959f),
                ],
            }
        }
    }

    /// Resolves a cell color, with the default standing for `fallback`.
    pub fn color(&self, color: vt100::Color, fallback: Color) -> Color {
        match color {
            vt100::Color::Default => fallback,
            vt100::Color::Idx(index) => self.indexed(index),
            vt100::Color::Rgb(r, g, b) => Color {
                r: f32::from(r) / 255.0,
                g: f32::from(g) / 255.0,
                b: f32::from(b) / 255.0,
                a: 1.0,
            },
        }
    }

    /// The xterm 256-color palette: 16 base colors, a 6×6×6 cube, then grays.
    pub fn indexed(&self, index: u8) -> Color {
        match index {
            0..=15 => self.ansi[index as usize],
            16..=231 => {
                const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
                let n = index - 16;
                let r = LEVELS[(n / 36) as usize];
                let g = LEVELS[((n % 36) / 6) as usize];
                let b = LEVELS[(n % 6) as usize];
                Color {
                    r: f32::from(r) / 255.0,
                    g: f32::from(g) / 255.0,
                    b: f32::from(b) / 255.0,
                    a: 1.0,
                }
            }
            _ => {
                let level = 8 + (index - 232) * 10;
                Color {
                    r: f32::from(level) / 255.0,
                    g: f32::from(level) / 255.0,
                    b: f32::from(level) / 255.0,
                    a: 1.0,
                }
            }
        }
    }
}
