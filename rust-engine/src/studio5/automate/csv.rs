//! Tables in text files: comma, semicolon, tab or bar separated.
//!
//! The reader accepts UTF-8 with and without a byte order mark, UTF-16 in both byte orders and
//! Windows-1252, quoted cells with separators, quotes and line ends, and all three line ends.
//! Each message has the row and the column, counted from 1 as in a spreadsheet.

/// Largest table file in bytes.
pub const MAX_FILE: usize = 64 << 20;
pub const MAX_ROWS: usize = 100_000;
pub const MAX_COLUMNS: usize = 1000;
/// Largest number of cells in one table.
pub const MAX_CELLS: usize = 2_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

pub const ENCODINGS: &[&str] = &["auto", "utf-8", "utf-16le", "utf-16be", "windows-1252"];

impl Encoding {
    /// `None` is the automatic choice.
    pub fn parse(s: &str) -> Result<Option<Self>, String> {
        Ok(Some(match s.to_ascii_lowercase().as_str() {
            "auto" => return Ok(None),
            "utf-8" | "utf8" => Self::Utf8,
            "utf-16" | "utf-16le" | "utf16le" => Self::Utf16Le,
            "utf-16be" | "utf16be" => Self::Utf16Be,
            "windows-1252" | "latin1" | "iso-8859-1" => Self::Windows1252,
            _ => return Err(format!("`encoding` must be one of {}", ENCODINGS.join(", "))),
        }))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
            Self::Windows1252 => "windows-1252",
        }
    }
}

/// The characters 0x80 to 0x9F of Windows-1252. The five codes without a character keep their
/// control character, as in the browsers.
const WINDOWS_1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜',
    '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// Changes the bytes of a file into text. A byte order mark wins against `wanted`.
pub fn decode(bytes: &[u8], wanted: Option<Encoding>) -> Result<(String, Encoding, Vec<String>), String> {
    if bytes.len() > MAX_FILE {
        return Err(format!("The table file is larger than {} MB", MAX_FILE >> 20));
    }
    let mut notes = Vec::new();
    let (body, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        (rest, Encoding::Utf8)
    } else if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (rest, Encoding::Utf16Le)
    } else if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (rest, Encoding::Utf16Be)
    } else {
        (bytes, wanted.unwrap_or_else(|| guess(bytes)))
    };
    let text = match encoding {
        Encoding::Utf8 => match std::str::from_utf8(body) {
            Ok(t) => t.to_string(),
            Err(e) => {
                let line = body[..e.valid_up_to()].iter().filter(|b| **b == b'\n').count() + 1;
                return Err(format!("The file is not UTF-8 text. The first wrong byte is in line {line}."));
            }
        },
        Encoding::Utf16Le | Encoding::Utf16Be => {
            if body.len() % 2 != 0 {
                notes.push("The UTF-16 text has an odd number of bytes. The last byte is lost.".to_string());
            }
            let units = body
                .chunks_exact(2)
                .map(|p| if encoding == Encoding::Utf16Le { u16::from_le_bytes([p[0], p[1]]) } else { u16::from_be_bytes([p[0], p[1]]) });
            let mut wrong = 0usize;
            let text: String = char::decode_utf16(units)
                .map(|c| {
                    c.unwrap_or_else(|_| {
                        wrong += 1;
                        char::REPLACEMENT_CHARACTER
                    })
                })
                .collect();
            if wrong > 0 {
                notes.push(format!("{wrong} characters of the UTF-16 text are not valid"));
            }
            text
        }
        Encoding::Windows1252 => {
            if wanted.is_none() {
                notes.push("The file is not UTF-8, so it was read as Windows-1252".to_string());
            }
            body.iter().map(|&b| if (0x80..0xa0).contains(&b) { WINDOWS_1252[b as usize - 0x80] } else { b as char }).collect()
        }
    };
    if text.contains('\0') {
        return Err("The file has zero bytes. It is not a text table in this encoding.".into());
    }
    Ok((text, encoding, notes))
}

