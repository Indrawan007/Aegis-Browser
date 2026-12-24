#![forbid(unsafe_code)]
//! Load one web page and render it to an image.
//!
//! This is the first end-to-end path through the engine, in two processes:
//!
//! - The browser (`browser.rs`) sends all requests through the privacy policy
//!   (`aegis-browser`), and holds cookies.
//! - The page (`page.rs`) runs scripts against the DOM (`aegis-webapi`), and
//!   styles, lays out, and rasterizes the result (`aegis-renderer`). It is in a
//!   sandbox (`aegis-security`) and can only ask the browser (`aegis-ipc`).

mod browser;
mod data_url;
mod page;

use std::path::PathBuf;
use std::time::Duration;

use aegis_browser::BrowserError;
use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage};
use aegis_core::{Site, Url};
use aegis_ipc::IpcError;
use aegis_ipc::page::{BrowserToPage, RenderPage};
use aegis_network::{NetworkError, NetworkResponse};
use aegis_storage::StorageError;

use browser::{PageLoader, PageProcess, serve_page};
pub use page::run_page_process;

/// First argument of the process that renders the page.
pub const PAGE_PROCESS_ARG: &str = "--page-process";
/// Runs pages without a sandbox. Only for debug builds.
pub const NO_SANDBOX_ARG: &str = "--no-sandbox";

/// What to render and under which limits.
#[derive(Clone, Debug)]
pub struct SnapshotOptions {
    /// Viewport width in CSS pixels.
    pub width: u32,
    /// Viewport height in CSS pixels.
    pub height: u32,
    /// Grow the image to the document height, up to the rasterizer limit.
    pub full_page: bool,
    /// Domains (including their subdomains) treated as trackers, besides the
    /// bundled list.
    pub blocked_domains: Vec<String>,
    /// Domains (including their subdomains) never treated as trackers.
    pub allowed_domains: Vec<String>,
    /// Wall-clock budget for all network requests together.
    pub network_budget: Duration,
    /// Program that is started for the page. It must call [`run_page_process`]
    /// when its first argument is [`PAGE_PROCESS_ARG`].
    pub page_program: PathBuf,
    /// Only debug builds can turn this off.
    pub sandbox: bool,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 768,
            full_page: false,
            blocked_domains: Vec::new(),
            allowed_domains: Vec::new(),
            network_budget: Duration::from_secs(60),
            // This program itself.
            page_program: "/proc/self/exe".into(),
            sandbox: true,
        }
    }
}

/// A rendered page.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub image: RasterImage,
    /// Address of the document after redirects.
    pub url: Url,
    pub status: u16,
    /// Console output of the page. Untrusted text.
    pub console: Vec<String>,
    /// Problems that did not prevent rendering. May contain untrusted text.
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("only http and https URLs are supported, got `{0}`")]
    UnsupportedUrl(String),
    #[error("viewport must be between 1 and {MAX_RASTER_DIMENSION} pixels per side")]
    InvalidViewport,
    #[error("the network budget was used up before the document loaded")]
    Timeout,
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

/// Fetch, script, and render the page at `url`.
///
/// Nothing is persisted: cookies and privacy events live in an in-memory
/// profile that is dropped when this function returns. Must not be called from
/// within an async runtime.
pub fn snapshot(url: &Url, options: &SnapshotOptions) -> Result<Snapshot, SnapshotError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(SnapshotError::UnsupportedUrl(url.scheme().to_owned()));
    }
    let sides = 1..=MAX_RASTER_DIMENSION;
    if !sides.contains(&options.width) || !sides.contains(&options.height) {
        return Err(SnapshotError::InvalidViewport);
    }

    // First, so that nothing is loaded without a sandbox.
    let mut process = PageProcess::start(options)?;
    let mut loader = PageLoader::new(url, options)?;
    let response = loader.navigate(url)?;
    let mut warnings = Vec::new();
    if !(200..300).contains(&response.status) {
        warnings.push(format!("the server answered with HTTP {}", response.status));
    }
    check_content_type(&response, &mut warnings)?;

    let page = RenderPage {
        url: response.url.clone(),
        width: options.width,
        height: options.height,
        full_page: options.full_page,
    };
    process
        .channel
        .send(&BrowserToPage::Render(page), &response.body)?;
    let page = serve_page(&mut process.channel, &mut loader)?;
    warnings.extend(page.warnings);
    Ok(Snapshot {
        image: page.image,
        url: response.url,
        status: response.status,
        console: page.console,
        warnings,
    })
}

/// Encode an image as an RGBA8 PNG.
pub fn encode_png(image: &RasterImage) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.to_rgba8())?;
    writer.finish()?;
    Ok(out)
}

fn site_of(url: &Url) -> Result<Site, SnapshotError> {
    Site::from_url(url).ok_or_else(|| SnapshotError::UnsupportedUrl(url.scheme().to_owned()))
}

fn check_content_type(
    response: &NetworkResponse,
    warnings: &mut Vec<String>,
) -> Result<(), SnapshotError> {
    let Some(value) = response.header("content-type") else {
        return Ok(());
    };
    let value = value.to_ascii_lowercase();
    let mut parts = value.split(';').map(str::trim);
    let mime = parts.next().unwrap_or_default();
    if !matches!(mime, "" | "text/html" | "application/xhtml+xml") {
        return Err(SnapshotError::UnsupportedContentType(mime.to_owned()));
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
