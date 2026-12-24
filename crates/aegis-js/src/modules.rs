//! ECMAScript modules that come from the host.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::task::Poll;

use boa_engine::module::{ModuleLoader, ModuleRequest, Referrer};
use boa_engine::property::PropertyKey;
use boa_engine::{Context, JsNativeError, JsObject, JsResult, JsString, Module, Source};

/// The text of a module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSource {
    /// The address that relative imports of the module refer to. It can differ
    /// from the requested one.
    pub url: String,
    pub text: String,
}

/// Finds and loads modules for a runtime.
///
/// Scripts see the errors, so they must not tell more than a page may know.
pub trait ModuleHost {
    /// The address that a module or script means by `specifier`. `referrer` is
    /// the name of the script or the address of the module, if there is one.
    fn resolve(&self, specifier: &str, referrer: Option<&str>) -> Result<String, String>;

    /// The runtime needs this module soon. The host can start to load it.
    fn prepare(&self, _url: &str, _is_json: bool) {}

    /// Load a module. Called once for each address and type.
    fn load(&self, url: &str, is_json: bool) -> Result<ModuleSource, String>;
}

/// Remembers modules, because the engine expects the same one for the same
/// import every time.
pub(crate) struct Modules {
    host: RefCell<Option<Rc<dyn ModuleHost>>>,
    /// Referrer and specifier -> address.
    resolved: RefCell<HashMap<(Option<String>, String), String>>,
    /// Address, and whether it is JSON -> module.
    loaded: RefCell<HashMap<(String, bool), JsResult<Module>>>,
    max_bytes: usize,
}

/// Let the other jobs go on.
fn yield_once() -> impl Future<Output = ()> {
    let mut is_done = false;
    std::future::poll_fn(move |context| {
        if std::mem::replace(&mut is_done, true) {
            return Poll::Ready(());
        }
        context.waker().wake_by_ref();
        Poll::Pending
    })
}

fn failure(message: String) -> boa_engine::JsError {
    JsNativeError::typ().with_message(message).into()
}

impl Modules {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            host: RefCell::default(),
            resolved: RefCell::default(),
            loaded: RefCell::default(),
            max_bytes,
        }
    }

    pub(crate) fn set_host(&self, host: Rc<dyn ModuleHost>) {
        self.host.replace(Some(host));
    }

    fn host(&self) -> JsResult<Rc<dyn ModuleHost>> {
        let host = self.host.borrow().clone();
        host.ok_or_else(|| failure("modules cannot be loaded here".into()))
    }

    fn resolve(&self, specifier: String, referrer: Option<String>) -> JsResult<String> {
        let key = (referrer, specifier);
        if let Some(url) = self.resolved.borrow().get(&key) {
            return Ok(url.clone());
        }
        let url = self.host()?.resolve(&key.1, key.0.as_deref());
        let url = url.map_err(failure)?;
        self.resolved.borrow_mut().insert(key, url.clone());
        Ok(url)
    }

    /// The module at an address. A failure is final.
    pub(crate) fn get(&self, url: &str, is_json: bool, context: &mut Context) -> JsResult<Module> {
        let key = (url.to_owned(), is_json);
        if let Some(result) = self.loaded.borrow().get(&key) {
            return result.clone();
        }
        let source = self.host()?.load(url, is_json).map_err(failure);
        let result = source.and_then(|source| {
            if is_json {
                Module::parse_json(JsString::from(source.text), context)
            } else {
                self.parse(&source.text, &source.url, context)
            }
        });
        self.loaded.borrow_mut().insert(key, result.clone());
        result
    }

    pub(crate) fn parse(&self, text: &str, url: &str, context: &mut Context) -> JsResult<Module> {
        if text.len() > self.max_bytes {
            return Err(failure(format!(
                "module exceeds maximum size: {} > {} bytes",
                text.len(),
                self.max_bytes
            )));
        }
        let source = Source::from_bytes(text).with_path(Path::new(url));
        Module::parse(source, None, context)
    }

    /// The address of an import, and whether it is JSON.
    fn locate(&self, referrer: &Referrer, request: &ModuleRequest) -> JsResult<(String, bool)> {
        let mut is_json = false;
        for attribute in request.attributes() {
            let value = attribute.value().to_std_string_lossy();
            if attribute.key().to_std_string_lossy() != "type" || value != "json" {
                return Err(failure(format!(
                    "the import attribute \"{value}\" is not supported"
                )));
            }
            is_json = true;
        }
        let name = referrer.path().map(|path| path.display().to_string());
        let url = self.resolve(request.specifier().to_std_string_lossy(), name)?;
        Ok((url, is_json))
    }
}

impl ModuleLoader for Modules {
    async fn load_imported_module(
        self: Rc<Self>,
        referrer: Referrer,
        request: ModuleRequest,
        context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let key = self.locate(&referrer, &request)?;
        if !self.loaded.borrow().contains_key(&key) {
            self.host()?.prepare(&key.0, key.1);
            // First, the other imports of the same module get here too.
            yield_once().await;
        }
        self.get(&key.0, key.1, &mut context.borrow_mut())
    }

    fn init_import_meta(
        self: Rc<Self>,
        import_meta: &JsObject,
        module: &Module,
        context: &mut Context,
    ) {
        if let Some(path) = module.path() {
            let url = JsString::from(path.display().to_string());
            let key = PropertyKey::from(JsString::from("url"));
            // This only fails for objects that scripts have changed.
            let _ = import_meta.create_data_property_or_throw(key, url, context);
        }
    }
}
