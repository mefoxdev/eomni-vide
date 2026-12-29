//! Colours, for now one set: Catppuccin Mocha.

use omni_proto::Theme;

pub fn theme() -> Theme {
    Theme {
        palette: [
            0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
            0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
        ],
        foreground: TEXT,
        background: BASE,
        cursor: 0xf5e0dc,
    }
}

pub const TEXT: u32 = 0xcdd6f4;
pub const BASE: u32 = 0x1e1e2e;
