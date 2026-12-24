#![forbid(unsafe_code)]
//! A browser window: address bar, back and forward, scrolling, links, and forms.
//!
//! The window (`window.rs`) only draws pictures and passes on what the user does.
//! Pages are loaded by `aegis-page`: each has a thread here (`tab.rs`) that talks
//! to a process of its own in a sandbox.

mod address;
mod history;
mod keys;
mod tab;
mod window;

use std::process::ExitCode;

use aegis_page::{NO_SANDBOX_ARG, PAGE_PROCESS_ARG, Session, SessionOptions, run_page_process};
use eframe::egui;

use window::BrowserWindow;

const USAGE: &str = "\
Usage: aegis-desktop [OPTIONS] [ADDRESS]

Options:
  --block <DOMAIN>   Block a tracker domain and its subdomains on other sites,
                     besides the bundled list (repeatable)
  --allow <DOMAIN>   Do not block a domain and its subdomains (repeatable)
  --no-sandbox       Debug builds only: run page content without an OS sandbox
  -h, --help         Show this help";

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
    let (options, address) = match parse_args(raw) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if !options.sandbox && cfg!(debug_assertions) {
        eprintln!("warning: page content runs WITHOUT a sandbox; use trusted pages only");
    }
    match run(options, address) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: SessionOptions, address: Option<String>) -> Result<(), String> {
    let session = Session::new(options).map_err(|error| error.to_string())?;
    let window = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("aegis-desktop")
            .with_inner_size([1100.0, 800.0])
            .with_min_inner_size([320.0, 240.0]),
        ..eframe::NativeOptions::default()
    };
    eframe::run_native(
        "Aegis",
        window,
        Box::new(|context| Ok(Box::new(BrowserWindow::new(context, session, address)))),
    )
    .map_err(|error| format!("there is no window: {error}"))
}

fn parse_args(raw: Vec<String>) -> Result<(SessionOptions, Option<String>), String> {
    let mut options = SessionOptions::default();
    let mut address = None;
    let mut raw = raw.into_iter();
    while let Some(arg) = raw.next() {
        let mut value = || raw.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--block" => options.blocked_domains.push(value()?),
            "--allow" => options.allowed_domains.push(value()?),
            NO_SANDBOX_ARG => options.sandbox = false,
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            _ if address.is_some() => return Err("expected only one address".into()),
            _ => address = Some(arg),
        }
    }
    Ok((options, address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arguments() {
        let parse = |args: &[&str]| parse_args(args.iter().map(|&arg| arg.to_owned()).collect());
        let (options, address) = parse(&["--block", "a.example", "b.example"]).unwrap();
        assert_eq!(options.blocked_domains, ["a.example"]);
        assert_eq!(address.as_deref(), Some("b.example"));
        assert_eq!(parse(&[]).unwrap().1, None);
        for args in [&["a", "b"][..], &["--allow"], &["--unknown"]] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
