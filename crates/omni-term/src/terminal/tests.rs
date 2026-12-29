use super::*;

fn colors() -> Colors {
    let base = [Rgb(1, 2, 3); 16];
    Colors::new(base, Rgb(200, 200, 200), Rgb(30, 30, 46), Rgb(255, 0, 0))
}

fn size(columns: usize, rows: usize) -> Size {
    Size {
        columns,
        rows,
        cell_width: 8,
        cell_height: 16,
    }
}

fn terminal(columns: usize, rows: usize) -> Terminal {
    Terminal::new(size(columns, rows), 100, colors())
}

fn fed(columns: usize, rows: usize, text: &str) -> Terminal {
    let mut t = terminal(columns, rows);
    t.feed(text.as_bytes());
    t
}

/// The screen as text; what is blank at the end of a line is left out.
fn screen(t: &Terminal) -> Vec<String> {
    (0..t.size().rows)
        .map(|y| {
            let mut out = String::new();
            let row = t.grid().row(y);
            t.row_text(row, 0, row.used(), &mut out);
            out.trim_end().to_string()
        })
        .collect()
}

fn history(t: &Terminal) -> Vec<String> {
    let grid = t.grid();
    (grid.first_line()..grid.screen_line())
        .map(|n| t.text((n, 0), (n, 1000)))
        .collect()
}

fn at(t: &Terminal) -> (usize, usize) {
    (t.cursor().x, t.cursor().y)
}

#[test]
fn a_line_wraps_only_when_the_next_character_comes() {
    let mut t = fed(5, 3, "abcde");
    assert_eq!(screen(&t), ["abcde", "", ""]);
    assert_eq!(at(&t), (4, 0));
    t.feed(b"\r\n");
    assert_eq!(at(&t), (0, 1), "a full line and a newline are one line");
    t.feed(b"abcdefg");
    assert_eq!(screen(&t), ["abcde", "abcde", "fg"]);
    assert!(t.grid().row(1).wrapped);
    assert!(!t.grid().row(0).wrapped);
    let t = fed(5, 2, "\x1b[?7labcdefgh");
    assert_eq!(screen(&t), ["abcdh", ""]);
}

#[test]
fn text_scrolls_into_the_history() {
    let t = fed(10, 3, "1\r\n2\r\n3\r\n4\r\n5");
    assert_eq!(screen(&t), ["3", "4", "5"]);
    assert_eq!(history(&t), ["1", "2"]);
}

#[test]
fn the_history_has_an_end_and_lines_keep_their_numbers() {
    let mut t = Terminal::new(size(10, 2), 3, colors());
    for i in 0..10 {
        t.feed(format!("{i}\r\n").as_bytes());
    }
    assert_eq!(screen(&t), ["9", ""]);
    assert_eq!(history(&t), ["6", "7", "8"]);
    assert_eq!(t.grid().first_line(), 6);
    assert_eq!(t.text((7, 0), (7, 9)), "7");
}

#[test]
fn margins_scroll_only_between_them() {
    let mut t = fed(5, 4, "1\r\n2\r\n3\r\n4\x1b[2;3r\x1b[3;1H\n");
    assert_eq!(screen(&t), ["1", "3", "", "4"]);
    assert!(history(&t).is_empty());
    t.feed(b"\x1b[2;1H\x1bM");
    assert_eq!(screen(&t), ["1", "", "3", "4"]);
    // a region at the top feeds the history, and what is below stays
    let t = fed(5, 4, "1\r\n2\r\n3\r\n4\x1b[1;3r\x1b[3;1H\n");
    assert_eq!(screen(&t), ["2", "3", "", "4"]);
    assert_eq!(history(&t), ["1"]);
}

