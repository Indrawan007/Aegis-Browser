//! End-to-end tests against a local HTTP server.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use aegis_compositor::Rgba;
use aegis_core::{Origin, Site, SiteSettings, Url};
use aegis_page::{
    ClickKind, FormData, Key, KeyPress, Navigation, Page, PageError, PageSize, PermissionType,
    Session, SessionOptions, Stopper, TabStorage, ViewChange, Visit,
};
use aegis_snapshot::{Snapshot, SnapshotError, SnapshotOptions, encode_png, snapshot};

const RED: Rgba = Rgba::new(255, 0, 0, 255);
const GREEN: Rgba = Rgba::new(0, 255, 0, 255);
const BLUE: Rgba = Rgba::new(0, 0, 255, 255);

struct Server {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Serve `(path, content type, body)` routes; anything else is a 404.
    fn start(routes: Vec<(&'static str, &'static str, String)>) -> Self {
        let routes = routes
            .into_iter()
            .map(|(path, mime, body)| (path, mime, body.into_bytes()))
            .collect();
        Self::start_binary(routes)
    }

    fn start_binary(routes: Vec<(&'static str, &'static str, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        // Connections can stay open without a request, so each has a thread.
        let serve = move |mut stream: TcpStream| {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut head = String::new();
            while reader.read_line(&mut head).is_ok_and(|read| read > 2) {}
            let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
            let length = head.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                let is_length = name.eq_ignore_ascii_case("content-length");
                is_length.then(|| value.trim().parse().expect("length"))
            });
            let mut sent = vec![0; length.unwrap_or(0)];
            reader.read_exact(&mut sent).expect("body");
            let route = routes.iter().find(|(candidate, _, _)| *candidate == path);
            let (status, mime, body) = match route {
                Some((_, mime, body)) => ("200 OK", *mime, body.as_slice()),
                None => ("404 Not Found", "text/html", &b"missing"[..]),
            };
            let sent = String::from_utf8_lossy(&sent);
            log.lock().unwrap().push(path + &sent);
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(body);
        };
        let serve = Arc::new(serve);
        std::thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                let serve = Arc::clone(&serve);
                std::thread::spawn(move || serve(stream));
            }
        });
        Self { port, requests }
    }

    fn page(html: &str) -> Self {
        Self::start(vec![("/", "text/html", html.to_owned())])
    }

    fn url(&self) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}/", self.port)).unwrap()
    }

    /// All requests, sorted, as many arrive at the same time.
    fn requests(&self) -> Vec<String> {
        let mut requests = self.requests.lock().unwrap().clone();
        requests.sort();
        requests
    }
}

fn options() -> SnapshotOptions {
    SnapshotOptions {
        width: 200,
        height: 150,
        page_program: env!("CARGO_BIN_EXE_aegis-snapshot").into(),
        ..SnapshotOptions::default()
    }
}

fn render(server: &Server) -> Snapshot {
    snapshot(&server.url(), &options()).expect("snapshot")
}

