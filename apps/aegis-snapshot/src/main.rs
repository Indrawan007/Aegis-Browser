#![forbid(unsafe_code)]
//! Command-line front end for `aegis-snapshot`.

use std::path::PathBuf;
use std::process::ExitCode;

use aegis_core::Url;
use aegis_snapshot::{
    NO_SANDBOX_ARG, PAGE_PROCESS_ARG, SnapshotOptions, encode_png, run_page_process, snapshot,
};

const USAGE: &str = "\
Usage: aegis-snapshot [OPTIONS] <URL> <OUTPUT.png>

Options:
  --width <PX>       Viewport width (default 1024)
  --height <PX>      Viewport height (default 768)
  --full-page        Grow the image to the height of the page
  --block <DOMAIN>   Block a tracker domain and its subdomains on other sites,
                     besides the bundled list (repeatable)
  --allow <DOMAIN>   Do not block a domain and its subdomains (repeatable)
  --no-sandbox       Debug builds only: run page content without an OS sandbox
  -h, --help         Show this help";

#[derive(Debug)]
struct Args {
    url: Url,
    output: PathBuf,
    options: SnapshotOptions,
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().is_some_and(|arg| arg == PAGE_PROCESS_ARG) {
        let sandbox = raw.get(1).is_none_or(|arg| arg != NO_SANDBOX_ARG);
        return if run_page_process(sandbox) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if raw.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let args = match parse_args(raw) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {}", printable(&message));
            ExitCode::FAILURE
        }
    }
}

fn run(args: &Args) -> Result<(), String> {
    if !args.options.sandbox && cfg!(debug_assertions) {
        eprintln!("warning: page content runs WITHOUT a sandbox; use trusted pages only");
    }
    let page = snapshot(&args.url, &args.options).map_err(|error| error.to_string())?;
    for line in &page.console {
        eprintln!("console: {}", printable(line));
    }
    for line in &page.warnings {
        eprintln!("warning: {}", printable(line));
    }
    let png = encode_png(&page.image).map_err(|error| error.to_string())?;
    std::fs::write(&args.output, png)
        .map_err(|error| format!("could not write {}: {error}", args.output.display()))?;
    println!(
        "{} -> {} ({}x{})",
        page.url,
        args.output.display(),
        page.image.width(),
        page.image.height()
    );
    Ok(())
}

fn parse_args(raw: Vec<String>) -> Result<Args, String> {
    let mut options = SnapshotOptions::default();
    let mut positional = Vec::new();
    let mut raw = raw.into_iter();
    while let Some(arg) = raw.next() {
        let mut value = || raw.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--width" => options.width = pixels(&arg, &value()?)?,
            "--height" => options.height = pixels(&arg, &value()?)?,
            "--block" => options.blocked_domains.push(value()?),
            "--allow" => options.allowed_domains.push(value()?),
            "--full-page" => options.full_page = true,
            NO_SANDBOX_ARG => options.sandbox = false,
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            _ => positional.push(arg),
        }
    }
    let [url, output] = <[String; 2]>::try_from(positional)
        .map_err(|_| "expected a URL and an output file".to_owned())?;
    Ok(Args {
        url: Url::parse(&url).map_err(|error| format!("invalid URL `{url}`: {error}"))?,
        output: PathBuf::from(output),
        options,
    })
}

fn pixels(option: &str, value: &str) -> Result<u32, String> {
    value
        .parse()
        .map_err(|_| format!("{option} needs a whole number of pixels, got `{value}`"))
}

/// Page-controlled text must not reach the terminal as control sequences.
fn printable(text: &str) -> String {
    const MAX_CHARS: usize = 500;
    text.chars()
        .take(MAX_CHARS)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(|&arg| arg.to_owned()).collect())
    }

    #[test]
    fn parses_options_around_positionals() {
        let args = parse(&[
            "--width",
            "320",
            "https://example.com/",
            "--block",
            "a.example",
            "out.png",
            "--full-page",
            "--block",
            "b.example",
            "--allow",
            "c.example",
        ])
        .expect("valid arguments");
        assert_eq!(args.url.as_str(), "https://example.com/");
        assert_eq!(args.output, PathBuf::from("out.png"));
        assert_eq!((args.options.width, args.options.height), (320, 768));
        assert_eq!(args.options.blocked_domains, ["a.example", "b.example"]);
        assert_eq!(args.options.allowed_domains, ["c.example"]);
        assert!(args.options.full_page);
        assert!(args.options.sandbox);
    }

    #[test]
    fn rejects_bad_arguments() {
        for args in [
            &["https://example.com/"][..],
            &["example.com", "out.png"],
            &["https://example.com/", "out.png", "extra"],
            &["https://example.com/", "out.png", "--width"],
            &["https://example.com/", "out.png", "--width", "wide"],
            &["https://example.com/", "out.png", "--unknown"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn printable_removes_terminal_escapes() {
        assert_eq!(printable("a\u{1b}[31mb\nc"), "a [31mb c");
    }
}
