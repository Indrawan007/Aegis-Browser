//! End-to-end tests against a local HTTP server.

use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};

use aegis_compositor::Rgba;
use aegis_core::Url;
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
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut head = String::new();
                while reader.read_line(&mut head).is_ok_and(|read| read > 2) {}
                let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                let route = routes.iter().find(|(candidate, _, _)| *candidate == path);
                let (status, mime, body) = match route {
                    Some((_, mime, body)) => ("200 OK", *mime, body.as_slice()),
                    None => ("404 Not Found", "text/html", &b"missing"[..]),
                };
                log.lock().unwrap().push(path);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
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

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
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
    assert_eq!(server.requests(), ["/", "/red.png", "/missing.png"]);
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
        "/css/site.css",
        "/own.svg",
        "/img/a.svg",
        "/css/gone.svg",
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
            "/js/app.js",
            "/js/color.js",
            "/page.txt",
            "/id.txt",
            "/js/show.js"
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