const BOX_CSS: &str = "body { margin: 0; } div { width: 100px; height: 50px; }
    .red { background-color: #ff0000; } .green { background-color: #00ff00; }
    .blue { background-color: #0000ff; }";

#[test]
fn renders_page_with_external_css_scripts_and_timers() {
    let server = Server::start(vec![
        (
            "/",
            "text/html; charset=utf-8",
            "<!DOCTYPE html><html><head><link rel=stylesheet href=/site.css></head>\
             <body><div id=box class=red></div><noscript><div class=red></div></noscript>\
             <script src=app.js></script></body></html>"
                .to_owned(),
        ),
        ("/site.css", "text/css", BOX_CSS.to_owned()),
        (
            "/app.js",
            "text/javascript",
            "document.getElementById('box').className = 'green';
             console.log('ready');
             setTimeout(function () {
                 var late = document.createElement('div');
                 late.className = 'blue';
                 document.body.appendChild(late);
             }, 100);"
                .to_owned(),
        ),
    ]);

    let page = render(&server);

    assert_eq!(page.status, 200);
    assert_eq!((page.image.width(), page.image.height()), (200, 150));
    assert_eq!(page.image.pixel(10, 10), Some(GREEN));
    assert_eq!(page.image.pixel(10, 60), Some(BLUE));
    assert_eq!(page.image.pixel(150, 10), Some(Rgba::WHITE));
    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
    assert_eq!(page.console.len(), 1);
    assert!(page.console[0].contains("ready"));

    let png = encode_png(&page.image).expect("encode");
    let mut reader = png::Decoder::new(Cursor::new(png))
        .read_info()
        .expect("valid PNG");
    let mut pixels = vec![0; page.image.to_rgba8().len()];
    reader.next_frame(&mut pixels).expect("image data");
    assert_eq!(pixels, page.image.to_rgba8());
}

#[test]
fn external_and_embedded_styles_keep_document_order() {
    let html =
        |head: &str| format!("<html><head>{head}</head><body><div id=box></div></body></html>");
    let base = format!("<style>{BOX_CSS}</style>");
    let link = "<link rel=stylesheet href=/a.css>";
    let embedded = "<style>#box { background-color: #0000ff; }</style>";
    for (head, expected) in [
        (format!("{base}{link}{embedded}"), BLUE),
        (format!("{base}{embedded}{link}"), GREEN),
    ] {
        let server = Server::start(vec![
            ("/", "text/html", html(&head)),
            (
                "/a.css",
                "text/css",
                "#box { background-color: #00ff00; }".to_owned(),
            ),
        ]);
        assert_eq!(render(&server).image.pixel(10, 10), Some(expected));
    }
}

#[test]
fn skips_stylesheets_that_do_not_apply_and_reports_missing_ones() {
    let server = Server::page(
        "<html><head><link rel=stylesheet media=print href=/print.css>\
         <link rel='alternate stylesheet' href=/alternate.css>\
         <link rel=icon href=/icon.png>\
         <link rel=stylesheet media=screen href=/missing.css></head><body>x</body></html>",
    );

    let page = render(&server);

    assert_eq!(server.requests(), ["/", "/missing.css"]);
    assert_eq!(page.warnings.len(), 1, "{:?}", page.warnings);
    assert!(page.warnings[0].contains("HTTP 404"));
}

#[test]
fn blocked_tracker_is_never_contacted() {
    let tracker = Server::start(vec![(
        "/track.js",
        "text/javascript",
        "document.getElementById('box').className = 'red';".to_owned(),
    )]);
    // `localhost` and `127.0.0.1` are different sites served by one machine.
    let server = Server::page(&format!(
        "<html><head><style>{BOX_CSS}</style></head><body><div id=box class=green></div>\
         <script src='http://localhost:{}/track.js'></script></body></html>",
        tracker.port
    ));

    let unblocked = render(&server);
    assert_eq!(unblocked.image.pixel(10, 10), Some(RED));
    assert_eq!(tracker.requests(), ["/track.js"]);

    let blocked = snapshot(
        &server.url(),
        &SnapshotOptions {
            blocked_domains: vec!["localhost".to_owned()],
            ..options()
        },
    )
    .expect("snapshot");
    assert_eq!(blocked.image.pixel(10, 10), Some(GREEN));
    assert_eq!(tracker.requests().len(), 1);
    assert!(blocked.warnings.iter().any(|line| line.contains("Tracker")));

    // Exceptions win, and the site of a tracker itself keeps working.
    let own = SnapshotOptions {
        blocked_domains: vec!["localhost".to_owned()],
        ..options()
    };
    let excepted = SnapshotOptions {
        allowed_domains: own.blocked_domains.clone(),
        ..own.clone()
    };
    snapshot(&server.url(), &excepted).expect("snapshot");
    assert_eq!(tracker.requests().len(), 2);
    let mut url = tracker.url();
    url.set_host(Some("localhost")).unwrap();
    url.set_path("/missing");
    snapshot(&url, &own).expect("snapshot");
    assert_eq!(tracker.requests().len(), 3);
}

#[test]
fn full_page_grows_the_image() {
    let server = Server::page(&format!(
        "<html><head><style>{BOX_CSS} #tall {{ height: 700px; }}</style></head>\
         <body><div id=tall class=red></div><div class=blue></div></body></html>"
    ));

    assert_eq!(render(&server).image.height(), 150);

    let page = snapshot(
        &server.url(),
        &SnapshotOptions {
            full_page: true,
            ..options()
        },
    )
    .expect("snapshot");
    assert_eq!(page.image.height(), 750);
    assert_eq!(page.image.pixel(10, 740), Some(BLUE));
}

#[test]
fn rejects_unsupported_input() {
    let file = Url::parse("file:///etc/passwd").unwrap();
    assert!(matches!(
        snapshot(&file, &options()),
        Err(SnapshotError::UnsupportedUrl(_))
    ));

    let server = Server::start(vec![("/", "application/pdf", "%PDF".to_owned())]);
    assert!(matches!(
        snapshot(&server.url(), &options()),
        Err(SnapshotError::UnsupportedContentType(_))
    ));
    assert!(matches!(
        snapshot(
            &server.url(),
            &SnapshotOptions {
                width: 0,
                ..options()
            }
        ),
        Err(SnapshotError::InvalidViewport)
    ));
}

#[test]
fn command_writes_an_image_and_only_debug_builds_can_leave_out_the_sandbox() {
    let server = Server::page("<html><body>hello</body></html>");
    let dir = tempfile::tempdir().expect("tempdir");
    let run = |name: &str, flags: &[&str]| {
        let output = dir.path().join(name);
        let status = Command::new(env!("CARGO_BIN_EXE_aegis-snapshot"))
            .args(flags)
            .arg(server.url().as_str())
            .arg(&output)
            .status()
            .expect("run");
        assert_eq!(output.exists(), status.success());
        std::fs::read(output).ok()
    };

    let image = run("sandbox.png", &[]).expect("an image");
    assert_eq!(server.requests().len(), 1);
    let opted_out = run("no-sandbox.png", &["--no-sandbox"]);
    assert_eq!(opted_out, cfg!(debug_assertions).then_some(image));
    assert_eq!(
        server.requests().len(),
        1 + usize::from(cfg!(debug_assertions))
    );
}

#[test]
fn nothing_is_loaded_without_a_page_process() {
    let server = Server::page("<html><body>hello</body></html>");
    let options = SnapshotOptions {
        page_program: "/bin/false".into(),
        ..options()
    };
    let result = snapshot(&server.url(), &options);
    assert!(matches!(result, Err(SnapshotError::Ipc(_))), "{result:?}");
    assert!(server.requests().is_empty());
}

#[test]
fn images_load_once_and_obey_the_tracker_policy() {
    let mut red_pixel = Vec::new();
    let mut encoder = png::Encoder::new(&mut red_pixel, 1, 1);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().expect("header");
    writer.write_image_data(&[255, 0, 0]).expect("pixels");
    writer.finish().expect("finish");

    let tracker = Server::start_binary(vec![("/pixel.png", "image/png", red_pixel.clone())]);
    let html = format!(
        "<html><body style='margin:0'><img src=/red.png width=100 height=50>\
         <img src=/red.png width=50 height=50><img src=/missing.png width=1 height=1>\
         <img src='http://localhost:{}/pixel.png' style='position:absolute;left:0;top:60px'>\
         <img width=1 height=1></body></html>",
        tracker.port
    );
    let server = Server::start_binary(vec![
        ("/", "text/html", html.into_bytes()),
        // Servers get types wrong; the data decides.
        ("/red.png", "text/plain", red_pixel),
    ]);

    let page = snapshot(
        &server.url(),
        &SnapshotOptions {
            blocked_domains: vec!["localhost".to_owned()],
            ..options()
        },
    )
    .expect("snapshot");

    assert_eq!(page.image.pixel(99, 49), Some(RED));
    assert_eq!(page.image.pixel(120, 10), Some(RED));
    // Nothing shows in place of the tracker.
    assert_eq!(page.image.pixel(0, 60), Some(Rgba::WHITE));
    assert_eq!(page.image.pixel(50, 100), Some(Rgba::WHITE));
    assert_eq!(server.requests(), ["/", "/missing.png", "/red.png"]);
    assert!(tracker.requests().is_empty());
    assert_eq!(page.warnings.len(), 2, "{:?}", page.warnings);
    assert!(page.warnings[0].contains("HTTP 404"));
    assert!(page.warnings[1].contains("Tracker"));
}

#[test]
fn svg_files_and_elements_are_drawn_without_loading_anything() {
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            "<html><body style='margin:0'><img src=/red.svg width=100 height=50>\
             <svg width=50 height=50><rect width=50 height=50 fill=red /></svg></body></html>"
                .to_owned(),
        ),
        (
            "/red.svg",
            "image/svg+xml",
            "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='5'>\
             <rect width='10' height='5' fill='red'/>\
             <image href='/other.png' width='10' height='5'/></svg>"
                .to_owned(),
        ),
    ]);

    let page = render(&server);

    assert_eq!(page.image.pixel(50, 25), Some(RED));
    assert_eq!(page.image.pixel(125, 25), Some(RED));
    assert_eq!(server.requests(), ["/", "/red.svg"]);
    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
}

#[test]
fn style_images_are_loaded_relative_to_their_stylesheet() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>\
        <rect width='10' height='10' fill='red'/></svg>";
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            "<link rel=stylesheet href=/css/site.css><style>#b { background: url(own.svg) }</style>
             <div id=a></div><div id=b></div><div id=c></div><div id=d></div>
             <img src=own.svg style='display: none'>"
                .to_owned(),
        ),
        (
            "/css/site.css",
            "text/css",
            "body { margin: 0 } div { width: 100px; height: 20px }
             #a { background: url('../img/a.svg') } #c { mask: url(gone.svg); background: red }
             #d { background: url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' \
                  width='10' height='10'%3E%3Crect width='10' height='10' fill='red'/%3E%3C/svg%3E\") }
             .unused { background: url(unused.svg) }"
                .to_owned(),
        ),
        ("/img/a.svg", "image/svg+xml", svg.to_owned()),
        ("/own.svg", "image/svg+xml", svg.to_owned()),
    ]);

    let page = render(&server);

    assert_eq!(page.image.pixel(50, 10), Some(RED));
    assert_eq!(page.image.pixel(50, 30), Some(RED));
    assert_eq!(page.image.pixel(50, 50), Some(Rgba::WHITE));
    assert_eq!(page.image.pixel(50, 70), Some(RED));
    let expected = [
        "/",
        "/css/gone.svg",
        "/css/site.css",
        "/img/a.svg",
        "/own.svg",
    ];
    assert_eq!(server.requests(), expected);
    assert_eq!(page.warnings.len(), 1, "{:?}", page.warnings);
}