#[test]
fn lines_and_characters_are_inserted_and_deleted() {
    let mut t = fed(5, 3, "1\r\n2\r\n3\x1b[1;1H\x1b[M");
    assert_eq!(screen(&t), ["2", "3", ""]);
    assert!(history(&t).is_empty(), "a deleted line is not history");
    t.feed(b"\x1b[2L");
    assert_eq!(screen(&t), ["", "", "2"]);
    let mut t = fed(6, 1, "abcdef\x1b[1;3H\x1b[2P");
    assert_eq!(screen(&t), ["abef"]);
    t.feed(b"\x1b[3@");
    assert_eq!(screen(&t), ["ab   e"]);
    let t = fed(6, 1, "abcdef\x1b[1;2H\x1b[2X");
    assert_eq!(screen(&t), ["a  def"]);
    let t = fed(6, 1, "abc\r\x1b[4hxy");
    assert_eq!(screen(&t), ["xyabc"]);
}

#[test]
fn erasing_leaves_the_background() {
    let t = fed(4, 2, "\x1b[41mab\x1b[K");
    let style = *t.style(t.grid().row(0).get(3).style);
    assert_eq!(style.background, Color::Indexed(1));
    assert_eq!(t.grid().row(1).cells(), []);
    let t = fed(4, 2, "abcd\x1b[41m\r\n\r\n");
    let style = *t.style(t.grid().row(1).get(0).style);
    assert_eq!(style.background, Color::Indexed(1));
}

#[test]
fn a_wide_character_is_never_halved() {
    let t = fed(6, 1, "漢字");
    assert_eq!(at(&t), (4, 0));
    let t = fed(6, 1, "漢字\x1b[1;2Hx");
    assert_eq!(screen(&t), [" x字"]);
    let t = fed(6, 1, "漢字\x1b[1;1Hx");
    assert_eq!(screen(&t), ["x 字"]);
    let t = fed(6, 1, "漢字\x1b[1;2H\x1b[P");
    assert_eq!(screen(&t), [" 字"]);
    // it does not fit at the end of a line and goes to the next one
    let t = fed(3, 2, "ab漢");
    assert_eq!(screen(&t), ["ab", "漢"]);
    assert!(t.grid().row(0).wrapped);
}

#[test]
fn characters_of_several_code_points_take_one_place() {
    let cases = [
        ("e\u{301}", 1),     // an accent
        ("👩\u{200d}💻", 2), // joined with ZWJ
        ("🇩🇪", 2),           // a flag
        ("👍🏽", 2),           // a skin tone
        ("❤\u{fe0f}", 2),    // a picture by request
        ("1\u{fe0f}\u{20e3}", 2),
    ];
    for (text, width) in cases {
        let t = fed(10, 1, &format!("{text}|"));
        assert_eq!(screen(&t), [format!("{text}|")], "{text}");
        assert_eq!(at(&t), (width + 1, 0), "{text}");
    }
    let t = fed(10, 1, "🇩🇪🇫🇷");
    assert_eq!(at(&t), (4, 0), "two flags are two characters");
    let t = fed(10, 1, "\u{301}a");
    assert_eq!(screen(&t), ["a"]);
}

#[test]
fn an_endless_character_stops_growing() {
    let t = fed(10, 1, &format!("a{}b", "\u{301}".repeat(10_000)));
    assert_eq!(at(&t), (2, 0));
    assert!(screen(&t)[0].chars().count() <= MAX_CLUSTER + 1);
}

#[test]
fn the_alternate_screen_leaves_the_main_one_alone() {
    let mut t = fed(10, 2, "main\x1b[?1049h\x1b[Halt\r\n\r\n\r\n");
    assert!(t.is_alternate());
    assert!(history(&t).is_empty());
    t.feed(b"\x1b[?1049l");
    assert_eq!(screen(&t), ["main", ""]);
    assert_eq!(at(&t), (4, 0));
}

