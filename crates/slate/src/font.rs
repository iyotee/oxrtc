//! The slate's bitmap font: drawn for this project, not taken from any other.
//!
//! A cell is [`CELL_W`] x [`CELL_H`] = 7 x 9 pixels. The letters are 5 wide
//! (columns 1 to 5, one blank column each side) and sit on this grid, rows
//! counted from the top of the cell:
//!
//! ```text
//! rows 0-1   accents (a capital's, and a small letter's, above its body)
//! rows 2-7   capitals and tall small letters (b d f h k l t), 6 high
//! rows 3-7   the other small letters, 5 high
//! row  8     the tail of g j p q y, the cedilla, the comma
//! ```
//!
//! Printable ASCII (U+0020 to U+007E) and the letters of Latin-1 (U+00C0 to
//! U+00FF) are drawn, with a few signs (`¡ ¿ ° · « » ± µ × ÷`); typographic
//! quotes and dashes map to their ASCII look-alikes; every other character is
//! drawn as `?`. An accented letter is its base letter with the mark of 2 rows
//! drawn above it, so every accent is the same on every letter.
//!
//! A glyph is returned as 9 rows of 7 bits, bit 6 being the cell's left
//! column; the canvas scales it by a whole number.

/// Width of a cell, in pixels.
pub const CELL_W: usize = 7;

/// Height of a cell, in pixels.
pub const CELL_H: usize = 9;

/// A glyph: 9 rows, 7 bits each, bit 6 the left column.
pub type Glyph = [u8; CELL_H];

/// The 7 rows (rows 2 to 8 of the cell) of one letter, 5 bits each, bit 4 the
/// left column of the letter.
type Body = [u8; 7];

