//! Requests that scripts make, with the rules of the Fetch standard for other
//! origins. They are enforced here, because the process that runs the scripts
//! cannot be trusted with responses that its page must not see.

use aegis_core::{
    CredentialMode, FetchMode, FetchRequest, FetchResponse, Origin, RedirectMode, RequestMethod,
    ResourceType, ResponseKind, Site,
};
use aegis_network::NetworkResponse;

use crate::{BrowserError, BrowserNetwork, BrowserRequest, MAX_REDIRECTS};

/// Bytes of all headers that a request can have without asking first.
const MAX_SAFE_HEADER_BYTES: usize = 1024;

/// Headers that only the browser sets. Those that start with `proxy-` or `sec-`
/// belong to them too.
const FORBIDDEN_HEADERS: &[&str] = &[
    "accept-charset",
    "accept-encoding",
    "access-control-request-headers",
    "access-control-request-method",
    "connection",
    "content-length",
    "cookie",
    "cookie2",
    "date",
    "dnt",
    "expect",
    "host",
    "keep-alive",
    "origin",
    "referer",
    "set-cookie",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "user-agent",
    "via",
];
/// Headers that describe a body.
const BODY_HEADERS: &[&str] = &[
    "content-encoding",
    "content-language",
    "content-location",
    "content-type",
];
/// Response headers that every script may read.
const READABLE_HEADERS: &[&str] = &[
    "cache-control",
    "content-language",
    "content-length",
    "content-type",
    "expires",
    "last-modified",
    "pragma",
];

impl BrowserNetwork {
    /// Send a request for a script of a page with the given origin, or for a
    /// module that it imports.
    ///
    /// The page may name any address. The policy sees every request, including
    /// the question to the other origin and every redirect.
    pub async fn fetch_for_script(
        &self,
        top_level_site: &Site,
        page: &Origin,
        resource_type: ResourceType,
        fetch: FetchRequest,
    ) -> Result<FetchResponse, BrowserError> {
        let mut request = BrowserRequest {
            top_level_site: top_level_site.clone(),
            initiator: page.clone(),
            url: fetch.url,
            method: parse_method(&fetch.method)?,
            resource_type,
            is_user_initiated: false,
            is_top_level_navigation: false,
            is_from_other_site: false,
            credentials: fetch.credentials,
            headers: fetch.headers,
            body: fetch.body,
        };
        for (name, _) in &mut request.headers {
            name.make_ascii_lowercase();
        }
        request.headers.retain(|(name, _)| !is_forbidden(name));
        if fetch.mode == FetchMode::NoCors {
            if !is_simple_method(&request.method) {
                return Err(BrowserError::Cors("the method needs CORS"));
            }
            request.headers.retain(is_safe_header);
        }
        if !request
            .headers
            .iter()
            .any(|(name, _)| name.as_str() == "accept")
        {
            request.headers.push(("accept".into(), "*/*".into()));
        }

        let with_credentials = fetch.credentials == CredentialMode::Include;
        let mut kind = ResponseKind::Basic;
        // The origin that other servers see. It gets lost when one of them
        // sends the request on to a third one.
        let mut sender = page.ascii_serialization();
        // The same private-network decision as navigations, from the
        // request as built here, and it does not change across redirects.
        let allow_private_network = crate::client_may_use_private_network(&request);
        let mut redirects = 0;
        loop {
            let target = Origin::from_url(&request.url);
            if page.is_opaque() || target != *page {
                // A bearer token for one origin is not for the others.
                request.headers.retain(|(name, _)| name != "authorization");
                if kind == ResponseKind::Basic {
                    kind = match fetch.mode {
                        FetchMode::Cors => ResponseKind::Cors,
                        FetchMode::NoCors => ResponseKind::Opaque,
                        FetchMode::SameOrigin => {
                            return Err(BrowserError::Cors("the address has another origin"));
                        }
                    };
                }
            }

            let is_cors = kind == ResponseKind::Cors;
            if is_cors && needs_preflight(&request) {
                self.ask_first(&request, &sender, with_credentials, allow_private_network)
                    .await?;
            }
            let mut sent = request.clone();
            let is_read = matches!(request.method, RequestMethod::Get | RequestMethod::Head);
            if is_cors || !is_read {
                sent.headers.push(("origin".into(), sender.clone()));
            }
            let response = self.send(&sent, allow_private_network).await?;
            if is_cors {
                check_agreement(&response, &sender, with_credentials)?;
            }

            let Some(redirect) = &response.redirect else {
                return Ok(visible_part(
                    response,
                    kind,
                    with_credentials,
                    redirects > 0,
                ));
            };
            match fetch.redirect {
                RedirectMode::Follow => {}
                RedirectMode::Error => return Err(BrowserError::Cors("unexpected redirect")),
                RedirectMode::Manual => return Ok(hidden(ResponseKind::OpaqueRedirect)),
            }
            if redirect.https_downgrade {
                return Err(BrowserError::HttpsDowngrade(redirect.location.to_string()));
            }
            if redirects >= MAX_REDIRECTS {
                return Err(BrowserError::TooManyRedirects);
            }
            redirects += 1;
            let is_get_next = match redirect.status {
                301 | 302 => request.method == RequestMethod::Post,
                303 => !is_read,
                _ => false,
            };
            if is_get_next {
                request.method = RequestMethod::Get;
                request.body.clear();
                request
                    .headers
                    .retain(|(name, _)| !BODY_HEADERS.contains(&name.as_str()));
            }
            if redirect.cross_origin {
                request.headers.retain(|(name, _)| name != "authorization");
                if target != *page {
                    sender = "null".into();
                }
            }
            request.url = redirect.location.clone();
        }
    }

