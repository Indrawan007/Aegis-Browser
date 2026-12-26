#![forbid(unsafe_code)]
//! Open web pages, each in a process of its own.
//!
//! - The browser (`browser.rs`) sends all requests through the privacy policy
//!   (`aegis-browser`), and holds cookies and stored data (`site_data.rs`).
//! - The page (`process.rs`, `surface.rs`) runs scripts against the DOM
//!   (`aegis-webapi`), and styles, lays out, and rasterizes the result
//!   (`aegis-renderer`). It is in a sandbox (`aegis-security`) and can only ask the
//!   browser (`aegis-ipc`).
//!
//! A [`Session`] holds what pages share, such as cookies. A [`Page`] lives until it
//! is dropped: whoever shows it passes on what the user does, and calls
//! [`Page::run`] in between, so that its scripts can go on.

mod browser;
mod data_url;
mod measure;
mod process;
mod site_data;
mod surface;
mod typing;
mod view;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use aegis_browser::{BrowserError, BrowserNetwork};
use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage};
use aegis_core::{Origin, Site, SiteSettings, UnixMillis, Url};
use aegis_ipc::IpcError;
use aegis_ipc::page::{Action, BrowserToPage, PageToBrowser, PageWishes, RenderPage};
pub use aegis_ipc::page::{
    Area, Choice, Choices, ClickKind, Key, KeyPress, Navigation, PageView, TextField, ViewChange,
};
pub use aegis_ipc::{PermissionState, PermissionType};
pub use aegis_network::RequestInterceptor;
use aegis_network::{NetworkConfig, NetworkError, NetworkResponse};
use aegis_privacy::{FilterList, PrivacyConfig};
pub use aegis_storage::{HistoryEntry, SiteUsage, StorageError};
use aegis_storage::{StorageConfig, StorageService};

use browser::{Answer, Output, PageLoader, PageProcess, Picture, serve_page};
pub use browser::{BlockedTrackers, Stopper};
pub use process::run_page_process;
pub use site_data::TabStorage;

/// First argument of the process that renders the page.
pub const PAGE_PROCESS_ARG: &str = "--page-process";
/// Runs pages without a sandbox. Only for debug builds.
pub const NO_SANDBOX_ARG: &str = "--no-sandbox";
/// Largest width and height of a viewport.
pub const MAX_VIEWPORT_SIDE: u32 = MAX_RASTER_DIMENSION;

/// Longest text that the user can paste into a page at once.
const MAX_PASTE_BYTES: usize = 256 * 1024;

/// How often to look whether a file arrived.
const FILE_CHECK_TIME: Duration = Duration::from_millis(15);
/// A page rests as long as it worked, within these limits. So one that always
/// changes takes half of a processor at most, and does not delay what the user does.
const MIN_REST: Duration = Duration::from_millis(4);
const MAX_REST: Duration = Duration::from_secs(1);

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
    /// Directory for cookies, what sites store, and the history. Without one, nothing is written
    /// to the disk, and everything ends with the session.
    pub profile: Option<PathBuf>,
    /// Filter list text (EasyList/uBlock network rules) for blocking ad
    /// requests. `None` uses the small list bundled with Aegis;
    /// `Some(String::new())` turns filter-based blocking off.
    pub filters: Option<String>,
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
            profile: None,
            filters: None,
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

/// What the pages of one browser share: the network, cookies, and stored data.
pub struct Session {
    options: SessionOptions,
    runtime: Arc<tokio::runtime::Runtime>,
    network: Arc<BrowserNetwork>,
    storage: Arc<Mutex<StorageService>>,
    /// Bumped whenever a permission decision changes, so open pages can
    /// cache their grants and only re-read storage after a change (or
    /// when the earliest grant expires).
    permission_generation: Arc<AtomicU64>,
}

/// Where a page comes from.
#[derive(Clone, Debug)]
pub struct Visit {
    pub url: Url,
    /// The origin of the page that leads here. `None` if it was the user.
    pub source: Option<Origin>,
    /// The content of a form to send first.
    pub form: Option<FormData>,
    /// What pages can store in their tab.
    pub tab: TabStorage,
}