/// Printable ASCII, U+0020 to U+007E, the 7 body rows of each.
const ASCII: [Body; 95] = [
    [0, 0, 0, 0, 0, 0, 0],                                           // space
    [0b00100, 0b00100, 0b00100, 0b00100, 0, 0b00100, 0],             // !
    [0b01010, 0b01010, 0, 0, 0, 0, 0],                               // "
    [0b01010, 0b11111, 0b01010, 0b01010, 0b11111, 0b01010, 0],       // #
    [0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100], // $
    [0b11001, 0b11010, 0b00010, 0b00100, 0b01011, 0b10011, 0],       // %
    [0b01100, 0b10010, 0b01100, 0b10100, 0b10010, 0b01101, 0],       // &
    [0b00100, 0b00100, 0b01000, 0, 0, 0, 0],                         // '
    [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010], // (
    [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000], // )
    [0, 0b00100, 0b10101, 0b01110, 0b10101, 0b00100, 0],             // *
    [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],             // +
    [0, 0, 0, 0, 0, 0b00100, 0b01000],                               // ,
    [0, 0, 0, 0b11111, 0, 0, 0],                                     // -
    [0, 0, 0, 0, 0, 0b00100, 0],                                     // .
    [0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b10000, 0],       // /
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b01110, 0],       // 0
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b01110, 0],       // 1
    [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b11111, 0],       // 2
    [0b11110, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110, 0],       // 3
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0],       // 4
    [0b11111, 0b10000, 0b11110, 0b00001, 0b10001, 0b01110, 0],       // 5
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b01110, 0],       // 6
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0],       // 7
    [0b01110, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110, 0],       // 8
    [0b01110, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100, 0],       // 9
    [0, 0b00100, 0, 0, 0b00100, 0, 0],                               // :
    [0, 0, 0b00100, 0, 0b00100, 0b00100, 0b01000],                   // ;
    [0, 0b00010, 0b00100, 0b01000, 0b00100, 0b00010, 0],             // <
    [0, 0, 0b11111, 0, 0b11111, 0, 0],                               // =
    [0, 0b01000, 0b00100, 0b00010, 0b00100, 0b01000, 0],             // >
    [0b01110, 0b10001, 0b00010, 0b00100, 0, 0b00100, 0],             // ?
    [0b01110, 0b10001, 0b10111, 0b10101, 0b10110, 0b01110, 0],       // @
    [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0],       // A
    [0b11110, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110, 0],       // B
    [0b01110, 0b10001, 0b10000, 0b10000, 0b10001, 0b01110, 0],       // C
    [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110, 0],       // D
    [0b11111, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111, 0],       // E
    [0b11111, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000, 0],       // F
    [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b01110, 0],       // G
    [0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001, 0],       // H
    [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110, 0],       // I
    [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100, 0],       // J
    [0b10001, 0b10010, 0b11100, 0b10010, 0b10001, 0b10001, 0],       // K
    [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111, 0],       // L
    [0b10001, 0b11011, 0b10101, 0b10001, 0b10001, 0b10001, 0],       // M
    [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0],       // N
    [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110, 0],       // O
    [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0],       // P
    [0b01110, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101, 0],       // Q
    [0b11110, 0b10001, 0b10001, 0b11110, 0b10010, 0b10001, 0],       // R
    [0b01111, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110, 0],       // S
    [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0],       // T
    [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110, 0],       // U
    [0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100, 0],       // V
    [0b10001, 0b10001, 0b10001, 0b10101, 0b11011, 0b10001, 0],       // W
    [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0],       // X
    [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0],       // Y
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111, 0],       // Z
    [0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110], // [
    [0b10000, 0b01000, 0b00100, 0b00100, 0b00010, 0b00001, 0],       // backslash
    [0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110], // ]
    [0b00100, 0b01010, 0b10001, 0, 0, 0, 0],                         // ^
    [0, 0, 0, 0, 0, 0, 0b11111],                                     // _
    [0b01000, 0b00100, 0, 0, 0, 0, 0],                               // `
    [0, 0b01110, 0b00001, 0b01111, 0b10001, 0b01111, 0],             // a
    [0b10000, 0b10110, 0b11001, 0b10001, 0b11001, 0b10110, 0],       // b
    [0, 0b01110, 0b10001, 0b10000, 0b10001, 0b01110, 0],             // c
    [0b00001, 0b01101, 0b10011, 0b10001, 0b10011, 0b01101, 0],       // d
    [0, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110, 0],             // e
    [0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0],       // f
    [0, 0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b01110],       // g
    [0b10000, 0b10000, 0b10110, 0b11001, 0b10001, 0b10001, 0],       // h
    [0b00100, 0, 0b01100, 0b00100, 0b00100, 0b01110, 0],             // i
    [0b00010, 0, 0b00110, 0b00010, 0b00010, 0b00010, 0b01100],       // j
    [0b10000, 0b10000, 0b10010, 0b10100, 0b11000, 0b10010, 0],       // k
    [0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110, 0],       // l
    [0, 0b11010, 0b10101, 0b10101, 0b10101, 0b10101, 0],             // m
    [0, 0b10110, 0b11001, 0b10001, 0b10001, 0b10001, 0],             // n
    [0, 0b01110, 0b10001, 0b10001, 0b10001, 0b01110, 0],             // o
    [0, 0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000],       // p
    [0, 0b01111, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001],       // q
    [0, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000, 0],             // r
    [0, 0b01111, 0b10000, 0b01110, 0b00001, 0b11110, 0],             // s
    [0b01000, 0b11100, 0b01000, 0b01000, 0b01001, 0b00110, 0],       // t
    [0, 0b10001, 0b10001, 0b10001, 0b10011, 0b01101, 0],             // u
    [0, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100, 0],             // v
    [0, 0b10001, 0b10001, 0b10101, 0b10101, 0b01010, 0],             // w
    [0, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0],             // x
    [0, 0b10001, 0b10001, 0b10001, 0b01111, 0b00001, 0b01110],       // y
    [0, 0b11111, 0b00010, 0b00100, 0b01000, 0b11111, 0],             // z
    [0b00110, 0b00100, 0b00100, 0b01000, 0b00100, 0b00100, 0b00110], // {
    [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100], // |
    [0b01100, 0b00100, 0b00100, 0b00010, 0b00100, 0b00100, 0b01100], // }
    [0, 0b01000, 0b10101, 0b00010, 0, 0, 0],                         // ~
];

/// An accent: the two rows above a letter (rows 0 and 1 of the cell).
type Mark = [u8; 2];

const GRAVE: Mark = [0b01000, 0b00100];
const ACUTE: Mark = [0b00010, 0b00100];
const CIRCUMFLEX: Mark = [0b00100, 0b01010];
const TILDE: Mark = [0b01101, 0b10010];
const DIAERESIS: Mark = [0b01010, 0];
const RING: Mark = [0b01110, 0b01010];

/// The diagonal of the barred O, over its six rows.
const SLASH_CAP: Body = [0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b10000, 0];
/// The same over a small letter's five rows.
const SLASH_SMALL: Body = [0, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0];