#[test]
fn scripts_fetch_data_but_not_from_servers_that_do_not_agree() {
    let other = Server::start(vec![("/data.json", "application/json", "[1]".to_owned())]);
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            format!(
                "<html><head><style>{BOX_CSS}</style></head><body><div id=a></div><div id=b></div>
                 <script>
                 fetch('/data.json').then((response) => response.json())
                   .then((data) => {{ document.getElementById('a').className = data.color; }});
                 fetch('http://localhost:{}/data.json')
                   .then(() => {{ document.getElementById('b').className = 'red'; }})
                   .catch(() => {{ document.getElementById('b').className = 'blue'; }});
                 </script></body></html>",
                other.port
            ),
        ),
        (
            "/data.json",
            "application/json",
            "{\"color\":\"green\"}".to_owned(),
        ),
    ]);

    let page = render(&server);

    assert_eq!(page.image.pixel(10, 10), Some(GREEN));
    assert_eq!(page.image.pixel(10, 60), Some(BLUE));
    assert_eq!(server.requests(), ["/", "/data.json"]);
    assert_eq!(other.requests(), ["/data.json"]);
    assert_eq!(page.warnings.len(), 1, "{:?}", page.warnings);
    assert!(page.warnings[0].contains("does not allow this page"));
}

#[test]
fn modules_load_from_servers_that_agree() {
    let other = Server::start(vec![(
        "/lib.js",
        "text/javascript",
        "document.getElementById('b').className = 'red';".to_owned(),
    )]);
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            format!(
                "<html><head><style>{BOX_CSS}</style>
                 <script type=module src=/js/app.js></script>
                 <script type=module>import 'http://localhost:{}/lib.js';</script>
                 <script type=module>import '/page.txt';</script></head>
                 <body><div id=a></div><div id=b class=blue></div></body></html>",
                other.port
            ),
        ),
        (
            "/js/app.js",
            "text/javascript",
            "import { color } from './color.js';
             const request = new XMLHttpRequest();
             request.onload = async () => {
                 const { show } = await import('./show.js');
                 show(color, request.responseText);
             };
             request.open('GET', '/id.txt');
             request.send();"
                .to_owned(),
        ),
        (
            "/js/color.js",
            "text/javascript",
            "export const color = 'green';".to_owned(),
        ),
        (
            "/js/show.js",
            "application/javascript",
            "export const show = (color, id) => { document.getElementById(id).className = color; };"
                .to_owned(),
        ),
        ("/id.txt", "text/plain", "a".to_owned()),
        ("/page.txt", "text/plain", "document.body.remove()".to_owned()),
    ]);

    let page = render(&server);

    assert_eq!(page.image.pixel(10, 10), Some(GREEN), "{:?}", page.warnings);
    assert_eq!(page.image.pixel(10, 60), Some(BLUE));
    assert_eq!(
        server.requests(),
        [
            "/",
            "/id.txt",
            "/js/app.js",
            "/js/color.js",
            "/js/show.js",
            "/page.txt"
        ]
    );
    assert_eq!(other.requests(), ["/lib.js"]);
    let has = |text: &str| page.warnings.iter().any(|warning| warning.contains(text));
    assert!(has("does not allow this page"), "{:?}", page.warnings);
    assert!(
        has("wrong content type `text/plain`"),
        "{:?}",
        page.warnings
    );
}

/// Serves `page`, and other files only when three requests for files with the
/// same start of the name are there at the same time.
fn start_meeting_server(page: &'static str) -> Url {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let arrived = Arc::new((Mutex::new(HashMap::new()), Condvar::new()));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let arrived = Arc::clone(&arrived);
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut head = String::new();
                while reader.read_line(&mut head).is_ok_and(|read| read > 2) {}
                let path = head.split(' ').nth(1).unwrap_or_default();
                let (group, number) = path[1..].split_once('-').unwrap_or_default();
                let (counts, changed) = &*arrived;
                let is_met = path == "/" || {
                    let mut counts = counts.lock().unwrap();
                    *counts.entry(group.to_owned()).or_insert(0) += 1;
                    changed.notify_all();
                    let limit = Duration::from_secs(5);
                    let wait = changed.wait_timeout_while(counts, limit, |it| it[group] < 3);
                    !wait.unwrap().1.timed_out()
                };
                let status = if is_met { "200 OK" } else { "503 Too Late" };
                let (mime, body) = match group {
                    "" => ("text/html", page.to_owned()),
                    "style" => ("text/css", format!("#s{number} {{ background: #00ff00 }}")),
                    "script" => {
                        // The last one answers first.
                        let late = 200 - 50 * number.parse::<u64>().unwrap();
                        std::thread::sleep(Duration::from_millis(late));
                        ("text/javascript", format!("order.push({number})"))
                    }
                    "module" => ("text/javascript", format!("export const n = {number};")),
                    "data" => ("text/plain", number.to_owned()),
                    _ => (
                        "image/svg+xml",
                        "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>\
                         <rect width='10' height='10' fill='#00ff00'/></svg>"
                            .to_owned(),
                    ),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap()
}

#[test]
fn files_load_at_the_same_time_and_scripts_keep_their_order() {
    let url = start_meeting_server(
        "<html><head><style>body { margin: 0 } div { height: 10px } img { display: block }</style>
         <link rel=stylesheet href=style-1><link rel=stylesheet href=style-2>
         <link rel=stylesheet href=style-3>
         <script>const order = []</script>
         <script src=script-1></script><script src=script-2></script><script src=script-3></script>
         <script type=module>
         import { n as a } from './module-1';
         import { n as b } from './module-2';
         import { n as c } from './module-3';
         const names = ['data-1', 'data-2', 'data-3'];
         const texts = names.map((name) => fetch(name).then((response) => response.text()));
         console.log(order.join(), a, b, c, (await Promise.all(texts)).join());
         </script></head>
         <body><div id=s1></div><div id=s2></div><div id=s3></div>
         <img src=image-1><img src=image-2><img src=image-3></body></html>",
    );

    let page = snapshot(&url, &options()).expect("snapshot");

    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
    assert_eq!(page.console, ["Log: 1,2,3 1 2 3 1,2,3"]);
    for y in [5, 15, 25, 35, 45, 55] {
        assert_eq!(page.image.pixel(5, y), Some(GREEN), "{y}");
    }
}

fn session() -> Session {
    Session::new(SessionOptions {
        page_program: options().page_program,
        ..SessionOptions::default()
    })
    .expect("session")
}

const SIZE: PageSize = PageSize {
    width: 100,
    height: 100,
    full_page: false,
};

fn open(server: &Server) -> Page {
    let page = session().open(&server.url(), SIZE, &Stopper::default());
    page.expect("page")
}

#[test]
fn open_pages_scroll_and_resize() {
    let server = Server::page(
        "<html><head><title> A \n page </title><style>
         body { margin: 0 } div { height: 300px; background: #ff0000 }
         #b { background: #00ff00 } @media (max-width: 60px) { #a { background: #0000ff } }
         </style></head><body><div id=a></div><a name='the end'></a><div id=b></div></body></html>",
    );
    let mut page = open(&server);
    assert_eq!(page.view.title, "A page");
    assert_eq!((page.view.width, page.view.height), (100, 600));
    assert_eq!(page.image.pixel(5, 50), Some(RED));

    let mut scroll = |change| {
        page.change_view(change).expect("view");
        (page.view.scroll_y, page.image.pixel(5, 50).unwrap())
    };
    let by = |dy| ViewChange::ScrollAt {
        x: 5,
        y: 5,
        dx: 0,
        dy,
    };
    assert_eq!(scroll(by(280)), (280, GREEN));
    assert_eq!(scroll(by(-1000)), (0, RED));
    assert_eq!(
        scroll(ViewChange::ScrollTo { x: 0, y: u32::MAX }),
        (500, GREEN)
    );
    let to = |fragment: &str| ViewChange::ScrollToFragment(fragment.into());
    assert_eq!(scroll(to("a")), (0, RED));
    assert_eq!(scroll(to("the%20end")), (300, GREEN));
    assert_eq!(scroll(to("unknown")), (300, GREEN));
    assert_eq!(scroll(to("")), (0, RED));

    let (width, height) = (50, 70);
    page.change_view(ViewChange::Resize { width, height })
        .expect("resize");
    assert_eq!((page.image.width(), page.image.height()), (50, 70));
    assert_eq!(page.image.pixel(5, 50), Some(BLUE));
    let result = page.change_view(ViewChange::Resize { width: 0, height });
    assert!(matches!(result, Err(PageError::InvalidViewport)));
}

#[test]
fn links_are_found_and_can_be_followed() {
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            "<html><head><style>body { margin: 0 } a { display: block; height: 20px }</style></head>
             <body><a href='next?a b#c'><b>here</b></a><a href=mailto:a@b.example>mail</a>
             <a>none</a></body></html>"
                .to_owned(),
        ),
        ("/next?a%20b", "text/html", "<p>next</p>".to_owned()),
    ]);
    let session = session();
    let mut page = session
        .open(&server.url(), SIZE, &Stopper::default())
        .expect("page");
    let mut link = |y| page.link_at(5, y).expect("link").map(String::from);
    let next = format!("{}next?a%20b#c", server.url());
    assert_eq!(link(5), Some(next.clone()));
    assert_eq!(link(25).as_deref(), Some("mailto:a@b.example"));
    assert_eq!(link(45), None);
    assert_eq!(link(5000), None);

    let next = Url::parse(&next).unwrap();
    let page = session.open(&next, SIZE, &Stopper::default());
    assert_eq!(page.expect("next page").status, 200);
}