impl Visit {
    /// The user goes to an address in a new tab.
    #[must_use]
    pub fn new(url: Url) -> Self {
        Self {
            url,
            source: None,
            form: None,
            tab: TabStorage::default(),
        }
    }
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

/// The content of a form that is sent with `POST`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormData {
    /// The page with the form.
    pub source: Origin,
    pub content_type: String,
    pub body: String,
}

impl FormData {
    /// Whether the content has one of the types that forms have. A page could ask
    /// for others to deceive a server that trusts pages with the right origin only.
    fn is_allowed(content_type: &str) -> bool {
        match content_type.strip_prefix("multipart/form-data; boundary=") {
            Some(boundary) => {
                let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
                (1..=70).contains(&boundary.len()) && boundary.bytes().all(is_plain)
            }
            None => matches!(
                content_type,
                "application/x-www-form-urlencoded" | "text/plain"
            ),
        }
    }
}

/// Permissions the user granted this origin, unexpired, for the page
/// process. Used for the snapshot at load time and re-read before every
/// interaction, so granting and revoking apply to open pages too.
fn granted_permissions_of(
    storage: &StorageService,
    url: &Url,
) -> (Vec<PermissionType>, Option<UnixMillis>) {
    let Some(site) = Site::from_url(url) else {
        return (Vec::new(), None);
    };
    let origin = Origin::from_url(url);
    let now = UnixMillis::now();
    let mut granted = Vec::new();
    // When the earliest included grant expires: a cache of this answer
    // is only valid until then.
    let mut valid_until: Option<UnixMillis> = None;
    for permission in PermissionType::ALL {
        let Ok(Some((state, expires))) =
            storage.get_permission(&site, &origin, permission.name(), now)
        else {
            continue;
        };
        if state != PermissionState::Granted.name() {
            continue;
        }
        if let Some(expires) = expires {
            valid_until = Some(match valid_until {
                None => expires,
                Some(until) if expires.0 < until.0 => expires,
                Some(until) => until,
            });
        }
        granted.push(permission);
    }
    (granted, valid_until)
}

impl Session {
    pub fn new(options: SessionOptions) -> Result<Self, PageError> {
        Self::new_with_interceptor(options, None)
    }