/// Letters of Latin-1 that are neither ASCII nor a base letter plus a mark.
fn own_body(c: char) -> Option<Body> {
    Some(match c {
        'Æ' => [0b01111, 0b10100, 0b10100, 0b11110, 0b10100, 0b10111, 0],
        'æ' => [0, 0b11010, 0b00101, 0b01111, 0b10100, 0b01111, 0],
        'Ð' => [0b01110, 0b01001, 0b11101, 0b01001, 0b01001, 0b01110, 0],
        'ð' => [0b00110, 0b00001, 0b01111, 0b10001, 0b10001, 0b01110, 0],
        'Þ' => [0b10000, 0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0],
        'þ' => [0b10000, 0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000],
        'ß' => [0b01100, 0b10010, 0b10110, 0b10001, 0b10001, 0b10110, 0],
        '×' => [0, 0, 0b01010, 0b00100, 0b01010, 0, 0],
        '÷' => [0, 0b00100, 0, 0b11111, 0, 0b00100, 0],
        '¡' => [0, 0b00100, 0, 0b00100, 0b00100, 0b00100, 0],
        '¿' => [0, 0b00100, 0, 0b00100, 0b01000, 0b10001, 0b01110],
        '°' => [0b01100, 0b10010, 0b01100, 0, 0, 0, 0],
        '·' => [0, 0, 0, 0b00100, 0, 0, 0],
        '«' => [0, 0b00101, 0b01010, 0b10100, 0b01010, 0b00101, 0],
        '»' => [0, 0b10100, 0b01010, 0b00101, 0b01010, 0b10100, 0],
        '±' => [0, 0b00100, 0b11111, 0b00100, 0, 0b11111, 0],
        'µ' => [0, 0b10001, 0b10001, 0b10001, 0b10011, 0b11101, 0b10000],
        _ => return None,
    })
}

/// A Latin-1 letter as a base letter and the mark over it, `None` for any
/// other character. The base `ı` of the small `ì í î ï` is the small i without
/// its dot (the mark replaces it).
fn accented(c: char) -> Option<(char, Mark)> {
    Some(match c {
        'À' => ('A', GRAVE),
        'Á' => ('A', ACUTE),
        'Â' => ('A', CIRCUMFLEX),
        'Ã' => ('A', TILDE),
        'Ä' => ('A', DIAERESIS),
        'Å' => ('A', RING),
        'È' => ('E', GRAVE),
        'É' => ('E', ACUTE),
        'Ê' => ('E', CIRCUMFLEX),
        'Ë' => ('E', DIAERESIS),
        'Ì' => ('I', GRAVE),
        'Í' => ('I', ACUTE),
        'Î' => ('I', CIRCUMFLEX),
        'Ï' => ('I', DIAERESIS),
        'Ñ' => ('N', TILDE),
        'Ò' => ('O', GRAVE),
        'Ó' => ('O', ACUTE),
        'Ô' => ('O', CIRCUMFLEX),
        'Õ' => ('O', TILDE),
        'Ö' => ('O', DIAERESIS),
        'Ù' => ('U', GRAVE),
        'Ú' => ('U', ACUTE),
        'Û' => ('U', CIRCUMFLEX),
        'Ü' => ('U', DIAERESIS),
        'Ý' => ('Y', ACUTE),
        'à' => ('a', GRAVE),
        'á' => ('a', ACUTE),
        'â' => ('a', CIRCUMFLEX),
        'ã' => ('a', TILDE),
        'ä' => ('a', DIAERESIS),
        'å' => ('a', RING),
        'è' => ('e', GRAVE),
        'é' => ('e', ACUTE),
        'ê' => ('e', CIRCUMFLEX),
        'ë' => ('e', DIAERESIS),
        'ì' => ('ı', GRAVE),
        'í' => ('ı', ACUTE),
        'î' => ('ı', CIRCUMFLEX),
        'ï' => ('ı', DIAERESIS),
        'ñ' => ('n', TILDE),
        'ò' => ('o', GRAVE),
        'ó' => ('o', ACUTE),
        'ô' => ('o', CIRCUMFLEX),
        'õ' => ('o', TILDE),
        'ö' => ('o', DIAERESIS),
        'ù' => ('u', GRAVE),
        'ú' => ('u', ACUTE),
        'û' => ('u', CIRCUMFLEX),
        'ü' => ('u', DIAERESIS),
        'ý' => ('y', ACUTE),
        'ÿ' => ('y', DIAERESIS),
        _ => return None,
    })
}

/// The 7 body rows of `c`, with no mark: ASCII, the dotless i, or one of the
/// letters drawn on their own.
fn body(c: char) -> Option<Body> {
    if c == 'ı' {
        let mut dotless = *ASCII.get(usize::from(b'i' - b' '))?;
        if let Some(row) = dotless.first_mut() {
            *row = 0;
        }
        return Some(dotless);
    }
    if let Some(ascii) = u32::from(c).checked_sub(0x20).and_then(|i| usize::try_from(i).ok()).filter(|i| *i < 95) {
        return ASCII.get(ascii).copied();
    }
    own_body(c)
}

/// What a typographic character looks like in this font: curly quotes and
/// dashes become their ASCII neighbours, the no-break space a space.
fn plain(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{2032}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{2033}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' => ' ',
        c => c,
    }
}

/// The cell of `c` as 9 rows of 7 bits (bit 6 the left column); `?` for a
/// character the font does not draw.
pub fn glyph(c: char) -> Glyph {
    let c = plain(c);
    draw(c).or_else(|| draw('?')).unwrap_or([0; CELL_H])
}

