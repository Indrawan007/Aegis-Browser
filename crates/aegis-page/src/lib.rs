#![forbid(unsafe_code)]
//! Open web pages, each in a process of its own.
//!
//! - The browser (`browser.rs`) sends all requests through the privacy policy
//!   (`aegis-browser`), and holds cookies.
//! - The page (`process.rs`, `view.rs`) runs scripts against the DOM
//!   (`aegis-webapi`), and styles, lays out, and rasterizes the result
//!   (`aegis-renderer`). It is in a sandbox (`aegis-security`) and can only ask the
//!   browser (`aegis-ipc`).
//!
//! A [`Session`] holds what pages share, such as cookies. A [`Page`] can be
//! scrolled and resized until it is dropped.

mod browser;
mod data_url;
mod process;
mod view;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_browser::{BrowserError, BrowserNetwork};
use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage};
use aegis_core::{Site, Url};
use aegis_ipc::IpcError;
use aegis_ipc::page::{BrowserToPage, PageToBrowser, RenderPage};
pub use aegis_ipc::page::{PageView, ViewChange};
use aegis_network::{NetworkConfig, NetworkError, NetworkResponse};
use aegis_privacy::PrivacyConfig;
use aegis_storage::{StorageConfig, StorageError, StorageService};

pub use browser::Stopper;
use browser::{PageLoader, PageProcess, serve_page};
pub use process::run_page_process;

/// First argument of the process that renders the page.
pub const PAGE_PROCESS_ARG: &str = "--page-process";
/// Runs pages without a sandbox. Only for debug builds.
pub const NO_SANDBOX_ARG: &str = "--no-sandbox";
/// Largest width and height of a viewport.
pub const MAX_VIEWPORT_SIDE: u32 = MAX_RASTER_DIMENSION;

/// How pages are loaded, and under which limits.
#[derive(Clone, Debug)]
pub struct SessionOptions {
    /// Domains (including their subdomains) treated as trackers, besides the
    /// bundled list.
    pub blocked_domains: Vec<String>,
    /// Domains (including their subdomains) never treated as trackers.
    pub allowed_domains: Vec<String>,
    /// Wall-clock budget for all network requests of one page together.
    pub network_budget: Duration,
    /// Program that is started for each page. It must call [`run_page_process`]
    /// when its first argument is [`PAGE_PROCESS_ARG`].
    pub page_program: PathBuf,
    /// Only debug builds can turn this off.
    pub sandbox: bool,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            blocked_domains: Vec::new(),
            allowed_domains: Vec::new(),
            network_budget: Duration::from_secs(60),
            // This program itself.
            page_program: "/proc/self/exe".into(),
            sandbox: true,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PageError {
    #[error("only http and https URLs are supported, got `{0}`")]
    UnsupportedUrl(String),
    #[error("viewport must be between 1 and {MAX_RASTER_DIMENSION} pixels per side")]
    InvalidViewport,
    #[error("the time for the network is used up")]
    Timeout,
    #[error("the page was stopped")]
    Stopped,
    #[error("cannot render content type `{0}`")]
    UnsupportedContentType(String),
    #[error("could not start: {0}")]
    Start(#[from] std::io::Error),
    #[error(transparent)]
    Browser(#[from] BrowserError),
    #[error(transparent)]
    Network(#[from] NetworkError),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error("there is no sandbox for the page: {0}")]
    Sandbox(String),
    #[error("the process of the page stopped: {0}")]
    Ipc(#[from] IpcError),
    #[error("the process of the page broke the rules")]
    Protocol,
    /// The page could not be rendered. Untrusted text.
    #[error("{0}")]
    Page(String),
}

/// What the pages of one browser share: the network and cookies.
///
/// Nothing is persisted: cookies and privacy events live in an in-memory
/// profile that is dropped with the session.
pub struct Session {
    options: SessionOptions,
    runtime: Arc<tokio::runtime::Runtime>,
    network: Arc<BrowserNetwork>,
}

/// How a new page is shown at first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageSize {
    /// Size of the viewport in CSS pixels.
    pub width: u32,
    pub height: u32,
    /// Grow the image to the document height, up to the rasterizer limit.
    pub full_page: bool,
}

impl Session {
    pub fn new(options: SessionOptions) -> Result<Self, PageError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        // `:memory:` is SQLite's name for a database without a backing file.
        let storage = StorageService::open(StorageConfig::new(":memory:"))?;
        let privacy = PrivacyConfig::default()
            .with_tracker_domains(&options.blocked_domains)
            .with_allowed_domains(&options.allowed_domains);
        let network = BrowserNetwork::new(
            privacy,
            NetworkConfig::default(),
            Arc::new(Mutex::new(storage)),
        )?;
        Ok(Self {
            options,
            runtime: Arc::new(runtime),
            network: Arc::new(network),
        })
    }

    /// Fetch, script, and render the page at `url`.
    ///
    /// Must not be called from within an async runtime. `stopper` can end the
    /// page from another thread, now or later.
    pub fn open(&self, url: &Url, size: PageSize, stopper: &Stopper) -> Result<Page, PageError> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(PageError::UnsupportedUrl(url.scheme().to_owned()));
        }
        check_viewport(size.width, size.height)?;

        // First, so that nothing is loaded without a sandbox.
        let mut process = PageProcess::start(&self.options, stopper)?;
        let mut loader = PageLoader::new(self, url, stopper)?;
        let response = loader.navigate(url)?;
        let mut warnings = Vec::new();
        if !(200..300).contains(&response.status) {
            warnings.push(format!("the server answered with HTTP {}", response.status));
        }
        check_content_type(&response, &mut warnings)?;

        let page = RenderPage {
            url: response.url.clone(),
            width: size.width,
            height: size.height,
            full_page: size.full_page,
        };
        process
            .channel
            .send(&BrowserToPage::Render(page), &response.body)?;
        let rendered = serve_page(&mut process.channel, &mut loader)?;
        warnings.extend(rendered.warnings);
        let page = Page {
            process,
            loader,
            width: size.width,
            height: size.height,
            url: response.url,
            status: response.status,
            console: rendered.console,
            warnings,
            image: rendered.image,
            view: rendered.view,
        };
        if !size.full_page {
            page.check_image()?;
        }
        Ok(page)
    }
}

/// A page that is open. Its process ends with this value.
pub struct Page {
    process: PageProcess,
    loader: PageLoader,
    width: u32,
    height: u32,
    /// Address of the document after redirects.
    pub url: Url,
    pub status: u16,
    /// Console output of the page. Untrusted text.
    pub console: Vec<String>,
    /// Problems that did not prevent rendering. May contain untrusted text.
    pub warnings: Vec<String>,
    /// What the page looks like now.
    pub image: RasterImage,
    /// The state of the page now. All of it is untrusted.
    pub view: PageView,
}

impl Page {
    /// Change what the page shows, and update its image. After an error, the page
    /// is of no use anymore.
    pub fn change_view(&mut self, change: ViewChange) -> Result<(), PageError> {
        if let ViewChange::Resize { width, height } = change {
            check_viewport(width, height)?;
            (self.width, self.height) = (width, height);
        }
        self.process
            .channel
            .send(&BrowserToPage::View(change), &[])?;
        let rendered = serve_page(&mut self.process.channel, &mut self.loader)?;
        self.image = rendered.image;
        self.view = rendered.view;
        self.check_image()
    }

