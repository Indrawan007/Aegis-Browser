//! What happens when something other than the renderer answers the browser, as
//! after an attack on the process of a page.

use std::fs::{self, File, Permissions};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use aegis_core::{Origin, Site, Url};
use aegis_ipc::page::{BrowserToPage, PageToBrowser, PageWishes};
use aegis_ipc::{Channel, PROTOCOL_VERSION};
use aegis_page::{
    Navigation, Page, PageError, PageSize, PageView, PermissionType, Session, SessionOptions,
    Stopper, ViewChange,
};

const TOP: ViewChange = ViewChange::ScrollTo { x: 0, y: 0 };

/// Open a page whose process sends one pixel and then `messages`, whatever the
/// browser asks.
fn open(name: &str, messages: &[(PageToBrowser, &[u8])]) -> Page {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&directory).unwrap();
    let mut channel = Channel::new(
        std::io::empty(),
        File::create(directory.join("messages")).unwrap(),
    );
    let ready = PageToBrowser::Ready {
        version: PROTOCOL_VERSION,
    };
    channel.send(&ready, &[]).unwrap();
    channel.send(&rendered(1, 1), &[1, 2, 3, 4]).unwrap();
    for (message, payload) in messages {
        channel.send(message, payload).unwrap();
    }
    drop(channel);
    let page_program = directory.join("page");
    let script = format!(
        "#!/bin/sh\ncat '{}'\ncat > /dev/null\n",
        directory.join("messages").display()
    );
    fs::write(&page_program, script).unwrap();
    fs::set_permissions(&page_program, Permissions::from_mode(0o755)).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        while reader.read_line(&mut head).is_ok_and(|read| read > 2) {}
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").unwrap();
    });
    let options = SessionOptions {
        page_program,
        ..SessionOptions::default()
    };
    let size = PageSize {
        width: 1,
        height: 1,
        full_page: false,
    };
    let session = Session::new(options).unwrap();
    let page = session.open(&Url::parse(&url).unwrap(), size, &Stopper::default());
    server.join().unwrap();
    page.expect("page")
}

fn rendered(width: u32, height: u32) -> PageToBrowser {
    PageToBrowser::Rendered {
        width,
        height,
        view: PageView::default(),
        wishes: PageWishes::default(),
    }
}

#[test]
fn open_pages_cannot_choose_their_size() {
    let mut page = open(
        "size",
        &[(rendered(1, 1), &[5; 4]), (rendered(2, 1), &[0; 8])],
    );
    assert!(page.change_view(TOP).unwrap());
    assert_eq!(page.image.to_rgba8(), [5; 4]);
    let result = page.change_view(TOP);
    assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");
}

