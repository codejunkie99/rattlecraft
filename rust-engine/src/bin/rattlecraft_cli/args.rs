//! Command-line arguments, error codes and output.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rattlecraft_engine::io_policy::IoPolicy;

pub const FAILED: u8 = 1;
pub const USAGE: u8 = 2;
pub const INPUT: u8 = 3;
pub const OUTPUT: u8 = 4;

/// An error with the exit code of the program.
#[derive(Debug, PartialEq, Eq)]
pub struct CliError {
    pub code: u8,
    pub message: String,
}

pub type CliResult<T = ()> = Result<T, CliError>;

pub fn error(code: u8, message: impl Into<String>) -> CliError {
    CliError {
        code,
        message: message.into(),
    }
}

pub fn usage(message: impl Into<String>) -> CliError {
    error(USAGE, message)
}

/// Writes text to stdout. The program stops without an error if the reader closed the pipe,
/// for example `rattlecraft-cli commands | head`.
pub fn print(text: &str) -> CliResult {
    let mut out = io::stdout().lock();
    match out
        .write_all(text.as_bytes())
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
    {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Err(error(0, "")),
        Err(e) => Err(error(OUTPUT, format!("cannot write to stdout: {e}"))),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Word(String),
    /// The name has no `--`. An option without a value has an empty text.
    Option(&'static str, String),
}

/// The options of a subcommand: name, and true if the option has a value.
pub type Known = &'static [(&'static str, bool)];

/// The arguments of one subcommand in their order.
#[derive(Debug, Default)]
pub struct Args {
    pub items: Vec<Item>,
}

impl Args {
    pub fn parse(arguments: &[String], known: &[Known]) -> CliResult<Self> {
        let find = |name: &str| {
            known
                .iter()
                .flat_map(|k| k.iter())
                .find(|(n, _)| *n == name)
        };
        let mut items = Vec::new();
        let mut rest = arguments.iter();
        let mut only_words = false;
        while let Some(text) = rest.next() {
            if only_words || !text.starts_with('-') || text == "-" {
                items.push(Item::Word(text.clone()));
                continue;
            }
            if text == "--" {
                only_words = true;
                continue;
            }
            let text = if text == "-o" { "--out" } else { text.as_str() };
            let (name, value) = match text.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (text, None),
            };
            let Some(&(name, has_value)) = name.strip_prefix("--").and_then(find) else {
                return Err(usage(format!("unknown option {name}")));
            };
            let value = match (has_value, value) {
                (true, Some(value)) => value,
                (true, None) => rest
                    .next()
                    .cloned()
                    .ok_or_else(|| usage(format!("--{name} needs a value")))?,
                (false, None) => String::new(),
                (false, Some(_)) => return Err(usage(format!("--{name} has no value"))),
            };
            items.push(Item::Option(name, value));
        }
        Ok(Self { items })
    }

    pub fn words(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for item in &self.items {
            if let Item::Word(word) = item {
                out.push(word.as_str());
            }
        }
        out
    }

    pub fn all(&self, wanted: &str) -> Vec<&str> {
        let mut out = Vec::new();
        for item in &self.items {
            if let Item::Option(name, value) = item
                && *name == wanted
            {
                out.push(value.as_str());
            }
        }
        out
    }

    pub fn has(&self, name: &str) -> bool {
        !self.all(name).is_empty()
    }

    /// The value of an option that the user can give one time.
    pub fn one(&self, name: &str) -> CliResult<Option<&str>> {
        match self.all(name)[..] {
            [] => Ok(None),
            [value] => Ok(Some(value)),
            _ => Err(usage(format!(
                "--{name} must not appear more than one time"
            ))),
        }
    }

    pub fn required(&self, name: &str) -> CliResult<&str> {
        self.one(name)?
            .ok_or_else(|| usage(format!("missing --{name}")))
    }

    pub fn number(&self, name: &str, min: u64, max: u64) -> CliResult<Option<u64>> {
        let Some(text) = self.one(name)? else {
            return Ok(None);
        };
        match text.parse::<u64>() {
            Ok(n) if (min..=max).contains(&n) => Ok(Some(n)),
            _ => Err(usage(format!(
                "--{name} must be a whole number between {min} and {max}"
            ))),
        }
    }

    /// Exactly one word, for example the input file.
    pub fn single_word(&self, name: &str) -> CliResult<&str> {
        match self.words()[..] {
            [word] => Ok(word),
            [] => Err(usage(format!("missing {name}"))),
            [_, extra, ..] => Err(usage(format!("unexpected argument {extra}"))),
        }
    }

    /// The file policy from `--read-root` and `--write-root`.
    pub fn policy(&self) -> CliResult<IoPolicy> {
        match (self.one("read-root")?, self.one("write-root")?) {
            (None, None) => Ok(IoPolicy::unrestricted()),
            (Some(read), Some(write)) => {
                IoPolicy::confined(&absolute(read)?, &absolute(write)?).map_err(usage)
            }
            _ => Err(usage("give --read-root and --write-root together")),
        }
    }

    /// The read folder and the write folder of `mcp` and `control`. These subcommands take their
    /// requests from another program, so they do not start without the two folders.
    pub fn required_roots(&self, command: &str) -> CliResult<(PathBuf, PathBuf)> {
        let root = |old: &str, new: &str| -> CliResult<PathBuf> {
            match (self.one(old)?, self.one(new)?) {
                (Some(path), None) | (None, Some(path)) => Ok(path.into()),
                (Some(_), Some(_)) => Err(usage(format!("give --{old} or --{new}, not both"))),
                (None, None) => Err(usage(format!("{command} refuses to start without --{old}"))),
            }
        };
        Ok((
            root("automation-read-root", "read-root")?,
            root("automation-write-root", "write-root")?,
        ))
    }
}