#[test]
fn stopped_pages_do_not_answer() {
    let server = Server::page("<p>text</p>");
    let stopper = Stopper::default();
    let mut page = session().open(&server.url(), SIZE, &stopper).expect("page");
    stopper.stop();
    assert!(page.link_at(5, 5).is_err());
    assert!(
        page.change_view(ViewChange::ScrollTo { x: 0, y: 0 })
            .is_err()
    );
}

#[test]
fn pages_can_be_stopped_while_a_server_does_not_answer() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let stopper = Stopper::default();
    let from_window = stopper.clone();
    let window = std::thread::spawn(move || {
        let connection = listener.accept();
        from_window.stop();
        connection
    });
    let result = session().open(&Url::parse(&url).unwrap(), SIZE, &stopper);
    assert!(matches!(result.err(), Some(PageError::Stopped)));
    drop(window.join().unwrap());
}

#[test]
fn pages_of_a_session_share_cookies() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut head = String::new();
            while reader.read_line(&mut head).is_ok_and(|read| read > 2) {}
            let is_known = head.to_lowercase().contains("cookie: visited=yes");
            let body = format!("<title>{}</title>", if is_known { "again" } else { "new" });
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: visited=yes\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let url = Url::parse(&url).unwrap();
    let title = |session: &Session| {
        let page = session.open(&url, SIZE, &Stopper::default());
        page.expect("page").view.title
    };
    let shared = session();
    assert_eq!(title(&shared), "new");
    assert_eq!(title(&shared), "again");
    assert_eq!(title(&session()), "new");

    let site = Site::from_url(&url).unwrap();
    let settings = |cookies| SiteSettings {
        cookies,
        ..SiteSettings::default()
    };
    shared.set_site_settings(&site, settings(false)).unwrap();
    assert_eq!(title(&shared), "new");
    // The old cookie is not lost, only out of use.
    assert_eq!(shared.site_usage(&site).unwrap().cookies, 1);
    shared.set_site_settings(&site, settings(true)).unwrap();
    assert_eq!(title(&shared), "again");
    shared.delete_stored_data(&site).unwrap();
    assert_eq!(title(&shared), "new");
}

#[test]
fn sites_can_be_kept_from_storing_anything() {
    let server = Server::page(NOTES);
    let session = session();
    let site = Site::from_url(&server.url()).unwrap();
    let settings = SiteSettings {
        cookies: false,
        ..SiteSettings::default()
    };
    session.set_site_settings(&site, settings).unwrap();
    let tab = TabStorage::default();
    for visits in 1..3 {
        let visit = Visit {
            tab: tab.clone(),
            ..Visit::new(server.url())
        };
        let page = session.visit(&visit, SIZE, &Stopper::default());
        let mut page = page.expect("page");
        // A tab can still remember something until it closes.
        let line = format!("Log: 0>1 | {}>{visits} |  | ", visits - 1);
        assert_eq!(page.console(), [line]);
        // The page can use its storage as long as it is open.
        page.click(5, 5).expect("page");
        assert_eq!(page.console()[1], "Log: 1 1");
    }
    let usage = session.site_usage(&site).unwrap();
    assert_eq!((usage.cookies, usage.bytes, usage.choices), (0, 0, 1));
}