    /// Ask the other origin whether it wants a request that a plain form could
    /// not send.
    async fn ask_first(
        &self,
        request: &BrowserRequest,
        sender: &str,
        with_credentials: bool,
        allow_private_network: bool,
    ) -> Result<(), BrowserError> {
        let mut unsafe_headers: Vec<&str> = request
            .headers
            .iter()
            .filter(|header| !is_safe_header(header))
            .map(|(name, _)| name.as_str())
            .collect();
        unsafe_headers.sort_unstable();
        unsafe_headers.dedup();
        let method = method_name(&request.method);
        let mut headers = vec![
            ("accept".to_owned(), "*/*".to_owned()),
            (
                "access-control-request-method".to_owned(),
                method.to_owned(),
            ),
            ("origin".to_owned(), sender.to_owned()),
        ];
        if !unsafe_headers.is_empty() {
            let names = unsafe_headers.join(",");
            headers.push(("access-control-request-headers".to_owned(), names));
        }
        let question = BrowserRequest {
            method: RequestMethod::Options,
            credentials: CredentialMode::Omit,
            headers,
            body: Vec::new(),
            ..request.clone()
        };
        let answer = self.send(&question, allow_private_network).await?;
        check_agreement(&answer, sender, with_credentials)?;
        if !(200..300).contains(&answer.status) {
            return Err(BrowserError::Cors("the server rejected the question"));
        }
        // With credentials, `*` is an ordinary name.
        let allows = |list: &[String], name: &str| {
            list.iter()
                .any(|item| item == name || (item == "*" && !with_credentials))
        };
        let methods = list_header(&answer, "access-control-allow-methods");
        if !is_simple_method(&request.method) && !allows(&methods, method) {
            return Err(BrowserError::Cors("the server does not allow the method"));
        }
        let names = lowercase(list_header(&answer, "access-control-allow-headers"));
        if !unsafe_headers.iter().all(|name| allows(&names, name)) {
            return Err(BrowserError::Cors("the server does not allow a header"));
        }
        Ok(())
    }
}

fn parse_method(name: &str) -> Result<RequestMethod, BrowserError> {
    Ok(match name {
        "GET" => RequestMethod::Get,
        "HEAD" => RequestMethod::Head,
        "POST" => RequestMethod::Post,
        "PUT" => RequestMethod::Put,
        "DELETE" => RequestMethod::Delete,
        "OPTIONS" => RequestMethod::Options,
        "PATCH" => RequestMethod::Patch,
        _ if ["CONNECT", "TRACE", "TRACK"]
            .iter()
            .any(|forbidden| name.eq_ignore_ascii_case(forbidden)) =>
        {
            return Err(BrowserError::Cors("the method is not allowed"));
        }
        _ => RequestMethod::Other(name.to_owned()),
    })
}

fn method_name(method: &RequestMethod) -> &str {
    match method {
        RequestMethod::Get => "GET",
        RequestMethod::Head => "HEAD",
        RequestMethod::Post => "POST",
        RequestMethod::Put => "PUT",
        RequestMethod::Delete => "DELETE",
        RequestMethod::Options => "OPTIONS",
        RequestMethod::Patch => "PATCH",
        RequestMethod::Other(name) => name,
    }
}

/// Whether a form or a link could cause a request with this method.
fn is_simple_method(method: &RequestMethod) -> bool {
    matches!(
        method,
        RequestMethod::Get | RequestMethod::Head | RequestMethod::Post
    )
}

fn is_forbidden(name: &str) -> bool {
    FORBIDDEN_HEADERS.contains(&name) || name.starts_with("proxy-") || name.starts_with("sec-")
}

