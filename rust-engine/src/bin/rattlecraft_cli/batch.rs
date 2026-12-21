//! `batch`: runs a chain on all files of a folder.

use std::path::{Path, PathBuf};

use rattlecraft_engine::mcp::formats;

use super::args::{Args, CliResult, FAILED, INPUT, OUTPUT, error, print, usage};
use super::chain::{self, Step};

const MAX_DEPTH: usize = 32;

/// Compares a file name with a pattern. `*` matches any text and `?` matches one character.
/// Upper and lower case are equal.
pub fn matches(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (
        pattern.to_lowercase().chars().collect(),
        name.to_lowercase().chars().collect(),
    );
    let (mut i, mut k) = (0, 0);
    // The position after the last `*`, and the name position that it is tried at.
    let mut star: Option<(usize, usize)> = None;
    while k < n.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i + 1, k));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == n[k]) {
            i += 1;
            k += 1;
        } else if let Some((after, at)) = star {
            star = Some((after, at + 1));
            (i, k) = (after, at + 1);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

struct Batch<'a> {
    args: &'a Args,
    source: PathBuf,
    target: PathBuf,
    patterns: Vec<&'a str>,
    /// The template for the output name.
    name: Option<&'a str>,
    format: Option<&'a str>,
}

impl Batch<'_> {
    fn files(&self, io: &rattlecraft_engine::io_policy::IoPolicy) -> CliResult<Vec<PathBuf>> {
        let mut found = Vec::new();
        let mut folders = vec![(self.source.clone(), 0)];
        while let Some((folder, depth)) = folders.pop() {
            for path in io.read_dir(&folder).map_err(|e| error(INPUT, e))? {
                let is_link = path.symlink_metadata().is_ok_and(|m| m.is_symlink());
                if path.is_dir() {
                    // A link can lead back to a parent folder. The output folder is not input.
                    let skip = is_link || path == self.target || depth >= MAX_DEPTH;
                    if self.args.has("recursive") && !skip {
                        folders.push((path, depth + 1));
                    }
                    continue;
                }
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                if self.patterns.is_empty() || self.patterns.iter().any(|p| matches(p, &name)) {
                    found.push(path);
                }
            }
        }
        found.sort();
        Ok(found)
    }

    fn output(&self, input: &Path, index: usize) -> CliResult<PathBuf> {
        let stem = input.file_stem().unwrap_or_default().to_string_lossy();
        let old = input.extension().unwrap_or_default().to_string_lossy();
        let ext = self.format.unwrap_or(&old);
        let name = match self.name {
            Some(template) => template
                .replace("{index}", &index.to_string())
                .replace("{ext}", ext)
                .replace("{stem}", &stem),
            None if ext.is_empty() => stem.into_owned(),
            None => format!("{stem}.{ext}"),
        };
        if name.is_empty() || name.contains(['/', '\\']) || name == ".." || name == "." {
            return Err(usage(format!(
                "--name gives the file name `{name}`, which is not valid"
            )));
        }
        let folder = input
            .parent()
            .and_then(|p| p.strip_prefix(&self.source).ok());
        Ok(self.target.join(folder.unwrap_or(Path::new(""))).join(name))
    }
}

pub fn run(args: &Args) -> CliResult {
    let io = args.policy()?;
    let (_, mut steps) = chain::from_args(args, &io, false)?;
    if let Some(path) = args.one("script")? {
        steps.extend(chain::from_script(&chain::read_text(&io, path)?)?);
    }
    if let Some(path) = args.one("actions")? {
        steps.extend(chain::from_actions(&chain::read_text(&io, path)?)?);
    }
    chain::check_all(&steps)?;
    let params = chain::save_params(args)?;
    let source = io
        .resolve_read(args.required("in")?)
        .map_err(|e| error(INPUT, e))?;
    let target = io
        .create_dir_all(args.required("out")?)
        .map_err(|e| error(OUTPUT, e))?;
    let batch = Batch {
        args,
        source,
        target,
        patterns: args
            .all("pattern")
            .into_iter()
            .flat_map(|p| p.split(','))
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect(),
        name: args.one("name")?,
        format: args.one("format")?.map(|f| f.trim_start_matches('.')),
    };
    if let Some(ext) = batch.format {
        formats::check_output(Path::new(&format!("x.{ext}"))).map_err(usage)?;
    }
    let (mut done, mut failed) = (0, 0);
    let files = batch.files(&io)?;
    let mut written: Vec<PathBuf> = Vec::new();
    for (index, input) in files.iter().enumerate() {
        let result = one_file(&batch, &io, input, index + 1, &steps, &params, &mut written);
        match result {
            Ok(Some(text)) => {
                done += 1;
                if args.has("verbose") {
                    print(&text)?;
                }
            }
            Ok(None) => {}
            Err(e) => {
                failed += 1;
                eprintln!("error: {}: {}", input.display(), e.message);
                if args.has("stop-on-error") || e.code == super::args::USAGE {
                    return Err(error(e.code, format!("stopped after {done} file(s)")));
                }
            }
        }
    }
    print(&format!("Processed {done} file(s)."))?;
    if failed > 0 {
        return Err(error(FAILED, format!("{failed} file(s) failed")));
    }
    Ok(())
}

/// Returns `None` for a file that is not an image.
fn one_file(
    batch: &Batch,
    io: &rattlecraft_engine::io_policy::IoPolicy,
    input: &Path,
    index: usize,
    steps: &[Step],
    params: &serde_json::Value,
    written: &mut Vec<PathBuf>,
) -> CliResult<Option<String>> {
    let mut session = match chain::open(io, input) {
        Ok(session) => session,
        // Without a pattern the folder can contain other files.
        Err(e) if batch.patterns.is_empty() => {
            eprintln!("skipped: {}: {}", input.display(), e.message);
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let output = batch.output(input, index)?;
    formats::check_output(&output).map_err(|e| error(OUTPUT, e))?;
    let same = |a: &Path, b: &Path| {
        a.canonicalize()
            .ok()
            .is_some_and(|x| b.canonicalize().ok() == Some(x))
    };
    if same(input, &output) && !batch.args.has("overwrite") {
        return Err(error(
            OUTPUT,
            "the output replaces the input file. Use --overwrite to permit this",
        ));
    }
    if written.contains(&output) {
        return Err(error(
            OUTPUT,
            format!("{} has the output of another file", output.display()),
        ));
    }
    chain::run_all(&mut session, steps)?;
    let (path, bytes) = chain::save(&session, &output, params)?;
    written.push(output);
    Ok(Some(format!("Saved {path} ({bytes} bytes)")))
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn a_pattern_matches_the_complete_name() {
        for (pattern, name) in [
            ("*", ""),
            ("*.png", "a.PNG"),
            ("*.png", ".png"),
            ("img_??.*", "img_07.jpg"),
            ("*a*b*c", "xxaxxbxxbc"),
            ("größe.*", "GRÖSSE.png".replace("SS", "ß").as_str()),
            ("**", "abc"),
        ] {
            assert!(matches(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("*.png", "a.png.txt"),
            ("?", ""),
            ("?", "ab"),
            ("", "a"),
            ("a*b", "acbd"),
        ] {
            assert!(!matches(pattern, name), "{pattern} {name}");
        }
        assert!(
            !matches(&"*a".repeat(30), &"a".repeat(29)),
            "many stars need no long search"
        );
    }
}