#[test]
fn open_pages_cannot_paint_outside_of_the_picture() {
    let moved = |left, top, width, height| PageToBrowser::Moved {
        left,
        top,
        width,
        height,
        wishes: PageWishes::default(),
    };
    let mut page = open("moved", &[(moved(0, 0, 1, 1), &[7; 4])]);
    assert!(page.run().unwrap());
    assert_eq!(page.image.to_rgba8(), [7; 4]);
    for (index, (message, pixels)) in [
        (moved(1, 0, 1, 1), &[0; 4][..]),
        (moved(0, u32::MAX, 1, 1), &[0; 4]),
        (moved(0, 0, 2, 1), &[0; 8]),
        (moved(0, 0, 0, 0), &[]),
        (moved(0, 0, 1, 1), &[0; 8]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut page = open(&format!("moved{index}"), &[(message, pixels)]);
        let result = page.run();
        assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");
    }
}

#[test]
fn open_pages_cannot_pretend_to_be_others() {
    let answer = |url: &str| {
        let url = Url::parse(url).unwrap();
        let wishes = PageWishes {
            navigations: vec![Navigation::Show { url, replace: true }],
            ..PageWishes::default()
        };
        PageToBrowser::Unchanged(wishes)
    };
    for (name, url) in [
        ("other", "https://bank.example/"),
        ("local", "file:///etc/passwd"),
        ("data", "data:text/html,x"),
    ] {
        let mut page = open(name, &[(answer(url), &[])]);
        let result = page.run();
        assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");
        assert!(page.take_navigations().is_empty());
    }
}

#[test]
fn open_pages_cannot_stay_at_the_old_size() {
    let unchanged = PageToBrowser::Unchanged(PageWishes::default());
    let mut page = open("resize", &[(unchanged.clone(), &[]), (unchanged, &[])]);
    assert!(!page.run().unwrap());
    let result = page.change_view(ViewChange::Resize {
        width: 2,
        height: 1,
    });
    assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");
}

#[test]
fn open_pages_must_answer_the_question() {
    let mut page = open("link", &[(PageToBrowser::Link(None), &[])]);
    let result = page.change_view(TOP);
    assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");

    let mut page = open("view", &[(PageToBrowser::Console("text".into()), &[])]);
    let result = page.link_at(0, 0);
    assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");

    // Pixels where none belong.
    let mut page = open("pixels", &[(rendered(1, 1), &[0; 4])]);
    let result = page.link_at(0, 0);
    assert!(matches!(result, Err(PageError::Ipc(_))), "{result:?}");
}

#[test]
fn open_pages_cannot_use_the_clipboard_or_send_anything() {
    let copied = PageWishes {
        copied: Some("rm -rf ~".into()),
        ..PageWishes::default()
    };
    let submit = PageWishes {
        navigations: vec![Navigation::Submit {
            url: Url::parse("https://bank.example/").unwrap(),
            content_type: "application/json".into(),
            body: "{}".into(),
        }],
        ..PageWishes::default()
    };
    for (name, wishes) in [("copied", copied.clone()), ("submit", submit)] {
        let mut page = open(name, &[(PageToBrowser::Unchanged(wishes), &[])]);
        let result = page.run();
        assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");
        assert!(page.take_navigations().is_empty());
    }
    // The user asked for it.
    let mut page = open("copy", &[(PageToBrowser::Unchanged(copied), &[])]);
    assert_eq!(page.copy(false).unwrap().0.as_deref(), Some("rm -rf ~"));
}

/// A page process that records everything the browser writes to it, so a
/// test can read back what an open page was told.
struct Recording {
    directory: PathBuf,
}

impl Recording {
    fn start(name: &str) -> Self {
        let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir_all(&directory).unwrap();
        let mut channel = Channel::new(
            std::io::empty(),
            File::create(directory.join("messages")).unwrap(),
        );
        let ready = PageToBrowser::Ready {
            version: PROTOCOL_VERSION,
        };
        channel.send(&ready, &[]).unwrap();
        channel.send(&rendered(1, 1), &[1, 2, 3, 4]).unwrap();
        let unchanged = PageToBrowser::Unchanged(PageWishes::default());
        channel.send(&unchanged, &[]).unwrap();
        channel.send(&unchanged, &[]).unwrap();
        drop(channel);
        let page_program = directory.join("page");
        let script = format!(
            "#!/bin/sh\ncat '{}'\ncat > '{}'\n",
            directory.join("messages").display(),
            directory.join("received").display()
        );
        fs::write(&page_program, script).unwrap();
        fs::set_permissions(&page_program, Permissions::from_mode(0o755)).unwrap();
        Self { directory }
    }

    fn page_program(&self) -> PathBuf {
        self.directory.join("page")
    }

    /// The `granted` list of every `Continue` the browser sent, in order.
    /// The process may still be flushing its input recording, so retry.
    fn grants(&self) -> Vec<Vec<PermissionType>> {
        let mut granted = Vec::new();
        for _ in 0..100 {
            granted.clear();
            if let Ok(file) = File::open(self.directory.join("received")) {
                let mut channel = Channel::new(file, std::io::sink());
                while let Ok((message, _)) = channel.receive::<BrowserToPage>(|_| 1 << 20) {
                    if let BrowserToPage::Continue { granted: sent, .. } = message {
                        granted.push(sent);
                    }
                }
            }
            if granted.len() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        granted
    }
}

#[test]
fn revoking_a_permission_reaches_the_open_page() {
    let recording = Recording::start("revoke");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        while reader.read_line(&mut head).is_ok_and(|read| read > 2) {}
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").unwrap();
    });
    let options = SessionOptions {
        page_program: recording.page_program(),
        ..SessionOptions::default()
    };
    let size = PageSize {
        width: 1,
        height: 1,
        full_page: false,
    };
    let session = Session::new(options).unwrap();
    let site = Site::from_url(&url).unwrap();
    let origin = Origin::from_url(&url);
    session
        .grant_permission(&site, &origin, PermissionType::Camera, None)
        .unwrap();
    let mut page = session
        .open(&url, size, &Stopper::default())
        .expect("page");
    server.join().unwrap();

    // The first interaction carries the grant...
    assert!(!page.change_view(TOP).unwrap());
    // ...and revoking takes it from the open page, without a reload.
    session
        .revoke_permission(&site, &origin, PermissionType::Camera)
        .unwrap();
    assert!(!page.change_view(TOP).unwrap());
    drop(page);

    assert_eq!(
        recording.grants(),
        [vec![PermissionType::Camera], Vec::new()]
    );
}
