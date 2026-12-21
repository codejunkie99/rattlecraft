//! A line reader with a limit for the length of one line.
//!
//! `BufRead::read_line` keeps the complete line in memory. A client could send a line without
//! an end and use all memory. This reader discards a line that is longer than the limit, and
//! continues with the next line.

use std::io::{self, BufRead, BufReader, ErrorKind, Read};

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// A complete line without the line end.
    Text(Vec<u8>),
    /// The line was longer than the limit. The reader discarded it.
    TooLong,
    /// The end of the input.
    End,
}

pub struct LineReader<R> {
    input: BufReader<R>,
    limit: usize,
}

impl<R: Read> LineReader<R> {
    pub fn new(input: R, limit: usize) -> Self {
        Self {
            input: BufReader::with_capacity(64 * 1024, input),
            limit,
        }
    }

    /// Reads the next line. The last line can end without a line end.
    pub fn next_line(&mut self) -> io::Result<Line> {
        let mut line = Vec::new();
        let mut too_long = false;
        let mut started = false;
        loop {
            let buffer = match self.input.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if buffer.is_empty() {
                return Ok(match (started, too_long) {
                    (false, _) => Line::End,
                    (true, true) => Line::TooLong,
                    (true, false) => Line::Text(line),
                });
            }
            started = true;
            let end = buffer.iter().position(|b| *b == b'\n');
            let part = &buffer[..end.unwrap_or(buffer.len())];
            if !too_long {
                if part.len() > self.limit - line.len() {
                    too_long = true;
                    line = Vec::new();
                } else {
                    line.extend_from_slice(part);
                }
            }
            let used = part.len() + usize::from(end.is_some());
            self.input.consume(used);
            if end.is_some() {
                return Ok(if too_long {
                    Line::TooLong
                } else {
                    Line::Text(line)
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives one byte for each read call, so that each line arrives in many parts.
    struct Slow<'a>(&'a [u8]);

    impl Read for Slow<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = self.0.len().min(out.len()).min(1);
            out[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    fn all(input: impl Read, limit: usize) -> Vec<Line> {
        let mut reader = LineReader::new(input, limit);
        let mut out = Vec::new();
        loop {
            match reader.next_line().unwrap() {
                Line::End => return out,
                line => out.push(line),
            }
        }
    }

    fn text(s: &str) -> Line {
        Line::Text(s.as_bytes().to_vec())
    }

    #[test]
    fn lines_have_a_limit_and_the_reader_continues_after_a_long_line() {
        let input = b"ab\n\nabcd\nabcde\nlast";
        let expected = [
            text("ab"),
            text(""),
            text("abcd"),
            Line::TooLong,
            text("last"),
        ];
        assert_eq!(all(&input[..], 4), expected);
        assert_eq!(all(Slow(input), 4), expected);
    }

    #[test]
    fn the_end_of_the_input_ends_a_line() {
        assert_eq!(all(&b""[..], 4), []);
        assert_eq!(all(&b"\n"[..], 4), [text("")]);
        assert_eq!(all(&b"toolong"[..], 4), [Line::TooLong]);
        assert_eq!(all(&vec![b'x'; 200_000][..], 1000), [Line::TooLong]);
        assert_eq!(all(&b"abc"[..], 0), [Line::TooLong]);
    }
}