#[test]
fn scripts_can_be_turned_off_for_a_site() {
    let html = format!(
        "<html><head><style>{BOX_CSS} body {{ font-size: 0; }}</style></head><body>\
         <div class=green onclick=\"this.className = 'red'\"></div>\
         <noscript><a href=/next><div class=blue></div></a><img src=/pixel.png></noscript>\
         <script src=/app.js></script></body></html>"
    );
    let script = "document.title = 'scripts'; navigator.geolocation.getCurrentPosition(() => {});";
    let server = Server::start(vec![
        ("/", "text/html", html),
        ("/app.js", "text/javascript", script.to_owned()),
    ]);
    let session = session();
    let open = || {
        let page = session.open(&server.url(), SIZE, &Stopper::default());
        page.expect("page")
    };
    let mut page = open();
    assert_eq!(page.view.title, "scripts");
    assert_eq!(page.refused(), [PermissionType::Geolocation]);
    page.click(10, 10).expect("page");
    assert_eq!(page.image.pixel(10, 10), Some(RED));
    assert_eq!(
        page.image.pixel(10, 60),
        Some(Rgba::new(255, 255, 255, 255))
    );
    // What is only for browsers without scripts is not loaded.
    assert_eq!(server.requests(), ["/", "/app.js"]);

    let site = Site::from_url(&server.url()).unwrap();
    let settings = SiteSettings {
        scripts: false,
        ..SiteSettings::default()
    };
    session.set_site_settings(&site, settings).unwrap();
    let mut page = open();
    assert_eq!(page.view.title, "");
    assert!(!page.click(10, 10).expect("page"));
    assert_eq!(page.image.pixel(10, 10), Some(GREEN));
    assert_eq!(page.image.pixel(10, 60), Some(BLUE));
    page.click(10, 60).expect("page");
    let navigations = page.take_navigations();
    assert!(
        matches!(&navigations[..], [Navigation::Open { url, .. }] if url.path() == "/next"),
        "{navigations:?}"
    );
    assert_eq!(server.requests(), ["/", "/", "/app.js", "/pixel.png"]);
}

#[test]
fn trackers_can_be_allowed_for_a_site() {
    let tracker = Server::start(vec![("/t.js", "text/javascript", String::new())]);
    let server = Server::page(&format!(
        "<script src='http://localhost:{0}/t.js'></script><img src='http://localhost:{0}/i'>",
        tracker.port
    ));
    let session = Session::new(SessionOptions {
        page_program: options().page_program,
        blocked_domains: vec!["localhost".to_owned()],
        ..SessionOptions::default()
    })
    .expect("session");
    let blocked = || {
        let page = session.open(&server.url(), SIZE, &Stopper::default());
        page.expect("page").blocked_trackers().hosts()
    };
    assert_eq!(blocked(), [("localhost".to_owned(), 2)]);
    assert!(tracker.requests().is_empty());
    let settings = SiteSettings {
        blocks_trackers: false,
        ..SiteSettings::default()
    };
    let site = Site::from_url(&server.url()).unwrap();
    session.set_site_settings(&site, settings).unwrap();
    assert_eq!(blocked(), []);
    assert_eq!(tracker.requests(), ["/i", "/t.js"]);
}

#[test]
fn filter_rules_block_page_subresources_before_the_network() {
    let tracker = Server::start(vec![
        ("/ad.js", "text/javascript", String::new()),
        ("/ok.js", "text/javascript", String::new()),
    ]);
    let server = Server::page(&format!(
        "<script src='http://localhost:{0}/ad.js'></script>\
         <script src='http://localhost:{0}/ok.js'></script>",
        tracker.port
    ));
    let session = Session::new(SessionOptions {
        page_program: options().page_program,
        filters: Some("/ad.js$script".to_owned()),
        ..SessionOptions::default()
    })
    .expect("session");
    let page = session
        .open(&server.url(), SIZE, &Stopper::default())
        .expect("page");
    // Only the unfiltered script was fetched; the filtered one never
    // reached the server, and the page reports it as filter-blocked.
    assert_eq!(tracker.requests(), ["/ok.js"]);
    assert_eq!(
        page.blocked_trackers().filtered_hosts(),
        [("localhost".to_owned(), 1)]
    );

    // Without `blocks_trackers` for the site, filter rules do not block.
    let settings = SiteSettings {
        blocks_trackers: false,
        ..SiteSettings::default()
    };
    let site = Site::from_url(&server.url()).unwrap();
    session.set_site_settings(&site, settings).unwrap();
    let page = session
        .open(&server.url(), SIZE, &Stopper::default())
        .expect("page");
    assert!(page.blocked_trackers().filtered_hosts().is_empty());
    assert_eq!(tracker.requests(), ["/ad.js", "/ok.js", "/ok.js"]);
}

/// Writes its cookies and what is stored to the console, and then adds to it.
const NOTES: &str = "<script>
    const count = (area) => {
      const old = area.getItem('n') ?? 0;
      area.setItem('n', Number(old) + 1);
      return `${old}>${area.n}`;
    };
    const cookies = document.cookie;
    document.cookie = 'mine=1; Max-Age=600';
    document.cookie = 'visited=stolen';
    document.cookie = 'short=1';
    console.log([count(localStorage), count(sessionStorage), cookies, document.cookie].join(' | '));
    addEventListener('click', () => console.log(localStorage.n, localStorage.length));
    </script>";

#[test]
fn data_of_sites_stays_in_the_profile() {
    let server = Server::page(NOTES);
    let directory = tempfile::tempdir().expect("tempdir");
    let session = || {
        Session::new(SessionOptions {
            page_program: options().page_program,
            profile: Some(directory.path().join("profile")),
            ..SessionOptions::default()
        })
        .expect("session")
    };
    let last = |page: &Page| {
        let line = page.console().last().cloned().unwrap_or_default();
        line.trim_start_matches("Log: ").to_owned()
    };
    let open = |session: &Session, tab: &TabStorage| {
        let visit = Visit {
            tab: tab.clone(),
            ..Visit::new(server.url())
        };
        let page = session.visit(&visit, SIZE, &Stopper::default());
        page.expect("page")
    };
    let cookies = "mine=1; visited=stolen; short=1";
    let first = session();
    let tab = TabStorage::default();
    let mut page = open(&first, &tab);
    assert_eq!(last(&page), format!("0>1 | 0>1 |  | {cookies}"));
    let others = [tab, TabStorage::default()].map(|tab| open(&first, &tab));
    let counts = [&others[0], &others[1]].map(last);
    assert_eq!(counts[0], format!("1>2 | 1>2 | {cookies} | {cookies}"));
    assert_eq!(counts[1], format!("2>3 | 0>1 | {cookies} | {cookies}"));
    // The first page sees what the others did.
    page.click(5, 5).expect("page");
    assert_eq!(last(&page), "3 1");
    // Pages keep the profile open too.
    drop((page, others, first));

    let second = session();
    let page = open(&second, &TabStorage::default());
    assert_eq!(last(&page), format!("3>4 | 0>1 | mine=1 | {cookies}"));
    let sites = second.sites().unwrap();
    assert_eq!((sites.len(), sites[0].cookies, sites[0].bytes), (1, 3, 2));
    second.delete_site(&sites[0].site).unwrap();
    let mut page = open(&second, &TabStorage::default());
    assert_eq!(last(&page), format!("0>1 | 0>1 |  | {cookies}"));
    second.delete_everything().unwrap();
    page.click(5, 5).expect("page");
    assert_eq!(last(&page), "undefined 0");
}

/// Let a page run until something is true.
fn run_until(page: &mut Page, mut is_done: impl FnMut(&Page) -> bool) {
    let start = Instant::now();
    while !is_done(page) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{:?} {:?}",
            page.console(),
            page.warnings()
        );
        let wait = page.next_run().expect("something to wait for");
        std::thread::sleep(wait);
        page.run().expect("page");
    }
}

