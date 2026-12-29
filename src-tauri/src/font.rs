/// Embedded 5x7 bitmap font for the tray icon — no font file dependency.
/// Each glyph is 7 rows of 5 chars ('1' = pixel on).

const GLYPHS: &[(&str, [&str; 7])] = &[
    ("0", ["01110","10001","10011","10101","11001","10001","01110"]),
    ("1", ["00100","01100","00100","00100","00100","00100","01110"]),
    ("2", ["01110","10001","00001","00010","00100","01000","11111"]),
    ("3", ["11111","00010","00100","00010","00001","10001","01110"]),
    ("4", ["00010","00110","01010","10010","11111","00010","00010"]),
    ("5", ["11111","10000","11110","00001","00001","10001","01110"]),
    ("6", ["00110","01000","10000","11110","10001","10001","01110"]),
    ("7", ["11111","00001","00010","00100","01000","01000","01000"]),
    ("8", ["01110","10001","10001","01110","10001","10001","01110"]),
    ("9", ["01110","10001","10001","01111","00001","00010","01100"]),
    (".", ["00000","00000","00000","00000","00000","00110","00110"]),
    ("%", ["11001","11010","00010","00100","01000","01011","10011"]),
    ("-", ["00000","00000","00000","01110","00000","00000","00000"]),
    ("Z", ["11111","10000","01000","00100","00010","00001","11111"]),
    ("D", ["11110","10001","10001","10001","10001","10001","11110"]),
    ("S", ["01111","10000","10000","01110","00001","00001","11110"]),
    ("W", ["10001","10001","10001","10101","10101","11011","10001"]),
    ("A", ["01110","10001","10001","11111","10001","10001","10001"]),
    ("C", ["01110","10001","10000","10000","10000","10001","01110"]),
    ("K", ["10001","10010","10100","11000","10100","10010","10001"]),
    ("¥", ["10001","10001","01010","00100","11111","00100","11111"]),
    ("I", ["01110","00100","00100","00100","00100","00100","01110"]),
    ("?", ["01110","10001","00001","00110","00100","00000","00100"]),
    (" ", ["00000","00000","00000","00000","00000","00000","00000"]),
];

const GLYPH_W: usize = 5;
const GLYPH_H: usize = 7;
const GLYPH_ADV: usize = GLYPH_W + 1; // 1px spacing between chars

fn glyph_rows(c: char) -> [&'static str; 7] {
    let s = c.to_string();
    for (ch, rows) in GLYPHS {
        if *ch == s {
            return rows.map(|r| r);
        }
    }
    GLYPHS.last().map(|(_, r)| r.map(|x| x)).unwrap() // blank fallback
}

/// Render text into an RGBA buffer (transparent background).
/// `scale` = pixel size per font pixel. Returns (rgba, width, height).
pub fn render_text_rgba(text: &str, scale: usize, r: u8, g: u8, b: u8) -> (Vec<u8>, u32, u32) {
    let chars: Vec<char> = text.chars().collect();
    let width_px = if chars.is_empty() {
        GLYPH_ADV
    } else {
        chars.len() * GLYPH_ADV - 1
    };
    let w = (width_px * scale) as u32;
    let h = (GLYPH_H * scale) as u32;
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];

    for (ci, c) in chars.iter().enumerate() {
        let rows = glyph_rows(*c);
        for (ry, row) in rows.iter().enumerate() {
            for (rx, bit) in row.chars().enumerate() {
                if bit == '1' {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let x = (ci * GLYPH_ADV + rx) * scale + sx;
                            let y = ry * scale + sy;
                            let off = (y * w as usize + x) * 4;
                            rgba[off] = r;
                            rgba[off + 1] = g;
                            rgba[off + 2] = b;
                            rgba[off + 3] = 255;
                        }
                    }
                }
            }
        }
    }
    (rgba, w, h)
}