/// Without a byte order mark: many zero bytes at even or odd places mean UTF-16.
fn guess(bytes: &[u8]) -> Encoding {
    let head = &bytes[..bytes.len().min(4096)];
    let zeros = |odd: usize| head.iter().skip(odd).step_by(2).filter(|b| **b == 0).count();
    let half = head.len() / 2;
    if half >= 2 && bytes.len() % 2 == 0 {
        if zeros(1) * 10 > half * 4 && zeros(0) == 0 {
            return Encoding::Utf16Le;
        }
        if zeros(0) * 10 > half * 4 && zeros(1) == 0 {
            return Encoding::Utf16Be;
        }
    }
    if std::str::from_utf8(bytes).is_ok() { Encoding::Utf8 } else { Encoding::Windows1252 }
}

/// One row with its number in the table and its first line in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub row: usize,
    pub line: usize,
    pub cells: Vec<String>,
}

/// Reads the separator name of a parameter. `None` is the automatic choice.
pub fn separator(name: &str) -> Result<Option<char>, String> {
    Ok(Some(match name {
        "auto" => return Ok(None),
        "comma" | "," => ',',
        "semicolon" | ";" => ';',
        "tab" | "\t" => '\t',
        "bar" | "|" => '|',
        _ => return Err(format!("`separator` must be one of {}", SEPARATORS.join(", "))),
    }))
}

pub const SEPARATORS: &[&str] = &["auto", "comma", "semicolon", "tab", "bar"];

/// The separator that occurs most often in the first row outside of quotes.
fn guess_separator(text: &str) -> char {
    let mut counts = [(',', 0), ('\t', 0), (';', 0), ('|', 0)];
    let mut quoted = false;
    for c in text.chars().take(100_000) {
        match c {
            '"' => quoted = !quoted,
            '\n' | '\r' if !quoted => {
                if counts.iter().any(|c| c.1 > 0) {
                    break;
                }
            }
            c if !quoted => {
                if let Some(n) = counts.iter_mut().find(|n| n.0 == c) {
                    n.1 += 1;
                }
            }
            _ => {}
        }
    }
    // The first entry wins when two separators have the same number.
    let mut best = counts[0];
    for c in counts {
        if c.1 > best.1 {
            best = c;
        }
    }
    best.0
}

/// Splits a text into rows and cells. Empty lines are not rows of the result, but they count.
pub fn parse(text: &str, separator: Option<char>) -> Result<(Vec<Row>, char), String> {
    let mut text = text;
    let mut separator = separator;
    let mut first_line = 1;
    // Some programs write the separator into the first line, for example `sep=;`.
    if let Some(rest) = text.strip_prefix("sep=") {
        let mut chars = rest.chars();
        if let Some(c) = chars.next().filter(|c| matches!(c, ',' | ';' | '\t' | '|')) {
            let after = chars.as_str();
            if let Some(body) = after.strip_prefix("\r\n").or(after.strip_prefix('\n')).or(after.strip_prefix('\r')) {
                text = body;
                separator = separator.or(Some(c));
                first_line = 2;
            }
        }
    }
    let sep = separator.unwrap_or_else(|| guess_separator(text));
    let mut rows: Vec<Row> = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut total = 0usize;
    let mut line = first_line;
    let mut row_line = line;
    let mut number = 1usize;
    let mut chars = text.chars().peekable();
    // Reads one cell in each pass.
    loop {
        // Spaces before an opening quote are not part of the cell. A tab table keeps them.
        let mut cell = String::new();
        while sep != '\t' && chars.peek() == Some(&' ') {
            cell.push(' ');
            chars.next();
        }
        let place = |row: usize, col: usize, line: usize| format!("Row {row}, column {col} (line {line})");
        if chars.peek() == Some(&'"') {
            chars.next();
            cell.clear();
            let start = line;
            loop {
                match chars.next() {
                    None => return Err(format!("{}: the quote has no end", place(number, cells.len() + 1, start))),
                    Some('"') if chars.peek() == Some(&'"') => {
                        chars.next();
                        cell.push('"');
                    }
                    Some('"') => break,
                    Some('\r') => {
                        if chars.peek() == Some(&'\n') {
                            chars.next();
                        }
                        line += 1;
                        cell.push('\n');
                    }
                    Some('\n') => {
                        line += 1;
                        cell.push('\n');
                    }
                    Some(c) => cell.push(c),
                }
            }
            while sep != '\t' && chars.peek() == Some(&' ') {
                chars.next();
            }
            match chars.peek() {
                None | Some('\n' | '\r') => {}
                Some(c) if *c == sep => {}
                Some(_) => return Err(format!("{}: there is text after the closing quote", place(number, cells.len() + 1, line))),
            }
        } else {
            while let Some(c) = chars.peek() {
                if *c == sep || matches!(c, '\n' | '\r') {
                    break;
                }
                cell.push(*c);
                chars.next();
            }
        }
        cells.push(cell);
        total += 1;
        if cells.len() > MAX_COLUMNS {
            return Err(format!("Row {number} has more than {MAX_COLUMNS} columns"));
        }
        if total > MAX_CELLS {
            return Err(format!("The table has more than {MAX_CELLS} cells"));
        }
        let end = match chars.next() {
            Some(c) if c == sep => continue,
            None => true,
            Some(c) => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                line += 1;
                false
            }
        };
        let done = std::mem::take(&mut cells);
        if !(done.len() == 1 && done[0].trim().is_empty()) {
            rows.push(Row { row: number, line: row_line, cells: done });
            if rows.len() > MAX_ROWS {
                return Err(format!("The table has more than {MAX_ROWS} rows"));
            }
        }
        if end || chars.peek().is_none() {
            return Ok((rows, sep));
        }
        number += 1;
        row_line = line;
    }
}