#[test]
fn open_pages_stay_alive() {
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            "<html><head><style>body { margin: 0 } div, img { display: block; height: 20px }
             .on { background: #00ff00 }</style></head>
             <body><div id=timer></div><div id=fetch></div><div id=file></div><div id=late></div>
             <script>
             const turn = (id) => { document.getElementById(id).className = 'on'; };
             const start = performance.now();
             setTimeout(() => {
               turn('timer');
               console.log(performance.now() - start >= 1400 ? 'on time' : 'early');
               fetch('data').then((response) => response.text()).then(turn);
               const style = document.createElement('link');
               style.rel = 'stylesheet';
               style.href = 'late.css';
               style.onload = () => console.log('style');
               const script = document.createElement('script');
               script.src = 'late.js';
               script.onload = () => console.log('script');
               document.head.append(style, script);
               const image = document.createElement('img');
               image.src = 'late.svg';
               image.onload = () => console.log('image', image.naturalWidth);
               document.body.append(image);
             }, 1400);
             </script></body></html>"
                .to_owned(),
        ),
        ("/data", "text/plain", "fetch".to_owned()),
        (
            "/late.css",
            "text/css",
            "#late { background: #0000ff }".to_owned(),
        ),
        ("/late.js", "text/javascript", "turn('file')".to_owned()),
        (
            "/late.svg",
            "image/svg+xml",
            "<svg xmlns='http://www.w3.org/2000/svg' width='30' height='20'>\
             <rect width='30' height='20' fill='#ff0000'/></svg>"
                .to_owned(),
        ),
    ]);
    let mut page = open(&server);
    assert_eq!(page.image.pixel(5, 5), Some(Rgba::WHITE));
    assert_eq!(server.requests(), ["/"]);
    let colors = |page: &Page| [5, 25, 45, 65, 85].map(|y| page.image.pixel(5, y).unwrap());
    run_until(&mut page, |page| {
        colors(page) == [GREEN, GREEN, GREEN, BLUE, RED] && page.console().len() == 4
    });
    let mut console = page.console().to_vec();
    console.sort();
    assert_eq!(
        console,
        ["Log: image 30", "Log: on time", "Log: script", "Log: style"]
    );
    assert!(page.warnings().is_empty(), "{:?}", page.warnings());
    // Nothing is left to do.
    assert!(!page.run().expect("page"));
    assert_eq!(page.next_run(), None);
}

/// A GIF file of one pixel. Each frame has a color of the palette and a duration in
/// hundredths of a second.
fn gif(frames: &[(u8, u8)], is_endless: bool) -> Vec<u8> {
    let mut file = b"GIF89a\x01\0\x01\0\x81\0\0".to_vec();
    file.extend([[255, 0, 0], [0, 255, 0], [0, 0, 255], [0; 3]].concat());
    if is_endless {
        file.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
    }
    for &(color, duration) in frames {
        file.extend([0x21, 0xf9, 4, 4, duration, 0, 0, 0]);
        file.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
        // The codes "clear", the color, and "end", with three bits each.
        file.extend([2, 2, 0x44 | color << 3, 1, 0]);
    }
    file.push(0x3b);
    file
}

#[test]
fn images_move_while_they_are_visible() {
    let html = "<style>body { margin: 0 } img { display: block; width: 50px; height: 50px }
                p { margin: 0; height: 2000px } div { height: 50px; background: url(/b.gif) }
                </style><img src=/a.gif><p></p><div></div><p></p>";
    let server = Server::start_binary(vec![
        ("/", "text/html", html.as_bytes().to_vec()),
        ("/a.gif", "image/gif", gif(&[(0, 5), (1, 5), (2, 5)], false)),
        ("/b.gif", "image/gif", gif(&[(1, 6), (2, 6)], true)),
    ]);
    let mut page = open(&server);
    let color = |page: &Page| page.image.pixel(5, 5).expect("pixel");
    // The next color. Returns `None` if everything stays as it is.
    let next_color = |page: &mut Page| {
        let before = color(page);
        while let Some(wait) = page.next_frame() {
            // Scripts have nothing to do.
            assert_eq!(page.next_run(), None);
            std::thread::sleep(wait);
            if page.run().expect("page") {
                assert_ne!(color(page), before);
                return Some(color(page));
            }
        }
        None
    };
    assert_eq!(color(&page), RED);
    // A slow computer can skip the green one.
    let start = Instant::now();
    let mut last = RED;
    while let Some(color) = next_color(&mut page) {
        last = color;
    }
    assert_eq!(last, BLUE);
    assert!(start.elapsed() >= Duration::from_millis(100));

    page.change_view(ViewChange::ScrollTo { x: 0, y: 2050 })
        .expect("page");
    for _ in 0..4 {
        let color = next_color(&mut page).expect("it never ends");
        assert!([GREEN, BLUE].contains(&color));
    }
    page.change_view(ViewChange::ScrollTo { x: 0, y: 200 })
        .expect("page");
    assert_eq!(page.next_frame(), None);
    assert!(page.warnings().is_empty(), "{:?}", page.warnings());
}