#[test]
fn a_new_width_breaks_lines_anew() {
    let mut t = fed(6, 3, "abcdefgh\r\nxy");
    assert_eq!(screen(&t), ["abcdef", "gh", "xy"]);
    t.resize(size(4, 3));
    assert_eq!(screen(&t), ["abcd", "efgh", "xy"]);
    assert_eq!(at(&t), (2, 2));
    t.resize(size(3, 3));
    assert_eq!(history(&t), ["abc"]);
    assert_eq!(screen(&t), ["def", "gh", "xy"]);
    t.resize(size(20, 3));
    assert_eq!(screen(&t), ["abcdefgh", "xy", ""]);
    assert_eq!(at(&t), (2, 1));
    t.feed(b"!");
    assert_eq!(screen(&t), ["abcdefgh", "xy!", ""]);
}

#[test]
fn a_new_height_keeps_the_text() {
    let mut t = fed(5, 4, "1\r\n2");
    t.resize(size(5, 2));
    assert_eq!(screen(&t), ["1", "2"], "blank lines go first");
    assert!(history(&t).is_empty());
    t.resize(size(5, 1));
    assert_eq!(screen(&t), ["2"]);
    assert_eq!(at(&t), (1, 0));
    t.resize(size(5, 3));
    assert_eq!(screen(&t), ["1", "2", ""]);
    assert_eq!(at(&t), (1, 1));
}

#[test]
fn a_wide_character_survives_new_widths() {
    let mut t = fed(8, 2, "a漢字b");
    for columns in [2, 3, 4, 5, 8] {
        t.resize(size(columns, 2));
    }
    assert_eq!(
        t.text((t.grid().first_line(), 0), (100, 0)).trim_end(),
        "a漢字b"
    );
}

#[test]
fn questions_are_answered_in_order() {
    let mut t = fed(
        10,
        5,
        "ab\x1b[?2026$p\x1b[?9999$p\x1b[6n\x1b]11;?\x07\x1b[16t\x1b[c",
    );
    let text = String::from_utf8(t.take_replies()).unwrap();
    assert_eq!(
        text,
        "\x1b[?2026;2$y\x1b[?9999;0$y\x1b[1;3R\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\\x1b[6;16;8t\x1b[?62;22c"
    );
    assert!(t.take_replies().is_empty());
}

#[test]
fn nothing_a_program_wrote_comes_back() {
    // the title, the clipboard and settings are the classic ways in
    let mut t = fed(
        20,
        5,
        "\x1b]2;evil\x07\x1b[21t\x1b]52;c;ZXZpbA==\x07\x1b]52;c;?\x07\x1bP$qevil\x1b\\\x1bP+qevil\x1b\\",
    );
    let replies = String::from_utf8(t.take_replies()).unwrap();
    assert!(!replies.contains("evil"), "{replies:?}");
    let events = t.take_events();
    assert_eq!(
        events,
        [
            Event::Title,
            Event::Copy {
                text: "evil".into(),
                primary: false
            }
        ]
    );
}

#[test]
fn colours_change_and_come_back() {
    let mut t = fed(5, 1, "\x1b]4;1;#ff0000\x07\x1b]11;rgb:ffff/0/80\x07");
    assert_eq!(t.colors().palette[1], Rgb(255, 0, 0));
    assert_eq!(t.colors().background, Rgb(255, 0, 128));
    t.feed(b"\x1b]104\x07\x1b]111\x07");
    assert_eq!(*t.colors(), colors());
}

#[test]
fn line_drawing() {
    let t = fed(10, 1, "\x1b(0lqk\x1b(Bq");
    assert_eq!(screen(&t), ["┌─┐q"]);
}

#[test]
fn styles_no_cell_uses_are_forgotten() {
    let mut t = terminal(10, 2);
    let mut n = 0u32;
    for _ in 0..100_000 {
        n += 1;
        let [_, r, g, b] = n.to_be_bytes();
        t.feed(format!("\r\x1b[38;2;{r};{g};{b}mx").as_bytes());
    }
    assert!(t.state.styles.marks().len() <= 1 << 15);
    let [_, r, g, b] = n.to_be_bytes();
    let style = t.style(t.grid().row(0).get(0).style);
    assert_eq!(style.foreground, Color::Rgb(Rgb(r, g, b)));
}

