//! Where modules come from: import maps, and loading through the host.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use aegis_js::{ModuleHost, ModuleSource};
use serde_json::Value;
use url::Url;

use crate::state::WebState;
use crate::{ScriptFile, ScriptLoader};

/// Specifier -> address. An address that is not valid blocks its specifier.
type Imports = BTreeMap<String, Option<Url>>;

/// The content of all `<script type="importmap">` elements.
#[derive(Debug, Default)]
pub(crate) struct ImportMap {
    imports: Imports,
    /// Prefix of the address of a module -> what is different for its imports.
    scopes: BTreeMap<String, Imports>,
}

/// Parse a specifier that is an address, not a name.
fn parse_address(specifier: &str, base: &Url) -> Option<Url> {
    if ["/", "./", "../"]
        .iter()
        .any(|start| specifier.starts_with(start))
    {
        base.join(specifier).ok()
    } else {
        Url::parse(specifier).ok()
    }
}

/// Entries that are already there stay as they are.
fn add_imports(imports: &mut Imports, value: &Value, base: &Url) -> Result<(), String> {
    let entries = value
        .as_object()
        .ok_or("the imports of an import map must be an object")?;
    for (specifier, address) in entries {
        let address = address
            .as_str()
            .and_then(|address| parse_address(address, base))
            .filter(|address| !specifier.ends_with('/') || address.as_str().ends_with('/'));
        let specifier = parse_address(specifier, base)
            .map_or_else(|| specifier.clone(), |specifier| specifier.into());
        imports.entry(specifier).or_insert(address);
    }
    Ok(())
}

fn find(imports: &Imports, specifier: &str) -> Result<Option<Url>, String> {
    let blocked = || format!("the import map has no valid address for \"{specifier}\"");
    if let Some(address) = imports.get(specifier) {
        return address.clone().map(Some).ok_or_else(blocked);
    }
    // The longest prefix comes last.
    for (prefix, address) in imports.iter().rev() {
        let Some(rest) = specifier
            .strip_prefix(prefix.as_str())
            .filter(|_| prefix.ends_with('/'))
        else {
            continue;
        };
        let address = address.as_ref().ok_or_else(blocked)?;
        return address
            .join(rest)
            .ok()
            .filter(|url| url.as_str().starts_with(address.as_str()))
            .map(Some)
            .ok_or_else(blocked);
    }
    Ok(None)
}

impl ImportMap {
    pub(crate) fn add(&mut self, text: &str, base: &Url) -> Result<(), String> {
        let map: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        if !map.is_object() {
            return Err("an import map must be an object".into());
        }
        if let Some(imports) = map.get("imports") {
            add_imports(&mut self.imports, imports, base)?;
        }
        if let Some(scopes) = map.get("scopes") {
            let scopes = scopes
                .as_object()
                .ok_or("the scopes of an import map must be an object")?;
            for (prefix, imports) in scopes {
                if let Ok(prefix) = base.join(prefix) {
                    let scope = self.scopes.entry(prefix.into()).or_default();
                    add_imports(scope, imports, base)?;
                }
            }
        }
        Ok(())
    }

    fn resolve(&self, specifier: &str, base: &Url) -> Result<Url, String> {
        let address = parse_address(specifier, base);
        let name = address.as_ref().map_or(specifier, Url::as_str);
        let is_in_scope = |scope: &str| {
            base.as_str() == scope || (scope.ends_with('/') && base.as_str().starts_with(scope))
        };
        for (scope, imports) in self.scopes.iter().rev() {
            if is_in_scope(scope)
                && let Some(url) = find(imports, name)?
            {
                return Ok(url);
            }
        }
        find(&self.imports, name)?
            .or(address)
            .ok_or_else(|| format!("no import map has the module name \"{specifier}\""))
    }
}

/// Loads modules for the runtime.
pub(crate) struct PageModules {
    pub(crate) state: Rc<RefCell<WebState>>,
    pub(crate) loader: Rc<RefCell<dyn ScriptLoader>>,
}

impl ModuleHost for PageModules {
    fn resolve(&self, specifier: &str, referrer: Option<&str>) -> Result<String, String> {
        let state = self.state.borrow();
        // Inline scripts have a name instead of an address.
        let referrer = referrer
            .and_then(|referrer| Url::parse(referrer).ok())
            .filter(|referrer| !referrer.cannot_be_a_base());
        let base = referrer
            .as_ref()
            .or(state.page_url.as_ref())
            .ok_or("the page has no address")?;
        Ok(state.import_map.resolve(specifier, base)?.into())
    }

    fn prepare(&self, url: &str, is_json: bool) {
        let kind = if is_json {
            ScriptFile::Json
        } else {
            ScriptFile::Module
        };
        self.loader.borrow_mut().prepare(url, kind);
    }

    fn load(&self, url: &str, is_json: bool) -> Result<ModuleSource, String> {
        let result = self.loader.borrow_mut().load_module(url, is_json);
        result.map_err(|error| {
            // Scripts do not learn the reason.
            let message = format!("failed to load module {url}");
            self.state
                .borrow_mut()
                .record_error(format!("{message}: {error}"));
            message
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_maps_give_names_an_address() {
        let base = Url::parse("https://a.test/app/page.html").unwrap();
        let mut map = ImportMap::default();
        map.add(
            r#"{
                "imports": {
                    "lib": "./lib/index.js", "lib/": "./lib/", "lib/deep/": "/deep/",
                    "bad": "nowhere", "bad/": "/no-slash", "./old.js": "/new.js"
                },
                "scopes": { "/vendor/": { "lib": "https://cdn.test/lib.js" } }
            }"#,
            &base,
        )
        .unwrap();
        map.add(
            r#"{ "imports": { "lib": "/late.js", "more": "/more.js" } }"#,
            &base,
        )
        .unwrap();
        let vendor = Url::parse("https://a.test/vendor/x.js").unwrap();
        for (specifier, base, expected) in [
            ("lib", &base, Some("https://a.test/app/lib/index.js")),
            ("lib/a.js", &base, Some("https://a.test/app/lib/a.js")),
            ("lib/deep/a.js", &base, Some("https://a.test/deep/a.js")),
            ("lib/../../secret.js", &base, None),
            ("lib", &vendor, Some("https://cdn.test/lib.js")),
            ("more", &vendor, Some("https://a.test/more.js")),
            ("./old.js", &base, Some("https://a.test/new.js")),
            ("./old.js", &vendor, Some("https://a.test/vendor/old.js")),
            ("https://b.test/x.js", &base, Some("https://b.test/x.js")),
            ("bad", &base, None),
            ("bad/x.js", &base, None),
            ("unknown", &base, None),
        ] {
            let url = map.resolve(specifier, base).ok();
            assert_eq!(url.as_ref().map(Url::as_str), expected, "{specifier}");
        }
        assert!(map.add("[]", &base).is_err());
        assert!(map.add("{", &base).is_err());
    }
}