#[test]
fn clicks_change_open_pages() {
    let server = Server::page(
        "<html><head><style>body { margin: 0 } div, p, a, summary { height: 20px; margin: 0 }
         #menu { display: none; background: #ff0000 } #menu.open { display: block }
         a { display: block } details p { background: #0000ff } #far { margin-top: 900px }
         </style></head><body>
         <div onclick='document.getElementById(`menu`).classList.toggle(`open`)'></div>
         <div id=menu></div>
         <details><summary></summary><p></p></details>
         <a href='#far'></a><a href='/next' id=next></a>
         <p id=far></p></body></html>",
    );
    let mut page = open(&server);
    let color = |page: &Page, y| page.image.pixel(5, y).unwrap();
    assert_eq!(color(&page, 25), Rgba::WHITE);
    assert!(page.click(5, 5).expect("click"));
    assert_eq!(color(&page, 25), RED);
    assert!(page.click(5, 5).expect("click"));
    assert_eq!(color(&page, 25), Rgba::WHITE);
    // Nothing happens there.
    assert!(!page.click(5, 85).expect("click"));

    assert!(page.click(5, 25).expect("click"));
    assert_eq!(color(&page, 45), BLUE);
    assert!(page.take_navigations().is_empty());
    page.click(5, 85).expect("click");
    let url = |path: &str| server.url().join(path).unwrap();
    let open = Navigation::Open {
        url: url("next"),
        replace: false,
    };
    assert_eq!(page.take_navigations(), [open]);
    page.click(5, 65).expect("click");
    let show = Navigation::Show {
        url: url("#far"),
        replace: false,
    };
    assert_eq!(page.take_navigations(), [show]);
    let bottom = page.view.scroll_y;
    assert!(bottom > 800, "{bottom}");
    let (x, y) = (0, 10);
    page.change_view(ViewChange::Return { url: url(""), x, y })
        .expect("back");
    assert_eq!(page.view.scroll_y, 10);
}

#[test]
fn scripts_can_react_to_the_view() {
    let server = Server::page(
        "<html><head><style>body { margin: 0; height: 2000px } #bar { height: 50px }
         #bar.small { background: #00ff00 }</style></head>
         <body><div id=bar></div><script>
         addEventListener('scroll', () => bar.classList.toggle('small', scrollY > 0));
         addEventListener('resize', () => { if (innerWidth < 80) scrollTo(0, 0); });
         const bar = document.getElementById('bar');
         </script></body></html>",
    );
    let mut page = open(&server);
    page.change_view(ViewChange::ScrollTo { x: 0, y: 10 })
        .expect("scroll");
    assert_eq!(page.image.pixel(5, 5), Some(GREEN));
    let (width, height) = (60, 100);
    page.change_view(ViewChange::Resize { width, height })
        .expect("resize");
    assert_eq!(page.view.scroll_y, 0);
    assert_eq!(page.image.pixel(5, 5), Some(Rgba::WHITE));
}

#[test]
fn forms_can_be_filled_in_and_sent() {
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            "<html><head><style>* { margin: 0; padding: 0; border: 0; outline: 0 }
             input, select { display: block; width: 100px; height: 20px; background: white }
             #hint { height: 20px } #hint.on { background: #00ff00 }
             :focus { background: #ff0000 }</style></head><body>
             <form method=post action=login><input name=user><input name=code type=password>
             <select name=s><option value=1>one<option value=2 disabled>two<option value=3>three
             </select><div id=hint></div></form><p style='height: 900px'></p><script>
             document.forms[0].user.oninput = (event) => {
               hint.className = event.target.value.startsWith('né') ? 'on' : '';
             };
             var hint = document.getElementById('hint');
             </script></body></html>"
                .to_owned(),
        ),
        ("/login", "text/html", "<p>welcome".to_owned()),
    ]);
    let mut page = open(&server);
    let color = |page: &Page, y| page.image.pixel(99, y).unwrap();
    let press = |page: &mut Page, key| page.press(&[KeyPress::new(key)]).expect("key");
    assert_eq!(page.text_field(), None);
    // Nobody types yet.
    assert!(!page.type_text("x").expect("text"));
    assert!(press(&mut page, Key::PageDown));
    assert!(page.view.scroll_y > 50);
    assert!(press(&mut page, Key::Home));

    assert!(page.click(50, 10).expect("click"));
    assert_eq!(color(&page, 10), RED);
    let field = page.text_field().expect("text field");
    assert_eq!((field.area.y, field.is_password), (0, false));
    assert!(page.type_text("néw").expect("text"));
    assert_eq!(color(&page, 65), GREEN);
    let undo = [Key::Backspace, Key::Space, Key::Left, Key::Delete].map(KeyPress::new);
    page.press(&undo).expect("keys");
    page.paste("\na\n").expect("paste");
    let all = KeyPress {
        control: true,
        ..KeyPress::new(Key::Letter('a'))
    };
    page.press(&[all]).expect("key");
    assert_eq!(page.copy(false).expect("copy").0.as_deref(), Some("néa"));
    assert!(press(&mut page, Key::End));

    assert!(press(&mut page, Key::Tab));
    assert_eq!((color(&page, 10), color(&page, 30)), (Rgba::WHITE, RED));
    assert!(page.text_field().expect("text field").is_password);
    page.type_text("a&b").expect("text");
    page.press(&[all]).expect("key");
    // Nobody copies a password.
    assert_eq!(page.copy(true).expect("copy").0, None);

    assert!(page.take_choices().is_none());
    page.click(50, 50).expect("click");
    let choices = page.take_choices().expect("choices");
    assert_eq!((choices.area.y, choices.area.height), (40, 20));
    let labels: Vec<_> = choices.options.iter().map(|it| it.label.as_str()).collect();
    assert_eq!(labels, ["one", "two", "three"]);
    assert!(choices.options[0].is_selected && choices.options[1].is_disabled);
    assert!(page.choose(2).expect("option"));

    let back = KeyPress {
        shift: true,
        ..KeyPress::new(Key::Tab)
    };
    page.press(&[back, KeyPress::new(Key::Enter)])
        .expect("keys");
    // There is no button, and more than one field.
    assert!(page.take_navigations().is_empty());
    page.click(50, 10).expect("click");
    assert_eq!(server.requests(), ["/"]);
}

#[test]
fn pages_ask_for_other_tabs() {
    let server = Server::page(
        "<body style='margin: 0'><style>a, div { display: block; height: 20px }</style>
         <a href=/a></a><a href=/b target=_blank></a>
         <div onclick='open(`/c`); this.style.background = `#00ff00`'></div>
         <script>open('/no')</script>",
    );
    let mut page = open(&server);
    // The user did nothing yet.
    assert!(page.take_navigations().is_empty());
    let tab = |path: &str| Navigation::OpenTab {
        url: server.url().join(path).unwrap(),
    };
    page.click_with(5, 5, ClickKind::Middle).expect("click");
    assert_eq!(page.take_navigations(), [tab("a")]);
    page.click_with(5, 5, ClickKind::Control).expect("click");
    assert_eq!(page.take_navigations(), [tab("a")]);
    page.click(5, 25).expect("click");
    assert_eq!(page.take_navigations(), [tab("b")]);
    page.click(5, 45).expect("click");
    assert_eq!(page.take_navigations(), [tab("c")]);
    assert_eq!(page.image.pixel(5, 45), Some(GREEN));
}

#[test]
fn answers_to_forms_are_pages() {
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            "<body style='margin: 0'><form method=post action=/login><input name=user value=me>\
             <button style='display: block; width: 200px; height: 50px'>x</button></form>"
                .to_owned(),
        ),
        (
            "/login",
            "text/html",
            "<body style='background: #00ff00'>".to_owned(),
        ),
    ]);
    let mut page = open(&server);
    page.click(5, 45).expect("click");
    let navigations = page.take_navigations();
    let [
        Navigation::Submit {
            url,
            content_type,
            body,
        },
    ] = &navigations[..]
    else {
        panic!("{navigations:?}");
    };
    let form = FormData {
        source: Origin::from_url(&page.url),
        content_type: content_type.clone(),
        body: body.clone(),
    };
    let size = PageSize {
        width: 20,
        height: 20,
        full_page: false,
    };
    let visit = Visit {
        form: Some(form),
        ..Visit::new(url.clone())
    };
    let page = session()
        .visit(&visit, size, &Stopper::default())
        .expect("answer");
    assert_eq!(page.image.pixel(5, 5), Some(GREEN));
    assert_eq!(server.requests(), ["/", "/loginuser=me"]);
}

/// What the scripts of a page wrote to the console.
fn log_of(page: &Snapshot) -> Vec<&str> {
    let lines = page.console.iter();
    lines.map(|line| line.trim_start_matches("Log: ")).collect()
}

