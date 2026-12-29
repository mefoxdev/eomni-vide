//! Colours, for now one set: Catppuccin Mocha.

use omni_proto::Theme;

pub fn theme() -> Theme {
    Theme {
        palette: [
            0x45475a, 0xf38ba8, 0xa6e3a1, YELLOW, BLUE, 0xf5c2e7, 0x94e2d5, 0xbac2de, 0x585b70,
            0xf38ba8, 0xa6e3a1, YELLOW, BLUE, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
        ],
        foreground: TEXT,
        background: BASE,
        cursor: 0xf5e0dc,
    }
}

pub const TEXT: u32 = 0xcdd6f4;
pub const BASE: u32 = 0x1e1e2e;
/// The bar of tabs, a step darker than the terminal.
pub const BAR: u32 = 0x11111b;
/// What lies over the terminal, a step lighter.
pub const RAISED: u32 = 0x313244;
pub const QUIET: u32 = 0x9399b2;
pub const YELLOW: u32 = 0xf9e2af;
pub const BLUE: u32 = 0x89b4fa;
/// Belongs to the agent.
pub const MAUVE: u32 = 0xcba6f7;