/// Nonsense of every kind must not panic. The numbers are random but the same
/// in every run.
#[test]
fn any_bytes_are_survived() {
    let pieces: [&[u8]; 24] = [
        b"\x1b[",
        b"\x1b]",
        b"\x1bP",
        b"\x1b_",
        b"\x1b\\",
        b";",
        b":",
        b"?",
        b"9999",
        b"0",
        b"3",
        b"H",
        b"r",
        b"L",
        b"M",
        b"@",
        b"P",
        b"X",
        b"h",
        b"1049",
        "漢".as_bytes(),
        "👩\u{200d}💻".as_bytes(),
        b"\r\n",
        b"text",
    ];
    let mut seed = 1u64;
    let mut random = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    let mut t = terminal(7, 4);
    for _ in 0..200_000 {
        match random(40) {
            0 => t.resize(size(1 + random(12), random(7))),
            1 => t.feed(&[random(256) as u8]),
            2 => t.feed(&[0x1b, b'[', b'A' + random(58) as u8]),
            _ => t.feed(pieces[random(pieces.len())]),
        }
        let (p, s) = (t.cursor(), t.size());
        assert!(p.x < s.columns && p.y < s.rows);
        assert!(t.grid().row(s.rows - 1).cells().len() <= s.columns);
    }
    t.take_replies();
}

#[test]
fn each_screen_has_a_keyboard_of_its_own() {
    let mut t = terminal(10, 3);
    let flags = |t: &Terminal| t.modes().keyboard.bits();
    t.feed(b"\x1b[?u");
    assert_eq!(t.take_replies(), b"\x1b[?0u");
    t.feed(b"\x1b[=1u\x1b[>5u");
    assert_eq!(flags(&t), 5);
    t.feed(b"\x1b[?1049h");
    assert_eq!(flags(&t), 0, "the shell's wishes are not the editor's");
    t.feed(b"\x1b[>31u\x1b[=2;3u\x1b[?u");
    assert_eq!(t.take_replies(), b"\x1b[?29u");
    t.feed(b"\x1b[=2;2u");
    assert_eq!(flags(&t), 31);
    t.feed(b"\x1b[<u\x1b[?1049l");
    assert_eq!(flags(&t), 5);
    t.feed(b"\x1b[<u");
    assert_eq!(flags(&t), 1);
    // more than there are
    t.feed(b"\x1b[<65535u");
    assert_eq!(flags(&t), 0);
    // and no end of them
    t.feed("\x1b[>3u".repeat(100_000).as_bytes());
    t.feed(b"\x1b[<32u");
    assert_eq!(flags(&t), 3);
    t.feed(b"\x1b[<u");
    assert_eq!(flags(&t), 0);
    t.feed(b"\x1b[>3u\x1bc");
    assert_eq!(flags(&t), 0, "a reset resets it too");
}

#[test]
fn every_reversal_of_the_screen_is_a_new_one() {
    let mut t = fed(5, 2, "\x1b[?5h");
    assert_eq!((t.modes().reverse_screen, t.reversals()), (true, 1));
    // what vi sends for two mistakes in a row
    t.feed(b"\x1b[?5l\x1b[?5h");
    assert_eq!((t.modes().reverse_screen, t.reversals()), (true, 2));
    t.feed(b"\x1b[?5l");
    assert!(!t.modes().reverse_screen);
}

#[test]
fn a_program_puts_the_title_aside_and_back() {
    let mut t = fed(20, 5, "\x1b]2;shell\x07\x1b[22;2t\x1b]2;editor\x07");
    assert_eq!(t.title(), "editor");
    t.take_events();
    t.feed(b"\x1b[23;2t");
    assert_eq!(t.take_events(), [Event::Title]);
    assert_eq!(t.title(), "shell");
    // there is nothing more to come back to
    t.feed(b"\x1b[23;2t");
    assert_eq!(t.title(), "shell");
}
