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
mod library;
mod page;
mod site;
mod tab;
mod tabs;
mod theme;
mod view;
mod window;

use std::path::PathBuf;
use std::process::ExitCode;

use aegis_page::{
    NO_SANDBOX_ARG, PAGE_PROCESS_ARG, PageError, Session, SessionOptions, StorageError,
    run_page_process,
};
use eframe::egui;

use window::{BrowserWindow, WindowOptions};

const USAGE: &str = "\
Usage: aegis-desktop [OPTIONS] [ADDRESS]...

Options:
  --block <DOMAIN>   Block a tracker domain and its subdomains on other sites,
                     besides the bundled list (repeatable)
  --private          Write nothing to the disk: history, cookies, and data of
                     sites are gone when the window closes
  --profile <DIR>    Where to keep them otherwise
                     (default: $XDG_DATA_HOME/aegis or ~/.local/share/aegis)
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
    let arguments = match parse_args(raw) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if !arguments.session.sandbox && cfg!(debug_assertions) {
        eprintln!("warning: page content runs WITHOUT a sandbox; use trusted pages only");
    }
    match run(arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: Arguments) -> Result<(), String> {
    let Arguments {
        mut session,
        window: options,
        addresses,
    } = arguments;
    if !options.is_private && session.profile.is_none() {
        let directory = default_profile(|name| std::env::var_os(name).map(PathBuf::from));
        let reason = "there is no home directory for the profile; use --profile or --private";
        session.profile = Some(directory.ok_or(reason)?);
    }
    let session = Session::new(session).map_err(|error| match error {
        PageError::Storage(StorageError::ProfileInUse) => {
            "Aegis runs already. Open a tab there with Ctrl+T, or use --private".to_owned()
        }
        error => error.to_string(),
    })?;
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
        Box::new(|context| {
            Ok(Box::new(BrowserWindow::new(
                context, session, options, addresses,
            )))
        }),
    )
    .map_err(|error| format!("there is no window: {error}"))
}

/// Where data is kept if the user does not say so. `variable` returns those of the
/// environment.
fn default_profile(variable: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let absolute = |name| variable(name).filter(|path| path.is_absolute());
    let data = absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local").join("share")));
    data.map(|data| data.join("aegis"))
}

struct Arguments {
    session: SessionOptions,
    window: WindowOptions,
    addresses: Vec<String>,
}

fn parse_args(raw: Vec<String>) -> Result<Arguments, String> {
    let mut options = SessionOptions::default();
    let mut is_private = false;
    let mut arguments = Vec::new();
    let mut addresses = Vec::new();
    let mut raw = raw.into_iter();
    while let Some(arg) = raw.next() {
        let mut value = || raw.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--block" | "--allow" => {
                let domain = value()?;
                arguments.extend([arg.clone(), domain.clone()]);
                if arg == "--block" {
                    options.blocked_domains.push(domain);
                } else {
                    options.allowed_domains.push(domain);
                }
            }
            "--private" => is_private = true,
            "--profile" => options.profile = Some(value()?.into()),
            NO_SANDBOX_ARG => {
                options.sandbox = false;
                arguments.push(arg);
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            _ => addresses.push(arg),
        }
    }
    if is_private && options.profile.is_some() {
        return Err("--private and --profile do not go together".into());
    }
    Ok(Arguments {
        session: options,
        window: WindowOptions {
            is_private,
            arguments,
        },
        addresses,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arguments() {
        let parse = |args: &[&str]| parse_args(args.iter().map(|&arg| arg.to_owned()).collect());
        let arguments = parse(&["--block", "a.example", "b.example", "c"]).unwrap();
        assert_eq!(arguments.session.blocked_domains, ["a.example"]);
        assert_eq!(arguments.window.arguments, ["--block", "a.example"]);
        assert_eq!(arguments.addresses, ["b.example", "c"]);
        assert!(!arguments.window.is_private);
        assert!(parse(&[]).unwrap().addresses.is_empty());
        let arguments = parse(&["--private", "c"]).unwrap();
        assert!(arguments.window.is_private && arguments.window.arguments.is_empty());
        for args in [
            &["--allow"][..],
            &["--unknown"],
            &["--profile"],
            &["--private", "--profile", "x"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn profiles_are_in_the_home_directory() {
        let profile = |data: &str, home: &str| {
            default_profile(|name| match name {
                "XDG_DATA_HOME" => Some(data.into()),
                "HOME" => Some(home.into()),
                _ => None,
            })
        };
        assert_eq!(profile("/data", "/home/a"), Some("/data/aegis".into()));
        let in_home = Some("/home/a/.local/share/aegis".into());
        assert_eq!(profile("relative", "/home/a"), in_home);
        assert_eq!(profile("", ""), None);
        assert_eq!(default_profile(|_| None), None);
    }
}