/// Writes rows with quotes where they are necessary. The line end is CR LF, as in RFC 4180.
pub fn write(rows: &[Vec<String>], separator: char) -> String {
    let mut out = String::new();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push(separator);
            }
            let quote = cell.contains([separator, '"', '\n', '\r'])
                || cell.starts_with([' ', '\t'])
                || cell.ends_with([' ', '\t'])
                || (row.len() == 1 && cell.is_empty());
            if quote {
                out.push('"');
                out.push_str(&cell.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(cell);
            }
        }
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(text: &str) -> Vec<Vec<String>> {
        parse(text, None).unwrap().0.into_iter().map(|r| r.cells).collect()
    }

    #[test]
    fn separators_quotes_and_line_ends() {
        let want = vec![vec!["a", "b"], vec!["1", "2"]];
        for text in [
            "a,b\n1,2",
            "a,b\r\n1,2\r\n",
            "a,b\r1,2\r",
            "a;b\n1;2\n",
            "a\tb\n1\t2",
            "a|b\n1|2",
            "sep=;\r\na;b\r\n1;2",
            "\"a\",\"b\"\n\"1\", \"2\" \n",
            "a,b\n\n1,2\n\n\n",
        ] {
            assert_eq!(cells(text), want, "{text:?}");
        }
        assert_eq!(cells("n,t\nx,\"a \"\"b\"\", c\r\nd\"\ny,5\" lens"), [["n", "t"], ["x", "a \"b\", c\nd"], ["y", "5\" lens"]]);
        assert_eq!(cells("a,b,c\n,,\n1,,"), [["a", "b", "c"], ["", "", ""], ["1", "", ""]]);
        assert_eq!(cells(" a , b\n"), [[" a ", " b"]]);
        assert_eq!(cells(""), Vec::<Vec<String>>::new());
        // A separator inside of quotes does not decide.
        assert_eq!(parse("\"a,b,c,d\";x\n1;2", None).unwrap().1, ';');
        assert_eq!(parse("a,b;c", Some(';')).unwrap().0[0].cells, ["a,b", "c"]);
    }

    #[test]
    fn rows_know_their_place_in_the_file() {
        let (rows, _) = parse("h,i\n\"two\nlines\",1\n\nx,2\n", None).unwrap();
        assert_eq!(rows.iter().map(|r| (r.row, r.line)).collect::<Vec<_>>(), [(1, 1), (2, 2), (4, 5)]);
        assert_eq!(parse("a,b\n1,\"open\n2,3", None).unwrap_err(), "Row 2, column 2 (line 2): the quote has no end");
        assert_eq!(parse("a,b\n\"x\"y,3", None).unwrap_err(), "Row 2, column 1 (line 2): there is text after the closing quote");
        assert!(parse(&",".repeat(2000), None).unwrap_err().contains("columns"));
        assert!(parse(&"a\n".repeat(MAX_ROWS + 5), None).unwrap_err().contains("rows"));
    }

    #[test]
    fn encodings() {
        let text = "näme;Größe\r\n日本;€ 5\r\n😀;–\r\n";
        let utf16 = |be: bool, mark: bool| -> Vec<u8> {
            let units = mark.then_some(0xfeff).into_iter().chain(text.encode_utf16());
            units.flat_map(|u| if be { u.to_be_bytes() } else { u.to_le_bytes() }).collect()
        };
        let mut marked = vec![0xef, 0xbb, 0xbf];
        marked.extend(text.as_bytes());
        for (bytes, encoding) in [
            (text.as_bytes().to_vec(), Encoding::Utf8),
            (marked, Encoding::Utf8),
            (utf16(false, true), Encoding::Utf16Le),
            (utf16(true, true), Encoding::Utf16Be),
        ] {
            assert_eq!(decode(&bytes, None).unwrap(), (text.to_string(), encoding, vec![]));
        }
        // UTF-16 without a mark needs mostly Latin text for the automatic choice.
        let latin: Vec<u8> = "name,size\r\nänne,5\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&latin, None).unwrap().1, Encoding::Utf16Le);
        assert_eq!(decode(&utf16(true, false), Some(Encoding::Utf16Be)).unwrap().0, text);
        let (t, e, notes) = decode(b"Gr\xf6\xdfe,\x80 5,\x93x\x94", None).unwrap();
        assert_eq!((t.as_str(), e, notes.len()), ("Größe,€ 5,“x”", Encoding::Windows1252, 1));
        assert!(decode(b"a\nb\n\xff\xff", Some(Encoding::Utf8)).unwrap_err().contains("line 3"));
        assert!(decode(b"a\0b\0c", Some(Encoding::Utf8)).unwrap_err().contains("zero bytes"));
        assert_eq!(decode(&[0xff, 0xfe, 0x00, 0xd8, 0x41], None).unwrap().2.len(), 2);
        assert_eq!(decode(b"", None).unwrap().0, "");
        for name in ENCODINGS {
            assert!(Encoding::parse(name).is_ok());
        }
    }

    #[test]
    fn written_tables_read_back() {
        let rows: Vec<Vec<String>> = vec![
            vec!["a".into(), "b,c".into(), "d;e".into()],
            vec!["".into(), "line\nline".into(), " space ".into()],
            vec!["\"q\"".into(), "\t".into(), "日本".into()],
        ];
        for sep in [',', ';', '\t', '|'] {
            assert_eq!(parse(&write(&rows, sep), Some(sep)).unwrap().0.into_iter().map(|r| r.cells).collect::<Vec<_>>(), rows, "{sep:?}");
        }
        assert_eq!(cells(&write(&[vec!["x".into()], vec!["".into()]], ',')).len(), 1, "one empty cell is an empty line");
    }

    #[test]
    fn random_text_never_causes_a_panic() {
        let alphabet: Vec<char> = "a,;\t|\"\"\r\n é=sep".chars().collect();
        let mut seed = 99u64;
        for _ in 0..3000 {
            let mut s = String::new();
            for _ in 0..(seed % 40) {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s.push(alphabet[(seed >> 33) as usize % alphabet.len()]);
            }
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let _ = parse(&s, None);
            let _ = decode(s.as_bytes(), None);
            let _ = decode(&s.bytes().map(|b| b ^ (seed as u8)).collect::<Vec<_>>(), None);
        }
    }
}