    /// Where the link at a point of the viewport leads. The page can name any
    /// address, also one that is not for the web.
    pub fn link_at(&mut self, x: u32, y: u32) -> Result<Option<Url>, PageError> {
        self.process
            .channel
            .send(&BrowserToPage::FindLink { x, y }, &[])?;
        match self.process.channel.receive(|_| 0)?.0 {
            PageToBrowser::Link(link) => Ok(link),
            _ => Err(PageError::Protocol),
        }
    }

    /// A page must not choose how large it is in the window.
    fn check_image(&self) -> Result<(), PageError> {
        if (self.image.width(), self.image.height()) == (self.width, self.height) {
            Ok(())
        } else {
            Err(PageError::Protocol)
        }
    }
}

fn check_viewport(width: u32, height: u32) -> Result<(), PageError> {
    let sides = 1..=MAX_RASTER_DIMENSION;
    if sides.contains(&width) && sides.contains(&height) {
        Ok(())
    } else {
        Err(PageError::InvalidViewport)
    }
}

fn site_of(url: &Url) -> Result<Site, PageError> {
    Site::from_url(url).ok_or_else(|| PageError::UnsupportedUrl(url.scheme().to_owned()))
}

fn check_content_type(
    response: &NetworkResponse,
    warnings: &mut Vec<String>,
) -> Result<(), PageError> {
    let Some(value) = response.header("content-type") else {
        return Ok(());
    };
    let value = value.to_ascii_lowercase();
    let mut parts = value.split(';').map(str::trim);
    let mime = parts.next().unwrap_or_default();
    if !matches!(mime, "" | "text/html" | "application/xhtml+xml") {
        return Err(PageError::UnsupportedContentType(mime.to_owned()));
    }
    let charset = parts
        .find_map(|part| part.strip_prefix("charset="))
        .map(|charset| charset.trim_matches('"'));
    if let Some(charset) = charset
        && !matches!(charset, "utf-8" | "utf8" | "us-ascii")
    {
        warnings.push(format!(
            "charset `{charset}` is not supported; the page was decoded as UTF-8"
        ));
    }
    Ok(())
}