    /// Create a session whose requests also pass through `interceptor`
    /// (see `aegis_network::RequestInterceptor`): the hook sees every
    /// navigation and subresource request of every page of the session,
    /// after the privacy policy has allowed it, and may replace the
    /// answer. This is the embedder's place in the request lifecycle;
    /// withholding it leaves the privacy policy as the only gate.
    ///
    /// The hook is trusted embedder code: it may rewrite a request
    /// (including its address) after the policy ran, so tracker and
    /// filter decisions are not re-evaluated for the rewritten request.
    /// The private-network check still runs in the network layer for
    /// whatever the hook sends.
    pub fn new_with_interceptor(
        options: SessionOptions,
        interceptor: Option<Arc<dyn RequestInterceptor>>,
    ) -> Result<Self, PageError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let storage = match &options.profile {
            Some(directory) => StorageService::open_profile(directory)?,
            // This is SQLite's name for a database without a file.
            None => StorageService::open(StorageConfig::new(":memory:"))?,
        };
        let storage = Arc::new(Mutex::new(storage));
        let filters = match &options.filters {
            Some(text) => FilterList::parse(text).0,
            None => FilterList::bundled(),
        };
        let privacy = PrivacyConfig::default()
            .with_filters(filters)
            .with_tracker_domains(&options.blocked_domains)
            .with_allowed_domains(&options.allowed_domains);
        // A session serves user-typed navigations, including local ones,
        // so its navigation client may reach private addresses. The
        // browser layer still forces a strict client for page-initiated
        // requests from non-local origins (Private Network Access).
        let network_config = NetworkConfig {
            allow_private_network: true,
            ..NetworkConfig::default()
        };
        let network = BrowserNetwork::new_with_interceptor(
            privacy,
            network_config,
            Arc::clone(&storage),
            interceptor,
        )?;
        Ok(Self {
            options,
            runtime: Arc::new(runtime),
            network: Arc::new(network),
            storage,
            permission_generation: Arc::new(AtomicU64::new(0)),
        })
    }

    fn storage(&self) -> MutexGuard<'_, StorageService> {
        self.storage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remember that the user visited a page. Nothing depends on it, so errors do
    /// not matter.
    pub fn record_visit(&self, url: &Url) {
        let _ = self.storage().record_visit(url, UnixMillis::now());
    }

    /// Set the title of a page that the user visited.
    pub fn name_visit(&self, url: &Url, title: &str) {
        let _ = self.storage().name_visit(url, title);
    }

    /// Visited pages whose address or title has all words of `search`, with the last
    /// one first.
    pub fn history(&self, search: &str, limit: usize) -> Result<Vec<HistoryEntry>, PageError> {
        Ok(self.storage().history(search, limit)?)
    }

    pub fn delete_visit(&self, id: i64) -> Result<(), PageError> {
        Ok(self.storage().delete_visit(id)?)
    }

    /// Whether the profile could not be read and starts anew.
    pub fn lost_profile(&self) -> bool {
        self.storage().was_damaged()
    }

    /// What the user chose for a site.
    pub fn site_settings(&self, site: &Site) -> Result<SiteSettings, PageError> {
        Ok(self.storage().site_settings(site)?)
    }

    /// Change what applies to the pages of a site. Those that are open keep their
    /// scripts and their data until they load again, but send no more cookies.
    pub fn set_site_settings(&self, site: &Site, settings: SiteSettings) -> Result<(), PageError> {
        Ok(self.storage().set_site_settings(site, settings)?)
    }

    /// What the user decided about one permission of one origin of a
    /// site; `None` when nothing was decided. Expired decisions count
    /// as absent, and a page gets no permission without an unexpired
    /// grant.
    pub fn permission_state(
        &self,
        site: &Site,
        origin: &Origin,
        permission: PermissionType,
    ) -> Result<Option<PermissionState>, PageError> {
        Ok(self
            .storage()
            .get_permission(site, origin, permission.name(), UnixMillis::now())?
            .map(|(state, _)| PermissionState::from_name(&state)))
    }

    /// Let the origin of the site use a permission, until `expires_at`
    /// (`None` keeps it until revoked). The browser has no device behind
    /// most permissions yet, so a granted page learns "unavailable"
    /// instead of "denied" (see `docs/privacy-support.md`).
    pub fn grant_permission(
        &self,
        site: &Site,
        origin: &Origin,
        permission: PermissionType,
        expires_at: Option<UnixMillis>,
    ) -> Result<(), PageError> {
        self.storage().set_permission(
            site,
            origin,
            permission.name(),
            PermissionState::Granted.name(),
            expires_at,
        )?;
        self.permission_generation.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Take a permission back. The refusal is recorded, so the origin
    /// stays denied until the user allows it again.
    pub fn revoke_permission(
        &self,
        site: &Site,
        origin: &Origin,
        permission: PermissionType,
    ) -> Result<(), PageError> {
        self.storage().set_permission(
            site,
            origin,
            permission.name(),
            PermissionState::Denied.name(),
            None,
        )?;
        self.permission_generation.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Permissions the user granted this origin, for the page process.
    /// Re-read on every interaction, so revoking a permission while the
    /// page is open takes effect at the next one, without a reload.
    fn granted_permissions(&self, url: &Url) -> Vec<PermissionType> {
        granted_permissions_of(&self.storage(), url).0
    }

    /// What one site stores.
    pub fn site_usage(&self, site: &Site) -> Result<SiteUsage, PageError> {
        Ok(self.storage().site_usage(site)?)
    }

    /// Delete the cookies and stored data of a site, except for what is in a
    /// [`TabStorage`]. Pages that are open can store something again.
    pub fn delete_stored_data(&self, site: &Site) -> Result<(), PageError> {
        self.storage().delete_stored_data(site)?;
        // The cache would otherwise keep serving the site's responses.
        self.network.clear_cache_site(site);
        Ok(())
    }

    /// The sites that the browser knows something about.
    pub fn sites(&self) -> Result<Vec<SiteUsage>, PageError> {
        Ok(self.storage().sites()?)
    }

    /// Delete everything about a site, also what the user chose for it, except for
    /// what is in a [`TabStorage`]. Pages that are open can store something again.
    pub fn delete_site(&self, site: &Site) -> Result<(), PageError> {
        self.storage().delete_site_data(site)?;
        self.network.clear_cache_site(site);
        Ok(())
    }

    /// Like [`Self::delete_site`], but for all sites.
    pub fn delete_everything(&self) -> Result<(), PageError> {
        self.storage().clear_all()?;
        self.network.clear_cache();
        Ok(())
    }

    /// Delete what does not outlive the browser, such as cookies without an end.
    /// This also happens when a profile is opened the next time.
    pub fn end(&self) -> Result<(), PageError> {
        Ok(self.storage().end_session()?)
    }

    /// Fetch, script, and render the page at `url`.
    ///
    /// Must not be called from within an async runtime. `stopper` can end the
    /// page from another thread, now or later.
    pub fn open(&self, url: &Url, size: PageSize, stopper: &Stopper) -> Result<Page, PageError> {
        self.visit(&Visit::new(url.clone()), size, stopper)
    }

    /// Like [`Self::open`], but the page can come from another one.
    pub fn visit(
        &self,
        visit: &Visit,
        size: PageSize,
        stopper: &Stopper,
    ) -> Result<Page, PageError> {
        let url = &visit.url;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(PageError::UnsupportedUrl(url.scheme().to_owned()));
        }
        check_viewport(size.width, size.height)?;

        // First, so that nothing is loaded without a sandbox.
        let mut process = PageProcess::start(&self.options, stopper)?;
        let mut loader = PageLoader::new(self, url, &visit.tab, stopper)?;
        let response = loader.navigate(self, visit)?;
        let mut output = Output::default();
        let warnings = &mut output.warnings;
        if !(200..300).contains(&response.status) {
            warnings.push(format!("the server answered with HTTP {}", response.status));
        }
        check_content_type(&response, warnings)?;

        let granted = self.granted_permissions(&response.url);
        let page = RenderPage {
            url: response.url.clone(),
            width: size.width,
            height: size.height,
            full_page: size.full_page,
            settings: loader.settings(),
            granted,
        };
        process
            .channel
            .send(&BrowserToPage::Render(page), &response.body)?;
        let answer = serve_page(&mut process.channel, &mut loader, &mut output)?;
        loader.set_open();
        let Picture::Whole(image, view) = answer.picture else {
            return Err(PageError::Protocol);
        };
        let now = Instant::now();
        let mut page = Page {
            process,
            loader,
            width: size.width,
            height: size.height,
            url: response.url,
            status: response.status,
            output,
            image,
            view,
            navigations: Vec::new(),
            text_field: None,
            choices: None,
            copied: None,
            refused: Vec::new(),
            continue_ms: None,
            next_frame_ms: None,
            clock: now,
            rest_end: now,
            storage: Arc::clone(&self.storage),
            permission_generation: Arc::clone(&self.permission_generation),
            granted_cache: None,
        };
        if !size.full_page {
            page.check_image()?;
        }
        page.take_wishes(answer.wishes)?;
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
    output: Output,
    /// What the page looks like now.
    pub image: RasterImage,
    /// The state of the page now. All of it is untrusted.
    pub view: PageView,
    navigations: Vec<Navigation>,
    text_field: Option<TextField>,
    choices: Option<Choices>,
    copied: Option<String>,
    refused: Vec<PermissionType>,
    /// When the page wants to continue, counted from `clock`.
    continue_ms: Option<u32>,
    /// The same for images that move.
    next_frame_ms: Option<u32>,
    /// The time that the page knows.
    clock: Instant,
    rest_end: Instant,
    /// Shared with the session, so interactions can re-read what the
    /// user granted this origin (see `granted_permissions_of`).
    storage: Arc<Mutex<StorageService>>,
    /// Bumped by the session whenever a permission decision changes.
    permission_generation: Arc<AtomicU64>,
    /// The grants last sent to this page with the generation and
    /// earliest expiry they were read at: interactions reuse them until
    /// either moves, instead of querying storage on every frame.
    granted_cache: Option<(u64, Url, Vec<PermissionType>, Option<UnixMillis>)>,
}

impl Page {
    /// Console output of the page. Untrusted text.
    #[must_use]
    pub fn console(&self) -> &[String] {
        &self.output.console
    }

    /// Problems that did not prevent rendering. May contain untrusted text.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.output.warnings
    }

    /// Requests to trackers that were blocked, now and later.
    #[must_use]
    pub fn blocked_trackers(&self) -> &BlockedTrackers {
        self.loader.blocked()
    }

    /// What the page asked for that this browser does not do, such as using the
    /// camera.
    #[must_use]
    pub fn refused(&self) -> &[PermissionType] {
        &self.refused
    }

    /// Change what the page shows. Returns whether the image changed. After an
    /// error, the page is of no use anymore, which is so for all of these methods.
    pub fn change_view(&mut self, change: ViewChange) -> Result<bool, PageError> {
        if let ViewChange::Resize { width, height } = change {
            check_viewport(width, height)?;
            (self.width, self.height) = (width, height);
        }
        self.act(Action::View(change))
    }

    /// Click at a point of the viewport. Returns whether the image changed.
    pub fn click(&mut self, x: u32, y: u32) -> Result<bool, PageError> {
        self.click_with(x, y, ClickKind::Main)
    }

    /// Like [`Self::click`], but in another way.
    pub fn click_with(&mut self, x: u32, y: u32, kind: ClickKind) -> Result<bool, PageError> {
        self.act(Action::Click { x, y, kind })
    }

    /// Press and release keys, one after another. Returns whether the image changed.
    pub fn press(&mut self, keys: &[KeyPress]) -> Result<bool, PageError> {
        self.act(Action::Press(keys.to_vec()))
    }

    /// Type a text. Returns whether the image changed.
    pub fn type_text(&mut self, text: &str) -> Result<bool, PageError> {
        self.act(Action::Type(limit_text(text)))
    }

    /// Insert a text at once. Returns whether the image changed.
    pub fn paste(&mut self, text: &str) -> Result<bool, PageError> {
        self.act(Action::Paste(limit_text(text)))
    }

    /// Select one of the [`Choices`]. Returns whether the image changed.
    pub fn choose(&mut self, option: u32) -> Result<bool, PageError> {
        self.act(Action::Choose(option))
    }

    /// The text that the user selected in a form, which `cut` removes. Returns
    /// whether the image changed too.
    pub fn copy(&mut self, cut: bool) -> Result<(Option<String>, bool), PageError> {
        let has_changed = self.act(Action::Copy { cut })?;
        Ok((self.copied.take(), has_changed))
    }

    /// The form control that the user types into.
    #[must_use]
    pub fn text_field(&self) -> Option<TextField> {
        self.text_field
    }

    /// Remove and return the options of a list that the user opened. All of it is
    /// untrusted.
    #[must_use]
    pub fn take_choices(&mut self) -> Option<Choices> {
        self.choices.take()
    }

    /// Let the page do what is due, such as timers and files that arrived. Returns
    /// whether the image changed.
    pub fn run(&mut self) -> Result<bool, PageError> {
        self.act(Action::None)
    }

    /// Time until [`Self::run`] has something to do. `None` if that does not happen
    /// before the user does something.
    #[must_use]
    pub fn next_run(&self) -> Option<Duration> {
        let timer = self.continue_ms.map(|wait| self.time_until(wait));
        let file = self.loader.has_finished().map(|has_finished| {
            if has_finished {
                Duration::ZERO
            } else {
                FILE_CHECK_TIME
            }
        });
        Some(self.after_rest(timer.into_iter().chain(file).min()?))
    }

    /// Time until an image that moves shows its next frame, which needs [`Self::run`]
    /// too. `None` if no such image is visible. Only a page that somebody sees has to
    /// do that.
    #[must_use]
    pub fn next_frame(&self) -> Option<Duration> {
        let wait = self.next_frame_ms?;
        Some(self.after_rest(self.time_until(wait)))
    }

    /// Time until `wait` milliseconds after `clock`.
    fn time_until(&self, wait: u32) -> Duration {
        let due = self.clock + Duration::from_millis(wait.into());
        due.saturating_duration_since(Instant::now())
    }

    fn after_rest(&self, wait: Duration) -> Duration {
        wait.max(self.rest_end.saturating_duration_since(Instant::now()))
    }

    /// Remove and return where the page wants to go. It can name any address, also
    /// one that is not for the web, and as often as it wants.
    #[must_use]
    pub fn take_navigations(&mut self) -> Vec<Navigation> {
        std::mem::take(&mut self.navigations)
    }

    /// What the user grants this page's origin now. Cached between
    /// interactions: re-read from storage only when the session's
    /// permission generation moved (a grant or revoke) or the earliest
    /// included grant expired.
    fn current_grants(&mut self) -> Vec<PermissionType> {
        let generation = self.permission_generation.load(Ordering::Relaxed);
        let now = UnixMillis::now();
        let valid = self.granted_cache.as_ref().is_some_and(|(g, u, _, until)| {
            *g == generation && *u == self.url && until.is_none_or(|until| now.0 < until.0)
        });
        if valid {
            return self
                .granted_cache
                .as_ref()
                .expect("cache checked")
                .2
                .clone();
        }
        let (granted, until) = granted_permissions_of(
            &self.storage.lock().unwrap_or_else(PoisonError::into_inner),
            &self.url,
        );
        self.granted_cache = Some((generation, self.url.clone(), granted.clone(), until));
        granted
    }

    fn act(&mut self, action: Action) -> Result<bool, PageError> {
        let start = Instant::now();
        let elapsed = start.saturating_duration_since(self.clock).as_millis();
        let elapsed_ms = u32::try_from(elapsed).unwrap_or(u32::MAX);
        // Parts of a millisecond count the next time.
        self.clock += Duration::from_millis(elapsed_ms.into());
        let is_copy = matches!(action, Action::Copy { .. });
        let granted = self.current_grants();
        let message = BrowserToPage::Continue {
            action,
            elapsed_ms,
            finished: self.loader.take_finished(),
            granted,
        };
        let channel = &mut self.process.channel;
        channel.send(&message, &[])?;
        let Answer { picture, wishes } = serve_page(channel, &mut self.loader, &mut self.output)?;
        let has_changed = !matches!(picture, Picture::Same);
        match picture {
            Picture::Same => {}
            Picture::Part(part) => {
                if !self.image.replace(&part) {
                    return Err(PageError::Protocol);
                }
            }
            Picture::Whole(image, view) => (self.image, self.view) = (image, view),
        }
        self.check_image()?;
        if wishes.copied.is_some() && !is_copy {
            // The clipboard belongs to the user.
            return Err(PageError::Protocol);
        }
        self.take_wishes(wishes)?;
        let now = Instant::now();
        self.rest_end = now + (now - start).clamp(MIN_REST, MAX_REST);
        Ok(has_changed)
    }

    fn take_wishes(&mut self, wishes: PageWishes) -> Result<(), PageError> {
        let origin = Origin::from_url(&self.url);
        for navigation in &wishes.navigations {
            // Otherwise a page could pretend to be another one.
            if let Navigation::Show { url, .. } = navigation
                && (Origin::from_url(url) != origin
                    || url.username() != self.url.username()
                    || url.password() != self.url.password())
            {
                return Err(PageError::Protocol);
            }
            if let Navigation::Submit { content_type, .. } = navigation
                && !FormData::is_allowed(content_type)
            {
                return Err(PageError::Protocol);
            }
        }
        self.navigations.extend(wishes.navigations);
        self.text_field = wishes.text_field;
        self.choices = wishes.choices.or(self.choices.take());
        self.copied = wishes.copied;
        for permission in wishes.refused {
            if !self.refused.contains(&permission) {
                self.refused.push(permission);
            }
        }
        self.continue_ms = wishes.continue_ms;
        self.next_frame_ms = wishes.next_frame_ms;
        Ok(())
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

fn limit_text(text: &str) -> String {
    text[..text.floor_char_boundary(MAX_PASTE_BYTES)].to_owned()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_have_the_types_of_forms() {
        for (content_type, is_allowed) in [
            ("application/x-www-form-urlencoded", true),
            ("text/plain", true),
            ("multipart/form-data; boundary=----Aegis1", true),
            ("multipart/form-data; boundary=", false),
            ("multipart/form-data; boundary=a\r\nx-token: 1", false),
            ("application/json", false),
            ("", false),
        ] {
            assert_eq!(FormData::is_allowed(content_type), is_allowed);
        }
    }

    #[test]
    fn sessions_load_the_bundled_filter_list_by_default() {
        use aegis_core::ResourceType;

        let session = Session::new(SessionOptions::default()).expect("session");
        let filters = &session.network.privacy().config().filters;
        assert!(!filters.is_empty());
        let url = Url::parse("https://www.googlesyndication.com/ads.js").expect("url");
        assert!(filters.matches(&url, true, "example.com", ResourceType::Script));
    }

    #[test]
    fn sessions_accept_custom_filter_text() {
        use aegis_core::ResourceType;

        let session = Session::new(SessionOptions {
            filters: Some("||ads.example^".to_owned()),
            ..SessionOptions::default()
        })
        .expect("session");
        let filters = &session.network.privacy().config().filters;
        let url = Url::parse("https://ads.example/x.js").expect("url");
        assert!(filters.matches(&url, true, "app.example", ResourceType::Script));
        let bundled = Url::parse("https://www.googlesyndication.com/ads.js").expect("url");
        assert!(!filters.matches(&bundled, true, "app.example", ResourceType::Script));

        let off = Session::new(SessionOptions {
            filters: Some(String::new()),
            ..SessionOptions::default()
        })
        .expect("session");
        assert!(off.network.privacy().config().filters.is_empty());
    }

    #[test]
    fn permission_grants_flow_into_the_page_snapshot() {
        let session = Session::new(SessionOptions::default()).expect("session");
        let url = Url::parse("https://www.example.com/page").expect("url");
        let site = Site::from_url(&url).expect("site");
        let origin = Origin::from_url(&url);
        assert!(session.granted_permissions(&url).is_empty());
        assert_eq!(
            session
                .permission_state(&site, &origin, PermissionType::Camera)
                .expect("state"),
            None
        );

        session
            .grant_permission(&site, &origin, PermissionType::Camera, None)
            .expect("grant");
        assert_eq!(
            session
                .permission_state(&site, &origin, PermissionType::Camera)
                .expect("state"),
            Some(PermissionState::Granted)
        );
        assert_eq!(
            session.granted_permissions(&url),
            vec![PermissionType::Camera]
        );

        // An expired grant does not reach the page.
        session
            .grant_permission(
                &site,
                &origin,
                PermissionType::Microphone,
                Some(UnixMillis(1)),
            )
            .expect("grant");
        assert!(
            !session
                .granted_permissions(&url)
                .contains(&PermissionType::Microphone)
        );

        // Revoking takes effect for the next snapshot, which an open
        // page re-reads before its next interaction.
        session
            .revoke_permission(&site, &origin, PermissionType::Camera)
            .expect("revoke");
        assert!(session.granted_permissions(&url).is_empty());
        assert_eq!(
            session
                .permission_state(&site, &origin, PermissionType::Camera)
                .expect("state"),
            Some(PermissionState::Denied)
        );
    }
}
