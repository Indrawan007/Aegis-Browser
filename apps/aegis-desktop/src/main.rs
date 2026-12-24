#![forbid(unsafe_code)]
//! A browser window: tabs, address bar, back and forward, scrolling, links, and forms.
//!
//! The window (`window.rs`) and its tabs (`tab.rs`, `view.rs`) only draw pictures
//! and pass on what the user does. Pages are loaded by `aegis-page`: each has a
//! thread here (`page.rs`) that talks to a process of its own in a sandbox.

mod address;
mod history;
mod icons;
mod keys;
mod page;
mod tab;
mod tabs;
mod view;
mod window;

use std::process::ExitCode;

use aegis_page::{NO_SANDBOX_ARG, PAGE_PROCESS_ARG, Session, SessionOptions, run_page_process};
use eframe::egui;

use window::BrowserWindow;

const USAGE: &str = "\
Usage: aegis-desktop [OPTIONS] [ADDRESS]...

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
    let (options, addresses) = match parse_args(raw) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if !options.sandbox && cfg!(debug_assertions) {
        eprintln!("warning: page content runs WITHOUT a sandbox; use trusted pages only");
    }
    match run(options, addresses) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: SessionOptions, addresses: Vec<String>) -> Result<(), String> {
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
        Box::new(|context| Ok(Box::new(BrowserWindow::new(context, session, addresses)))),
    )
    .map_err(|error| format!("there is no window: {error}"))
}

fn parse_args(raw: Vec<String>) -> Result<(SessionOptions, Vec<String>), String> {
    let mut options = SessionOptions::default();
    let mut addresses = Vec::new();
    let mut raw = raw.into_iter();
    while let Some(arg) = raw.next() {
        let mut value = || raw.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--block" => options.blocked_domains.push(value()?),
            "--allow" => options.allowed_domains.push(value()?),
            NO_SANDBOX_ARG => options.sandbox = false,
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            _ => addresses.push(arg),
        }
    }
    Ok((options, addresses))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arguments() {
        let parse = |args: &[&str]| parse_args(args.iter().map(|&arg| arg.to_owned()).collect());
        let (options, addresses) = parse(&["--block", "a.example", "b.example", "c"]).unwrap();
        assert_eq!(options.blocked_domains, ["a.example"]);
        assert_eq!(addresses, ["b.example", "c"]);
        assert!(parse(&[]).unwrap().1.is_empty());
        for args in [&["--allow"][..], &["--unknown"]] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
