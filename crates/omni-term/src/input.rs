//! What is pasted, as bytes for the program. For keys see [`crate::keys`].

use crate::terminal::Modes;

/// Pasted text. It may come from anywhere, so it must not be able to press
/// keys: control characters go, and with them the end of the bracket.
pub fn paste(text: &str, modes: Modes) -> Vec<u8> {
    let text = text.replace("\r\n", "\n");
    let clean = text
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control());
    if modes.bracketed_paste {
        format!("\x1b[200~{}\x1b[201~", clean.collect::<String>()).into_bytes()
    } else {
        // a program that knows no brackets expects the Enter key
        let typed = clean.map(|c| if c == '\n' { '\r' } else { c });
        typed.collect::<String>().into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_cannot_press_keys() {
        let mut modes = Modes::default();
        assert_eq!(paste("ls\r\npwd\n", modes), b"ls\rpwd\r");
        modes.bracketed_paste = true;
        let evil = "a\x1b[201~\nrm -rf ~\n\u{9b}201~\x03";
        let sent = String::from_utf8(paste(evil, modes)).unwrap();
        assert_eq!(sent, "\x1b[200~a[201~\nrm -rf ~\n201~\x1b[201~");
    }
}
