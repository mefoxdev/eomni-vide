//! What the terminal can do. It is asked itself, so this works through SSH,
//! where the variables of the environment say nothing.
//!
//! An answer gives no rights: any program could have sent it. It only decides
//! how things are drawn and how keys are told.

use crate::input::Answer;
use omni_term::style::Rgb;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Features {
    /// What the terminal calls itself.
    pub name: Option<String>,
    /// The keyboard protocol of Kitty: every key is told exactly.
    pub keyboard: bool,
    /// Pictures come whole (mode 2026).
    pub synchronized: bool,
    /// Colours of 24 bits, and double, curly and dotted lines.
    pub rich: bool,
    /// The text, the window and the cursor.
    pub colors: [Option<Rgb>; 3],
    pub palette: [Option<Rgb>; 16],
}

impl Features {
    /// All questions at once. Every terminal answers the last one, so there
    /// is no need to wait for those it does not know.
    pub fn questions() -> String {
        let palette: String = (0..16).map(|i| format!("\x1b]4;{i};?\x1b\\")).collect();
        format!(
            "\x1b[>q\x1b[?u\x1b[?2026$p\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b]12;?\x1b\\{palette}\x1b[c"
        )
    }

    /// False: that was the last answer.
    pub fn hear(&mut self, answer: Answer) -> bool {
        match answer {
            Answer::Name(name) => {
                let clean = name.chars().filter(|c| !c.is_control());
                self.name = Some(clean.take(60).collect());
            }
            // who has this has the rest too
            Answer::Keyboard => (self.keyboard, self.rich) = (true, true),
            Answer::Mode(2026) => self.synchronized = true,
            Answer::Mode(_) => {}
            Answer::Color(code @ 10..=12, color) => {
                self.colors[usize::from(code) - 10] = Some(color);
            }
            Answer::Color(..) => {}
            Answer::Palette(index, color) => {
                if let Some(place) = self.palette.get_mut(usize::from(index)) {
                    *place = Some(color);
                }
            }
            Answer::End => return false,
        }
        true
    }

    /// The same terminal, used as if it could nothing of its own.
    pub fn plain(self) -> Features {
        Features {
            keyboard: false,
            synchronized: false,
            rich: false,
            ..self
        }
    }

    /// It is omniterm, for which everything here is made.
    pub fn is_omniterm(&self) -> bool {
        let name = self.name.as_deref().unwrap_or_default();
        name.split(' ').next() == Some("omniterm")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Decoder, Event};
    use omni_term::terminal::{Colors, Size, Terminal};

    #[test]
    fn omniterm_answers_everything_it_is_asked() {
        let size = Size {
            columns: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        let base = std::array::from_fn(|i| Rgb(i as u8, 0, 0));
        let colors = Colors::new(base, Rgb(1, 1, 1), Rgb(2, 2, 2), Rgb(3, 3, 3));
        let mut terminal = Terminal::new(size, 0, colors);
        terminal.feed(Features::questions().as_bytes());
        let mut features = Features::default();
        let mut more = vec![];
        for event in Decoder::default().feed(&terminal.take_replies()) {
            let Event::Answer(answer) = event else {
                panic!("{event:?} is not an answer");
            };
            more.push(features.hear(answer));
        }
        assert_eq!(more.pop(), Some(false));
        assert!(more.iter().all(|more| *more));
        assert!(features.is_omniterm(), "{:?}", features.name);
        assert!(features.keyboard && features.synchronized && features.rich);
        assert_eq!(features.colors[1], Some(Rgb(2, 2, 2)));
        assert_eq!(features.palette[15], Some(Rgb(15, 0, 0)));
        // and nothing of the questions is seen on the screen
        assert_eq!(terminal.text((0, 0), (23, 79)).trim(), "");
    }

    #[test]
    fn another_terminal_is_not_taken_for_omniterm() {
        for name in ["", "tmux 3.5a", "omnitermite 1", "kitty(0.40) omniterm"] {
            let mut features = Features::default();
            features.hear(Answer::Name(name.into()));
            assert!(!features.is_omniterm(), "{name}");
        }
    }
}