fn absolute(path: &str) -> CliResult<PathBuf> {
    std::path::absolute(Path::new(path)).map_err(|e| usage(format!("cannot use {path}: {e}")))
}

pub const ROOTS: Known = &[("read-root", true), ("write-root", true)];

/// The options of the subcommands that take their requests from another program.
pub const SERVER: Known = &[
    ("automation-read-root", true),
    ("automation-write-root", true),
    ("max-message-bytes", true),
];

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: Known = &[("out", true), ("json", false), ("scale", true)];

    fn parse(words: &[&str]) -> CliResult<Args> {
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        Args::parse(&words, &[KNOWN, ROOTS])
    }

    #[test]
    fn options_and_words_keep_their_order() {
        let a = parse(&[
            "a.png",
            "--out=b=c.png",
            "--json",
            "-o",
            "-x.png",
            "--",
            "--json",
        ])
        .unwrap();
        assert_eq!(a.words(), ["a.png", "--json"]);
        assert_eq!(a.all("out"), ["b=c.png", "-x.png"]);
        assert!(a.has("json") && !a.has("scale"));
        assert_eq!(a.items[1], Item::Option("out", "b=c.png".into()));
    }

    #[test]
    fn wrong_arguments_give_the_usage_code() {
        for wrong in [&["--nothing"][..], &["-x"], &["--out"], &["--json=1"]] {
            assert_eq!(parse(wrong).unwrap_err().code, USAGE, "{wrong:?}");
        }
        assert!(
            parse(&["--out", "a", "--out", "b"])
                .unwrap()
                .one("out")
                .is_err()
        );
        for scale in ["0", "101", "x", "-5", "1.5", ""] {
            let a = parse(&[&format!("--scale={scale}")]).unwrap();
            assert!(a.number("scale", 1, 100).is_err(), "{scale}");
        }
        assert_eq!(
            parse(&["--scale=7"]).unwrap().number("scale", 1, 100),
            Ok(Some(7))
        );
        assert!(parse(&["a", "b"]).unwrap().single_word("<in>").is_err());
        assert!(parse(&[]).unwrap().single_word("<in>").is_err());
        assert!(parse(&["--read-root=/"]).unwrap().policy().is_err());
    }
}