/// Whether other origins get this header without being asked. Names are in lower
/// case.
fn is_safe_header((name, value): &(String, String)) -> bool {
    let is_plain = |byte: u8| {
        (byte >= 0x20 || byte == b'\t') && byte != 0x7f && !b"\"():<>?@[\\]{}".contains(&byte)
    };
    let is_language = |byte: u8| byte.is_ascii_alphanumeric() || b" *,-.;=".contains(&byte);
    value.len() <= 128
        && match name.as_str() {
            "accept" => value.bytes().all(is_plain),
            "accept-language" | "content-language" => value.bytes().all(is_language),
            "content-type" => {
                let mime = value.split(';').next().unwrap_or_default().trim();
                value.bytes().all(is_plain)
                    && [
                        "application/x-www-form-urlencoded",
                        "multipart/form-data",
                        "text/plain",
                    ]
                    .iter()
                    .any(|safe| mime.eq_ignore_ascii_case(safe))
            }
            _ => false,
        }
}

fn needs_preflight(request: &BrowserRequest) -> bool {
    let size: usize = request.headers.iter().map(|(_, value)| value.len()).sum();
    !is_simple_method(&request.method)
        || size > MAX_SAFE_HEADER_BYTES
        || !request.headers.iter().all(is_safe_header)
}

/// The value of a header that must not appear twice.
fn single_header<'a>(response: &'a NetworkResponse, name: &str) -> Option<&'a str> {
    let mut values = response
        .headers
        .iter()
        .filter(|(other, _)| other.eq_ignore_ascii_case(name));
    let (_, value) = values.next()?;
    values.next().is_none().then_some(value.trim())
}

/// The items of a header with a list, over all of its lines.
fn list_header(response: &NetworkResponse, name: &str) -> Vec<String> {
    response
        .headers
        .iter()
        .filter(|(other, _)| other.eq_ignore_ascii_case(name))
        .flat_map(|(_, value)| value.split(','))
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

fn lowercase(mut items: Vec<String>) -> Vec<String> {
    for item in &mut items {
        item.make_ascii_lowercase();
    }
    items
}

/// Whether the server lets a page of the origin `sender` read its response.
fn check_agreement(
    response: &NetworkResponse,
    sender: &str,
    with_credentials: bool,
) -> Result<(), BrowserError> {
    let allowed = single_header(response, "access-control-allow-origin");
    if !with_credentials && allowed == Some("*") {
        return Ok(());
    }
    if allowed != Some(sender) {
        return Err(BrowserError::Cors("the server does not allow this page"));
    }
    if with_credentials
        && single_header(response, "access-control-allow-credentials") != Some("true")
    {
        return Err(BrowserError::Cors("the server does not allow credentials"));
    }
    Ok(())
}

fn hidden(kind: ResponseKind) -> FetchResponse {
    FetchResponse {
        kind,
        url: None,
        is_redirected: false,
        status: 0,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

fn visible_part(
    response: NetworkResponse,
    kind: ResponseKind,
    with_credentials: bool,
    is_redirected: bool,
) -> FetchResponse {
    if !matches!(kind, ResponseKind::Basic | ResponseKind::Cors) {
        return hidden(kind);
    }
    let exposed = lowercase(list_header(&response, "access-control-expose-headers"));
    let is_visible = |name: &str| {
        let is_exposed = |item: &String| item == name || (item == "*" && !with_credentials);
        !matches!(name, "set-cookie" | "set-cookie2")
            && (kind == ResponseKind::Basic
                || READABLE_HEADERS.contains(&name)
                || exposed.iter().any(is_exposed))
    };
    let mut headers = response.headers;
    headers.retain(|(name, _)| is_visible(&name.to_ascii_lowercase()));
    FetchResponse {
        kind,
        url: Some(response.url),
        is_redirected,
        status: response.status,
        headers,
        body: response.body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_headers_that_a_form_can_send_are_safe() {
        for (name, value, expected) in [
            ("accept", "application/json, */*", true),
            ("accept", "x(y)", false),
            ("accept-language", "id, en;q=0.5", true),
            ("accept-language", "id_ID", false),
            ("content-type", "Text/Plain;charset=UTF-8", true),
            ("content-type", "application/json", false),
            ("content-type", "text/plain; \"", false),
            ("x-anything", "1", false),
        ] {
            let header = (name.to_owned(), value.to_owned());
            assert_eq!(is_safe_header(&header), expected, "{header:?}");
        }
        assert!(!is_safe_header(&("accept".into(), "a".repeat(129))));
        assert!(is_forbidden("sec-fetch-site"));
        assert!(is_forbidden("cookie"));
        assert!(!is_forbidden("x-api-key"));
    }
}