#[test]
fn scripts_ask_for_places_sizes_and_styles() {
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            r#"<!DOCTYPE html><html><head><link rel=stylesheet href=/late.css></head><body>
            <div id=a><p id=b>x</p></div>
            <div id=scroller><div id=tall><i id=inner></i></div></div>
            <span id=text>one<br>two</span>
            <div id=gone>x</div>
            <script>
              const $ = (id) => document.getElementById(id);
              const rect = (id) => {
                const { x, y, width, height } = $(id).getBoundingClientRect();
                return [x, y, width, height].join();
              };
              const log = (...values) => console.log(values.join(' '));
              log(rect('a'), rect('b'));
              log($('a').offsetWidth, $('a').clientWidth, $('a').clientTop, $('a').scrollHeight);
              const style = getComputedStyle($('a'));
              log(style.width, style.paddingLeft, style.marginTop, style.color, style.display);
              log($('b').offsetParent.id, $('b').offsetTop, $('b').offsetLeft);
              log($('a').offsetParent === document.body, $('a').offsetTop);
              // Changes count at once.
              $('a').style.width = '50%';
              log(rect('a'), style.width, style.getPropertyValue('--gap'));
              log($('text').getClientRects().length, $('text').offsetHeight > 20);
              log(rect('gone'), $('gone').offsetParent, getComputedStyle($('gone')).width,
                $('gone').checkVisibility(), document.createElement('p').offsetWidth);
              const before = $('inner').getBoundingClientRect().top;
              $('scroller').scrollTop = 1000;
              const moved = before - $('inner').getBoundingClientRect().top;
              log($('scroller').scrollHeight, $('scroller').scrollTop, moved, $('inner').offsetTop);
              $('scroller').scrollTo(0, 0);
              $('inner').scrollIntoView({ block: 'center' });
              log($('scroller').scrollTop, document.elementFromPoint(5, 15).id,
                document.elementsFromPoint(30, 25).map((it) => it.id || it.localName),
                document.elementFromPoint(5, 1000));
              log(style.length > 50, [...style].includes('z-index'), Object.isFrozen(style));
              try { style.color = 'red'; } catch (error) { log(error.name); }
            </script></body></html>"#
                .to_owned(),
        ),
        (
            "/late.css",
            "text/css",
            "body { margin: 0; font-size: 16px; line-height: 20px; }
             #a { --gap: 3px; position: relative; margin-top: 10px; padding: 5px;
                  border: 2px solid #0000ff; width: 80px; color: rgb(1 2 3 / 50%); }
             #b { margin: 0; height: 30px; }
             #scroller { position: relative; height: 40px; overflow: auto; padding: 5px 0; }
             #tall { height: 200px; padding-top: 100px; box-sizing: border-box; }
             #inner { display: block; height: 10px; }
             #gone { display: none; width: 7px; }"
                .to_owned(),
        ),
    ]);
    let page = render(&server);
    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
    assert_eq!(
        log_of(&page),
        [
            "0,10,94,44 7,17,80,30",
            "94 90 2 40",
            "80px 5px 10px rgba(1, 2, 3, 0.5) block",
            "a 5 5",
            "true 10",
            "0,10,114,44 100px 3px",
            "2 true",
            "0,0,0,0  7px false 0",
            "210 160 160 105",
            "85 a b,a,body,html ",
            "true true false",
            "NoModificationAllowedError",
        ]
    );
}

#[test]
fn observers_tell_sizes_and_what_is_visible() {
    let server = Server::start(vec![
        (
            "/",
            "text/html",
            "<html><body style='margin: 0'><div id=a style='height: 50px'></div>
             <div style='height: 400px'></div><img id=late data-src=/red.svg width=20 height=20>
             <script>
               const $ = (id) => document.getElementById(id);
               new ResizeObserver(([entry], observer) => {
                 const { width, height } = entry.contentRect;
                 console.log('size', width, height, entry.borderBoxSize[0].inlineSize);
                 if (width > 60) $('a').style.width = '60px';
               }).observe($('a'));
               const seen = new IntersectionObserver((entries) => {
                 for (const { target, isIntersecting, intersectionRatio } of entries) {
                   console.log(target.id, isIntersecting, intersectionRatio);
                   if (target.id === 'late' && isIntersecting) {
                     target.src = target.dataset.src;
                     seen.unobserve(target);
                   }
                 }
               }, { threshold: [0, 0.5] });
               seen.observe($('a'));
               seen.observe($('late'));
               try { new IntersectionObserver(() => {}, { rootMargin: '1em' }); }
               catch (error) { console.log(error.name); }
             </script></body></html>"
                .to_owned(),
        ),
        (
            "/red.svg",
            "image/svg+xml",
            "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20'>\
             <rect width='20' height='20' fill='#ff0000'/></svg>"
                .to_owned(),
        ),
    ]);
    let mut page = open(&server);
    let start = [
        "Log: SyntaxError",
        "Log: size 100 50 100",
        "Log: a true 1",
        "Log: late false 0",
        "Log: size 60 50 60",
    ];
    assert_eq!(page.console(), start);
    assert!(!server.requests().iter().any(|path| path == "/red.svg"));

    page.change_view(ViewChange::ScrollTo { x: 0, y: 40 })
        .expect("scroll");
    assert_eq!(page.console()[5..], ["Log: a true 0.2"]);
    page.change_view(ViewChange::ScrollTo { x: 0, y: 370 })
        .expect("scroll");
    assert_eq!(page.console()[6..], ["Log: a false 0", "Log: late true 1"]);
    // The image arrives later.
    run_until(&mut page, |page| page.image.pixel(5, 85) == Some(RED));
}

#[test]
fn elements_tell_when_they_are_scrolled() {
    let server = Server::page(
        "<html><head><style>body { margin: 0 } #a { height: 60px; overflow: auto }
         #b { height: 100px; background: #ff0000 } #c { height: 200px; background: #00ff00 }
         </style></head><body><div id=a><div id=b></div><div id=c></div></div>
         <script>
           const a = document.getElementById('a');
           a.addEventListener('scroll', (event) => console.log(event.bubbles, a.scrollTop));
           document.addEventListener('scroll', () => console.log('page'));
           document.addEventListener('click', (event) => {
             console.log(event.target.id, event.offsetX, event.offsetY);
             a.scrollTop += 100;
             scrollBy(0, 100);
             console.log(a.scrollTop, scrollY);
           });
         </script></body></html>",
    );
    let mut page = open(&server);
    let (x, y) = (5, 6);
    let by = ViewChange::ScrollAt {
        x,
        y,
        dx: 0,
        dy: 10,
    };
    page.change_view(by).expect("scroll");
    assert!(page.click(x, y).expect("click"));
    assert_eq!(page.image.pixel(5, 5), Some(GREEN));
    let log = [
        "Log: false 10",
        "Log: b 5 16",
        // The page itself is not longer than the window.
        "Log: 110 0",
        "Log: false 110",
    ];
    assert_eq!(page.console(), log);
}

#[test]
fn scripts_cannot_ask_for_sizes_without_end() {
    let server = Server::page(
        "<html><body><div id=a></div><script>
           const a = document.getElementById('a');
           for (let i = 0; i < 2000; i += 1) a.append(document.createElement('i'));
           let sum = 0;
           for (let i = 0; i < 1000; i += 1) {
             a.style.height = `${i}px`;
             sum += a.offsetHeight;
           }
           console.log(sum > 0 && sum < 499500);
         </script></body></html>",
    );
    let page = render(&server);
    assert_eq!(log_of(&page), ["true"]);
    assert_eq!(page.warnings.len(), 1, "{:?}", page.warnings);
    assert!(page.warnings[0].contains("too often"));
}