/// Whether the font draws `c` itself (after the typographic mapping), rather
/// than as `?`.
pub fn draws(c: char) -> bool {
    draw(plain(c)).is_some()
}

fn draw(c: char) -> Option<Glyph> {
    let (base, mark) = match accented(c) {
        Some((base, mark)) => (base, Some(mark)),
        None => (c, None),
    };
    let rows = match c {
        'Ç' | 'ç' => with_tail(if c == 'Ç' { 'C' } else { 'c' })?,
        'Ø' => or_rows(body('O')?, SLASH_CAP),
        'ø' => or_rows(body('o')?, SLASH_SMALL),
        _ => body(base)?,
    };
    let mut cell = [0u8; CELL_H];
    for (dst, src) in cell.iter_mut().skip(2).zip(rows.iter()) {
        *dst = src << 1;
    }
    if let Some(mark) = mark {
        for (dst, src) in cell.iter_mut().zip(mark.iter()) {
            *dst = src << 1;
        }
    }
    Some(cell)
}

/// `C` or `c` with the cedilla on the last row.
fn with_tail(base: char) -> Option<Body> {
    let mut rows = body(base)?;
    if let Some(last) = rows.last_mut() {
        *last = 0b00110;
    }
    Some(rows)
}

fn or_rows(mut a: Body, b: Body) -> Body {
    for (x, y) in a.iter_mut().zip(b.iter()) {
        *x |= y;
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(c: char) -> String {
        glyph(c)
            .iter()
            .map(|row| {
                (0..CELL_W).map(|x| if row >> (CELL_W - 1 - x) & 1 == 1 { '#' } else { '.' }).collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn drawn() -> Vec<char> {
        let mut all: Vec<char> = (0x21u8..=0x7E).map(char::from).collect();
        all.extend(('\u{C0}'..='\u{FF}').filter(|c| draws(*c)));
        all.extend(['¡', '¿', '°', '·', '«', '»', '±', 'µ']);
        all
    }

    #[test]
    fn a_capital_a_is_drawn_on_the_grid_as_designed() {
        assert_eq!(art('A'), ".......\n.......\n..###..\n.#...#.\n.#...#.\n.#####.\n.#...#.\n.#...#.\n.......");
    }

    #[test]
    fn an_accent_sits_on_rows_zero_and_one_and_leaves_the_letter_alone() {
        let plain_e = glyph('e');
        let acute = glyph('é');
        assert_eq!(acute.get(2..), plain_e.get(2..));
        assert_eq!(acute.get(..2), Some(&[ACUTE[0] << 1, ACUTE[1] << 1][..]));
        assert_eq!(glyph('Ç').get(8), Some(&(0b00110 << 1)));
        assert_ne!(glyph('i'), glyph('ï'));
    }

    #[test]
    fn every_drawn_character_is_distinct_and_inside_its_cell() {
        let all = drawn();
        assert!(all.len() > 160, "{}", all.len());
        for (i, a) in all.iter().enumerate() {
            let g = glyph(*a);
            assert!(g.iter().any(|row| *row != 0), "{a:?} is blank");
            assert!(g.iter().all(|row| row & 0b1000001 == 0), "{a:?} touches the blank columns");
            for b in all.iter().skip(i + 1) {
                assert_ne!(g, glyph(*b), "{a:?} and {b:?} are drawn alike");
            }
        }
    }

    #[test]
    fn what_the_font_does_not_draw_is_a_question_mark() {
        for c in ['€', '漢', '\u{1F600}', '\u{0}', '\u{7F}', '\u{9F}', '\u{A4}'] {
            assert_eq!(glyph(c), glyph('?'), "{c:?}");
            assert!(!draws(c));
        }
        assert_eq!(glyph(' '), [0; CELL_H]);
        assert_eq!(glyph('\u{A0}'), [0; CELL_H]);
    }

    #[test]
    fn typographic_quotes_and_dashes_look_like_their_ascii_neighbours() {
        assert_eq!(glyph('\u{2019}'), glyph('\''));
        assert_eq!(glyph('\u{201C}'), glyph('"'));
        assert_eq!(glyph('\u{2013}'), glyph('-'));
    }

    #[test]
    fn every_small_letter_keeps_the_baseline_and_the_tails_reach_row_eight() {
        for c in ('a'..='z').chain(['é', 'ü', 'ñ']) {
            let g = glyph(c);
            let tail = matches!(c, 'g' | 'j' | 'p' | 'q' | 'y');
            assert_eq!(g.get(8).is_some_and(|row| *row != 0), tail, "{c}");
            assert!(g.get(7).is_some_and(|row| *row != 0), "{c} has no ink on its baseline row");
        }
    }
}
