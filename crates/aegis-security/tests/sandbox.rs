//! The sandbox cannot be undone, so each test starts this program again and
//! closes the sandbox there.

use std::collections::HashMap;
use std::fs::File;
use std::hint::black_box;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::os::unix::net::UnixStream;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Instant, SystemTime};

use aegis_security::{LinuxSandbox, SandboxEnforcer, SandboxProfile};
use rustix::process::{Pid, getppid, test_kill_process};

const VARIABLE: &str = "AEGIS_SANDBOX_TEST";

/// Whether this is the second process. It gets the value from the first.
fn inside() -> Option<String> {
    std::env::var(VARIABLE).ok()
}

fn close_sandbox() {
    LinuxSandbox::default()
        .apply(SandboxProfile::Renderer)
        .unwrap();
}

fn run_inside(test: &str, value: &str) -> ExitStatus {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(VARIABLE, value)
        .stdin(Stdio::null())
        .status()
        .unwrap()
}

#[test]
fn everything_outside_is_denied() {
    let file = File::open("/etc/passwd").unwrap();
    let parent = getppid().unwrap();
    let Some(address) = inside() else {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        // Outside, all of these work.
        assert_eq!(attempts(&address, file, parent), [] as [&str; 0]);
        assert!(run_inside("everything_outside_is_denied", &address).success());
        return;
    };
    close_sandbox();
    let expected = [
        "read a file",
        "list a directory",
        "look at a file",
        "write a file",
        "use an open file",
        "look at a process",
        "signal a process",
        "connect",
        "listen",
        "send",
        "talk to a process",
        "start a program",
    ];
    assert_eq!(attempts(&address, file, parent), expected);
}

/// Try to get out, and return what was denied.
fn attempts(address: &str, mut open: File, parent: Pid) -> Vec<&'static str> {
    let path = std::env::temp_dir().join(format!("aegis-sandbox-{}", std::process::id()));
    let results: Vec<(&str, io::Result<()>)> = vec![
        ("read a file", File::open("/etc/passwd").map(drop)),
        ("list a directory", std::fs::read_dir("/").map(drop)),
        ("look at a file", std::fs::metadata("/etc/passwd").map(drop)),
        (
            "write a file",
            File::create(&path).and_then(|_| std::fs::remove_file(&path)),
        ),
        ("use an open file", open.read_exact(&mut [0])),
        ("look at a process", File::open("/proc/self/maps").map(drop)),
        (
            "signal a process",
            test_kill_process(parent).map_err(io::Error::from),
        ),
        ("connect", TcpStream::connect(address).map(drop)),
        ("listen", TcpListener::bind("127.0.0.1:0").map(drop)),
        ("send", UdpSocket::bind("127.0.0.1:0").map(drop)),
        ("talk to a process", UnixStream::pair().map(drop)),
        ("start a program", Command::new("true").status().map(drop)),
    ];
    let failed = results
        .into_iter()
        .filter_map(|(name, result)| Some((name, result.err()?)));
    failed
        .map(|(name, error)| {
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{name}");
            name
        })
        .collect()
}

#[test]
fn what_a_renderer_needs_still_works() {
    if inside().is_none() {
        assert!(run_inside("what_a_renderer_needs_still_works", "").success());
        return;
    }
    close_sandbox();
    let mut large = vec![1_u8; 64 * 1024 * 1024];
    large.resize(128 * 1024 * 1024, 2);
    assert_eq!(large.last(), Some(&2));
    drop(large);
    let small: Vec<String> = (0..100_000).map(|number| number.to_string()).collect();
    let map: HashMap<&str, usize> = small.iter().map(String::as_str).zip(0..).collect();
    assert_eq!(map["99999"], 99_999);
    assert!(SystemTime::now() > SystemTime::UNIX_EPOCH);
    assert!(Instant::now().elapsed().as_secs() < 10);
    assert_eq!(io::stdin().read(&mut [0; 8]).unwrap(), 0);
    io::stdout().write_all(b"output\n").unwrap();
    io::stderr().write_all(b"error\n").unwrap();
    let thread = std::thread::Builder::new()
        .name("large".into())
        .stack_size(128 * 1024 * 1024)
        .spawn(|| {
            // The sandbox is closed there too.
            File::open("/etc/passwd").is_err()
        });
    assert!(thread.unwrap().join().unwrap());
    assert!(std::panic::catch_unwind(|| panic!("expected")).is_err());
}

#[test]
fn memory_is_limited() {
    if inside().is_none() {
        assert!(run_inside("memory_is_limited", "").success());
        return;
    }
    close_sandbox();
    let reserve = |gigabytes: usize| {
        let mut memory: Vec<u8> = Vec::new();
        let result = memory.try_reserve(gigabytes * 1024 * 1024 * 1024);
        // Otherwise the compiler leaves it out.
        black_box(&mut memory);
        result
    };
    assert!(reserve(5).is_err());
    assert!(reserve(1).is_ok());
}
