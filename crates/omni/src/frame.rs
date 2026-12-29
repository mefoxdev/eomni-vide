//! Where the agent, the bar of tabs and the tab have their places in the
//! window. The agent is at the left over the whole height, whatever tab is
//! shown; the bar is over what it changes.

use crate::panes::WIDE;
use omni_tui::Rect;

/// Its share of the window, of a thousand.
pub const USUAL_WIDTH: u16 = 370;
/// With less than this the agent is of no use.
const LEAST: u16 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    /// None: it is not to be seen.
    pub agent: Option<Rect>,
    /// The line between the agent and the rest, when both are to be seen.
    pub line: Option<Rect>,
    pub bar: Rect,
    /// It has this place also while the agent lies over it.
    pub tab: Rect,
}

impl Frame {
    /// `agent`: its share, if it is shown at all.
    ///
    /// A terminal keeps its 80 columns, and the agent has to do with the rest.
    /// If that is too little for it, it has the window, and the tab is seen
    /// only when it `is_open`.
    pub fn new(window: Rect, agent: Option<u16>, is_open: bool) -> Frame {
        let alone = Frame {
            agent: None,
            line: None,
            bar: Rect {
                height: 1.min(window.height),
                ..window
            },
            tab: Rect {
                y: window.y + 1.min(window.height),
                height: window.height.saturating_sub(1),
                ..window
            },
        };
        let Some(share) = agent else {
            return alone;
        };
        let Some(most) = most(window) else {
            return Frame {
                agent: (!is_open).then_some(alone.tab),
                ..alone
            };
        };
        let wanted = (u32::from(window.width) * u32::from(share) + 500) / 1000;
        let width = (wanted as u16).clamp(LEAST, most);
        let rest = |area: Rect| Rect {
            x: window.x + width + 1,
            width: window.width - width - 1,
            ..area
        };
        Frame {
            agent: Some(Rect { width, ..window }),
            line: Some(Rect {
                x: window.x + width,
                width: 1,
                ..window
            }),
            bar: rest(alone.bar),
            tab: rest(alone.tab),
        }
    }

    /// The agent lies over the tab: there is no room for both.
    pub fn is_covered(&self) -> bool {
        self.agent.is_some() && self.line.is_none()
    }
}

/// There is no room for the agent beside a terminal.
pub fn is_narrow(window: Rect) -> bool {
    most(window).is_none()
}

/// The greatest width of the agent. None: there is no room beside it.
fn most(window: Rect) -> Option<u16> {
    let most = window.width.checked_sub(WIDE + 1)?;
    (most >= LEAST).then_some(most)
}

/// The share that gives the agent this width, as near to it as may be.
pub fn share(window: Rect, width: u16) -> Option<u16> {
    let width = width.clamp(LEAST, most(window)?);
    let share = (u32::from(width) * 1000 + u32::from(window.width) / 2) / u32::from(window.width);
    Some(share as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(width: u16) -> Rect {
        Rect::new(0, 0, width, 40)
    }

    #[test]
    fn the_agent_has_the_whole_height_and_the_bar_is_over_the_rest() {
        let frame = Frame::new(window(156), Some(USUAL_WIDTH), false);
        assert_eq!(frame.agent, Some(Rect::new(0, 0, 58, 40)));
        assert_eq!(frame.line, Some(Rect::new(58, 0, 1, 40)));
        assert_eq!(frame.bar, Rect::new(59, 0, 97, 1));
        assert_eq!(frame.tab, Rect::new(59, 1, 97, 39));
        // while there is room for both, both are seen
        assert_eq!(Frame::new(window(156), Some(USUAL_WIDTH), true), frame);
        let alone = Frame::new(window(156), None, false);
        assert_eq!((alone.agent, alone.line), (None, None));
        assert_eq!(alone.tab, Rect::new(0, 1, 156, 39));
    }

    #[test]
    fn a_terminal_keeps_its_eighty_columns() {
        for (width, agent) in [(300, 111), (120, 39), (111, 30)] {
            let frame = Frame::new(window(width), Some(USUAL_WIDTH), false);
            assert_eq!(frame.agent.unwrap().width, agent, "{width}");
            assert!(frame.tab.width >= 80 && !is_narrow(window(width)));
        }
        // no room for both: the agent has it, until the tab is opened
        for width in [110, 80, 3, 0] {
            assert!(is_narrow(window(width)));
            let alone = Frame::new(window(width), None, false);
            let open = Frame::new(window(width), Some(USUAL_WIDTH), true);
            assert_eq!(open, alone);
            let agent = Frame::new(window(width), Some(USUAL_WIDTH), false);
            assert_eq!((agent.agent, agent.tab), (Some(alone.tab), alone.tab));
            assert!(agent.is_covered() && !open.is_covered());
        }
        Frame::new(Rect::default(), Some(USUAL_WIDTH), false);
    }

    #[test]
    fn a_width_comes_back_to_a_column() {
        for whole in 111..900 {
            for width in LEAST..=whole - 81 {
                let share = share(window(whole), width).unwrap();
                let frame = Frame::new(window(whole), Some(share), false);
                assert_eq!(frame.agent.unwrap().width, width, "of {whole}");
            }
        }
        // no further than there is room
        let whole = window(156);
        assert_eq!(share(whole, 0), share(whole, LEAST));
        assert_eq!(share(whole, 150), share(whole, 75));
        assert_eq!(share(window(110), 40), None);
    }
}
