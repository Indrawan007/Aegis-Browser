#![forbid(unsafe_code)]
//! Load one web page and render it to an image.
//!
//! The work is done by `aegis-page`, in a process of its own for the page.

use std::path::PathBuf;
use std::time::Duration;

use aegis_compositor::RasterImage;
use aegis_core::Url;
use aegis_page::{PageSize, Session, SessionOptions, Stopper};

pub use aegis_page::{
    NO_SANDBOX_ARG, PAGE_PROCESS_ARG, PageError as SnapshotError, run_page_process,
};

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
        let session = SessionOptions::default();
        Self {
            width: 1024,
            height: 768,
            full_page: false,
            blocked_domains: session.blocked_domains,
            allowed_domains: session.allowed_domains,
            network_budget: session.network_budget,
            page_program: session.page_program,
            sandbox: session.sandbox,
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

/// Fetch, script, and render the page at `url`.
///
/// Nothing is persisted: cookies and privacy events live in an in-memory
/// profile that is dropped when this function returns. Must not be called from
/// within an async runtime.
pub fn snapshot(url: &Url, options: &SnapshotOptions) -> Result<Snapshot, SnapshotError> {
    let session = Session::new(SessionOptions {
        blocked_domains: options.blocked_domains.clone(),
        allowed_domains: options.allowed_domains.clone(),
        network_budget: options.network_budget,
        page_program: options.page_program.clone(),
        sandbox: options.sandbox,
        profile: None,
        filters: None,
    })?;
    let size = PageSize {
        width: options.width,
        height: options.height,
        full_page: options.full_page,
    };
    let page = session.open(url, size, &Stopper::default())?;
    Ok(Snapshot {
        console: page.console().to_vec(),
        warnings: page.warnings().to_vec(),
        image: page.image,
        url: page.url,
        status: page.status,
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
