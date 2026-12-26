use std::cell::RefCell;
use std::rc::Rc;

use aegis_core::{CredentialMode, FetchMode, FetchResponse, ResponseKind};
use aegis_dom::NodeId;
use aegis_html::parse_document;
use aegis_ipc::page::{ClickKind, Navigation};
use aegis_ipc::{ConsoleLevel, PermissionType};
use aegis_js::{HostValue, JsError, JsLimits};
use aegis_webapi::{
    KeyPress, MemoryScriptLoader, ReadyState, ScriptFile, ScriptLoader, ScrollRequest, WebConfig,
    WebContext, WebError,
};
use url::Url;

fn document(html: &str) -> aegis_dom::Document {
    parse_document(html).expect("valid HTML")
}

/// Give the page an address and the scripts it can load.
fn connect(ctx: &mut WebContext, url: &str, loader: MemoryScriptLoader) {
    ctx.set_page(&Url::parse(url).expect("page address"), 800.0, 600.0);
    ctx.set_script_loader(Rc::new(RefCell::new(loader)));
}

fn body(ctx: &WebContext) -> NodeId {
    let doc = ctx.document();
    let root = doc.document_element().expect("html element");
    doc.descendants(root)
        .expect("descendants")
        .find(|&node| {
            doc.node(node).is_ok_and(|node| match node.kind() {
                aegis_dom::NodeKind::Element(element) => element.name() == "body",
                _ => false,
            })
        })
        .expect("body element")
}

#[test]
fn evaluates_scripts_with_dom_bindings_and_marks_dirty_flags() {
    let html =
        document("<!doctype html><html><head></head><body><div id='app'>old</div></body></html>");
    let mut ctx = WebContext::new(html).expect("context");
    let _ = ctx.document_mut().take_dirty();

    let result = ctx
        .eval(
            r#"
            const app = document.getElementById('app');
            app.textContent = 'hello';
            app.setAttribute('data-state', 'ready');
            const p = document.createElement('p');
            p.id = 'status';
            p.className = 'note';
            p.textContent = 'from script';
            document.body.appendChild(p);
            [app.tagName, app.id, app.getAttribute('data-state'), app.hasAttribute('missing'),
             p.parentNode === document.body, document.body === document.body].join('|');
            "#,
        )
        .expect("script");
    assert_eq!(
        result.value,
        HostValue::String("DIV|app|ready|false|true|true".into())
    );

    {
        let doc = ctx.document();
        let app = doc.get_element_by_id("app").expect("app");
        assert_eq!(doc.text_content(app).expect("text"), "hello");
        let status = doc.get_element_by_id("status").expect("status");
        assert_eq!(doc.tag_name(status).expect("tag"), "p");
        assert_eq!(doc.attribute(status, "class").expect("class"), Some("note"));
        assert_eq!(doc.text_content(status).expect("text"), "from script");
    }
    let dirty = ctx.document_mut().take_dirty();
    assert!(dirty.contains(aegis_dom::DirtyFlags::ALL));
}

#[test]
fn scripts_cannot_access_process_filesystem_or_require() {
    let html = document("<!doctype html><html><body></body></html>");
    let mut ctx = WebContext::new(html).expect("context");
    let result = ctx
        .eval("typeof process + '|' + typeof require + '|' + typeof host")
        .expect("eval");
    assert_eq!(
        result.value,
        HostValue::String("undefined|undefined|undefined".into())
    );
}

#[test]
fn dom_binding_errors_become_javascript_exceptions() {
    let html = document("<!doctype html><html><body><div id='app'></div></body></html>");
    let mut ctx = WebContext::new(html).expect("context");
    let result = ctx
        .eval(
            r#"
            const app = document.getElementById('app');
            let message = '';
            try { document.body.appendChild(null); } catch (error) { message += error.message; }
            try { document.createElement('bad name'); } catch (error) { message += '|' + error.message; }
            try { app.setAttribute('bad name', 'x'); } catch (error) { message += '|' + error.message; }
            message;
            "#,
        )
        .expect("caught errors");
    let HostValue::String(message) = result.value else {
        panic!("expected string");
    };
    assert!(message.contains("DOM node"));
    assert!(message.contains("invalid name"));
}

#[test]
fn event_listeners_capture_bubble_once_and_cancellation_work() {
    let html = document(
        "<!doctype html><html><body><div id='outer'><button id='inner'>Go</button></div></body></html>",
    );
    let mut ctx = WebContext::new(html).expect("context");
    ctx.eval(
        r#"
        window.log = [];
        const outer = document.getElementById('outer');
        const inner = document.getElementById('inner');
        outer.addEventListener('click', function (event) {
            log.push('outer-bubble:' + (event.target === inner) + ':' + event.eventPhase);
        }, false);
        outer.addEventListener('click', function (event) {
            log.push('outer-capture:' + event.eventPhase);
        }, true);
        inner.addEventListener('click', function (event) {
            log.push('inner:' + (this === inner) + ':' + event.eventPhase);
            event.preventDefault();
        }, false);
        inner.addEventListener('click', function () {
            log.push('inner-once');
        }, { once: true });
        "#,
    )
    .expect("listeners");

    let inner = {
        let doc = ctx.document();
        doc.get_element_by_id("inner").expect("inner")
    };
    let prevented = ctx
        .dispatch_event(inner, "click", true, true)
        .expect("dispatch");
    assert!(prevented, "preventDefault should be observable");
    let first = ctx.eval("log.join(',')").expect("log");
    assert_eq!(
        first.value,
        HostValue::String("outer-capture:1,inner:true:2,inner-once,outer-bubble:true:3".into())
    );

    ctx.dispatch_event(inner, "click", true, true)
        .expect("second dispatch");
    let second = ctx.eval("log.length").expect("length");
    assert_eq!(second.value, HostValue::Number(7.0));
}

#[test]
fn stop_propagation_and_js_dispatch_event_work() {
    let html = document(
        "<!doctype html><html><body><div id='outer'><span id='inner'>x</span></div></body></html>",
    );
    let mut ctx = WebContext::new(html).expect("context");
    ctx.eval(
        r#"
        window.log = [];
        const outer = document.getElementById('outer');
        const inner = document.getElementById('inner');
        outer.addEventListener('custom', () => log.push('outer'), false);
        inner.addEventListener('custom', (event) => {
            log.push('inner1');
            event.stopPropagation();
        }, false);
        inner.addEventListener('custom', () => log.push('inner2'), false);
        const event = new CustomEvent('custom', { bubbles: true, cancelable: true });
        const result = inner.dispatchEvent(event);
        log.push('result:' + result);
        "#,
    )
    .expect("script");
    let result = ctx.eval("log.join(',')").expect("log");
    assert_eq!(
        result.value,
        HostValue::String("inner1,inner2,result:true".into())
    );
}

#[test]
fn remove_event_listener_matches_same_function_identity() {
    let html = document("<!doctype html><html><body><div id='app'></div></body></html>");
    let mut ctx = WebContext::new(html).expect("context");
    ctx.eval(
        r#"
        window.calls = 0;
        const app = document.getElementById('app');
        function handler() { calls += 1; }
        app.addEventListener('tick', handler, false);
        app.removeEventListener('tick', handler, false);
        app.addEventListener('tick', handler, false);
        "#,
    )
    .expect("listeners");
    let app = ctx.document().get_element_by_id("app").expect("app");
    ctx.dispatch_event(app, "tick", false, false)
        .expect("dispatch");
    assert_eq!(
        ctx.eval("calls").expect("calls").value,
        HostValue::Number(1.0)
    );
}

#[test]
fn console_timers_and_microtasks_are_integrated() {
    let html = document("<!doctype html><html><body></body></html>");
    let mut ctx = WebContext::new(html).expect("context");
    ctx.eval(
        r#"
        console.log('boot', 1);
        console.warn('careful');
        Promise.resolve().then(() => console.info('microtask'));
        window.ticks = [];
        const interval = setInterval(() => {
            ticks.push('interval:' + ticks.length);
            if (ticks.length >= 2) { clearInterval(interval); }
        }, 10);
        const cancelled = setTimeout(() => ticks.push('cancelled'), 5);
        clearTimeout(cancelled);
        setTimeout((value) => { ticks.push('timeout:' + value); console.error('late'); }, 20, 'ok');
        "#,
    )
    .expect("timers");
    ctx.run_jobs();

    assert_eq!(ctx.now_ms(), 0);
    assert_eq!(ctx.advance_time(9, 100).expect("advance"), 0);
    assert_eq!(ctx.advance_time(1, 100).expect("advance"), 1);
    assert_eq!(ctx.advance_time(10, 100).expect("advance"), 2);
    assert_eq!(ctx.advance_time(10, 100).expect("advance"), 0);

    let ticks = ctx.eval("ticks.join(',')").expect("ticks");
    assert_eq!(
        ticks.value,
        HostValue::String("interval:0,interval:1,timeout:ok".into())
    );
    let messages = ctx.console_messages();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[0].level, ConsoleLevel::Log);
    assert_eq!(messages[0].text, "boot 1");
    assert_eq!(messages[1].level, ConsoleLevel::Warn);
    assert_eq!(messages[2].level, ConsoleLevel::Info);
    assert_eq!(messages[2].text, "microtask");
    assert_eq!(messages[3].level, ConsoleLevel::Error);
    assert_eq!(messages[3].text, "late");
}

#[test]
fn timer_callback_exceptions_do_not_abort_event_loop() {
    let html = document("<!doctype html><html><body></body></html>");
    let mut ctx = WebContext::new(html).expect("context");
    ctx.eval(
        r#"
        setTimeout(() => { throw new Error('timer boom'); }, 1);
        setTimeout(() => { globalThis.after = 42; }, 1);
        "#,
    )
    .expect("timers");
    assert_eq!(ctx.advance_time(1, 10).expect("advance"), 2);
    assert_eq!(
        ctx.eval("after").expect("after").value,
        HostValue::Number(42.0)
    );
    let errors = ctx.take_errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("timer boom"));
    assert!(ctx.take_errors().is_empty());
}

#[test]
fn script_loading_runs_inline_and_external_scripts_in_order() {
    let html = document(
        r#"<!doctype html><html><head>
            <script>window.order = ['inline-1'];</script>
            <script src="js/app.js"></script>
            <script type="application/json">{"ignored": true}</script>
            <script type="module">window.order.push('module');</script>
            <script nomodule>window.order.push('nomodule-ignored');</script>
            <script>window.order.push('inline-2');</script>
        </head><body></body></html>"#,
    );
    let mut ctx = WebContext::new(html).expect("context");
    let loader = MemoryScriptLoader::new().insert(
        "https://example.test/js/app.js",
        "window.order.push('external');",
    );
    connect(&mut ctx, "https://example.test/index.html", loader);
    let reports = ctx.run_document_scripts().expect("scripts");
    assert_eq!(reports.len(), 4);
    assert!(reports.iter().all(|report| report.ok), "{reports:?}");
    assert_eq!(
        reports[1].url.as_deref(),
        Some("https://example.test/js/app.js")
    );
    let order = ctx.eval("order.join(',')").expect("order");
    assert_eq!(
        order.value,
        HostValue::String("inline-1,external,inline-2,module".into())
    );

    // Scripts are executed once per document node.
    let second = ctx.run_document_scripts().expect("second run");
    assert!(second.is_empty());
    assert_eq!(
        ctx.eval("order.length").expect("length").value,
        HostValue::Number(4.0)
    );
}

#[test]
fn script_load_and_syntax_errors_are_reported_without_crashing() {
    let html = document(
        r#"<!doctype html><html><head>
            <script src="missing.js"></script>
            <script>let = ;</script>
            <script>window.afterErrors = 7;</script>
        </head><body></body></html>"#,
    );
    let mut ctx = WebContext::new(html).expect("context");
    let loader = MemoryScriptLoader::new();
    connect(&mut ctx, "https://example.test/", loader);
    let reports = ctx.run_document_scripts().expect("scripts");
    assert_eq!(reports.len(), 3);
    assert!(!reports[0].ok);
    assert!(!reports[1].ok);
    assert!(reports[2].ok);
    assert_eq!(
        ctx.eval("afterErrors").expect("value").value,
        HostValue::Number(7.0)
    );
    let errors = ctx.take_errors();
    assert_eq!(errors.len(), 2);
}

#[test]
fn custom_loader_can_receive_relative_resolved_url() {
    struct RecordingLoader {
        seen: Vec<String>,
    }
    impl ScriptLoader for RecordingLoader {
        fn load(&mut self, url: &str) -> Result<String, String> {
            self.seen.push(url.to_owned());
            Ok("globalThis.loaded = true;".into())
        }
    }
    let html = document(
        r#"<!doctype html><html><head><script src="../shared/lib.js"></script></head><body></body></html>"#,
    );
    let mut ctx = WebContext::new(html).expect("context");
    let base = Url::parse("https://example.test/app/page.html").expect("base");
    let loader = Rc::new(RefCell::new(RecordingLoader { seen: Vec::new() }));
    let script_loader = Rc::clone(&loader);
    ctx.set_page(&base, 800.0, 600.0);
    ctx.set_script_loader(script_loader);
    let reports = ctx.run_document_scripts().expect("scripts");
    assert_eq!(reports.len(), 1);
    assert_eq!(
        loader.borrow().seen,
        vec!["https://example.test/shared/lib.js"]
    );
    assert_eq!(
        ctx.eval("loaded").expect("loaded").value,
        HostValue::Bool(true)
    );
}

#[test]
fn limits_are_enforced_in_document_realm() {
    let html = document("<!doctype html><html><body></body></html>");
    let mut ctx = WebContext::with_config(
        html,
        WebConfig {
            js_limits: JsLimits {
                max_loop_iterations: 100,
                ..JsLimits::default()
            },
            max_timers: 2,
            ..WebConfig::default()
        },
    )
    .expect("context");
    assert!(matches!(
        ctx.eval("while (true) {}"),
        Err(WebError::Js(JsError::LimitExceeded { .. }))
    ));
    let timer_error = ctx
        .eval("setTimeout(() => {}, 0); setTimeout(() => {}, 0); setTimeout(() => {}, 0);")
        .expect_err("third timer must be rejected");
    assert!(matches!(timer_error, WebError::Js(_)));
    assert!(timer_error.to_string().contains("too many active timers"));
    let html = document("<!doctype html><html><body></body></html>");
    assert!(matches!(
        WebContext::with_config(
            html,
            WebConfig {
                max_timers: 0,
                ..WebConfig::default()
            }
        ),
        Err(WebError::InvalidConfig(_))
    ));
}

#[test]
fn window_alias_and_missing_elements_behave_safely() {
    let html = document("<!doctype html><html><body><div id='app'></div></body></html>");
    let mut ctx = WebContext::new(html).expect("context");
    let result = ctx
        .eval(
            "window === globalThis && self === window && document.getElementById('nope') === null && document.body.missing === undefined",
        )
        .expect("eval");
    assert_eq!(result.value, HostValue::Bool(true));
    let app = ctx.document().get_element_by_id("app").expect("app");
    let _ = body(&ctx);
    let _ = app;
}

#[test]
fn html_text_becomes_nodes_and_back() {
    let mut ctx = WebContext::new(document(
        "<!doctype html><body><p id=p>one</p><table><tbody id=t></tbody></table></body>",
    ))
    .expect("context");
    let result = ctx
        .eval(
            r#"
            const p = document.getElementById('p');
            p.insertAdjacentHTML('beforebegin', '<b>0</b>');
            p.insertAdjacentHTML('afterbegin', 'a<br>');
            p.insertAdjacentHTML('beforeend', '<i title=\'"\'>&lt;z</i>');
            p.insertAdjacentHTML('afterend', '<script>globalThis.ran = true</script>');
            const t = document.getElementById('t');
            t.innerHTML = '<tr><td>1<td>2';
            [document.body.firstChild.tagName, p.innerHTML, t.innerHTML, t.children.length,
             p.nextElementSibling.outerHTML].join('|');
            "#,
        )
        .expect("script");
    assert_eq!(
        result.value,
        HostValue::String(
            "B|a<br>one<i title=\"&quot;\">&lt;z</i>|<tr><td>1</td><td>2</td></tr>|1|\
             <script>globalThis.ran = true</script>"
                .into()
        )
    );
    let reports = ctx.run_document_scripts().expect("scripts");
    assert!(reports.is_empty(), "inserted scripts must not run");
    assert!(
        ctx.eval("document.body.insertAdjacentHTML('x', '')")
            .is_err()
    );
    ctx.document().check_invariants().expect("DOM invariants");
}

#[test]
fn finds_and_moves_elements() {
    let mut ctx = WebContext::new(document(
        "<!doctype html><body><p class='a b'>1</p>text<p lang=fr>2</p><div><p>3</p></div></body>",
    ))
    .expect("context");
    let result = ctx
        .eval(
            r#"
            const B = document.body;
            const all = [...B.querySelectorAll('p')];
            const french = all.find(p => p.lang == 'fr');
            const facts = [all.length, document.querySelector('div > p').textContent,
                document.querySelector('.missing') === null, B.children.length,
                B.childNodes.length, document.getElementsByClassName('b a').length,
                document.getElementsByTagName('P').length, french.matches('div p, [lang]'),
                all[2].closest('div') === B.lastElementChild,
                all[0].nextElementSibling === french, french.previousElementSibling === all[0],
                navigator.languages.some(language => language.split('-')[0] == 'en')];
            B.prepend(french, 'x');
            B.prepend(french);
            all[2].after(all[0], 'y');
            all[2].remove();
            facts.concat(B.textContent).join('|');
            "#,
        )
        .expect("script");
    assert_eq!(
        result.value,
        HostValue::String("3|3|true|3|4|1|3|true|true|true|true|true|2xtext1y".into())
    );
    assert!(ctx.eval("document.querySelector('p[')").is_err());
    ctx.document().check_invariants().expect("DOM invariants");
}

#[test]
fn scope_is_where_a_search_starts() {
    let mut ctx = WebContext::new(document(
        "<!doctype html><body><div id=a><p class=x>1<b class=x>2</b></p><p class=x>3</p></div></body>",
    ))
    .expect("context");
    let result = ctx
        .eval(
            r#"
            const a = document.getElementById('a');
            const b = a.querySelector('b');
            const loose = document.createElement('div');
            loose.innerHTML = '<i><i></i></i>';
            [a.querySelectorAll(':scope > .x').length, a.querySelector(':scope > b') === null,
             document.querySelector(':scope') === document.documentElement,
             document.querySelectorAll(':scope > body').length,
             b.matches(':scope'), b.matches('p > :scope'), b.closest(':not(:scope)').textContent,
             a.querySelectorAll(':is(:scope > p) > b').length,
             loose.querySelectorAll(':scope > i').length].join('|');
            "#,
        )
        .expect("script");
    assert_eq!(
        result.value,
        HostValue::String("2|true|true|1|true|true|12|1|1".into())
    );
}

#[test]
fn svg_markup_keeps_its_rules_inside_a_drawing() {
    let mut ctx = WebContext::new(document(
        "<!doctype html><body><svg id=s></svg><div id=d></div></body>",
    ))
    .expect("context");
    let result = ctx
        .eval(
            r#"
            const s = document.getElementById('s');
            s.innerHTML = '<path id=a /><g><circle r=1 /></g><path id=b />';
            const d = document.getElementById('d');
            d.innerHTML = '<svg><path/><path/></svg><p>x</p>';
            [s.children.length, s.children[1].children.length, d.children.length,
             d.children[0].children.length].join('|');
            "#,
        )
        .expect("script");
    assert_eq!(result.value, HostValue::String("3|1|2|2".into()));
    ctx.document().check_invariants().expect("DOM invariants");
}

/// Run `script` on a page with `html` and return what it evaluates to.
fn run(html: &str, script: &str) -> String {
    let mut ctx = WebContext::new(document(html)).expect("context");
    let url = Url::parse("https://example.test/a/page.html?q=1#top").expect("url");
    ctx.set_page(&url, 800.0, 600.0);
    let result = ctx.eval(script).expect("script");
    assert_eq!(ctx.take_errors(), Vec::<String>::new());
    ctx.document().check_invariants().expect("DOM invariants");
    result.text
}

#[test]
fn elements_have_classes_and_mirror_attributes() {
    let facts = run(
        "<!doctype html><body><a id=a href='../x?y#z'>go</a><input id=i type=checkbox></body>",
        r#"
        const a = document.getElementById('a');
        const input = document.querySelector('input');
        input.checked = true;
        a.hidden = true;
        // jQuery 1 does not start without them.
        const { attributes } = input;
        const named = [attributes.type.value, attributes.onfocusin, attributes.length];
        a.dataset.someName = 5;
        [a instanceof HTMLAnchorElement, a instanceof HTMLElement, a instanceof Node, a.href,
         a.hash, a.pathname, input.matches(':checked'), a.outerHTML, input.value, a.title === '',
         Object.keys(a.dataset), Object.prototype.toString.call(document.body.children).length > 0,
         named,
        ].join('|')
        "#,
    );
    assert_eq!(
        facts,
        "true|true|true|https://example.test/x?y#z|#z|/x|true|\
         <a id=\"a\" href=\"../x?y#z\" hidden=\"\" data-some-name=\"5\">go</a>|on|true|someName|true|\
         checkbox,,2"
    );
}

#[test]
fn class_lists_and_styles_change_attributes() {
    let facts = run(
        "<!doctype html><html class='js light'><body><p id=p style='color: red'></p></body></html>",
        r#"
        const { classList } = document.documentElement;
        classList.remove('light');
        classList.add('dark', 'x');
        const toggled = classList.toggle('x');
        const { style } = document.getElementById('p');
        style.marginTop = '2px';
        style.setProperty('--size', '3px', 'important');
        style.display = 'none';
        style.display = '';
        [document.documentElement.className, toggled, classList.contains('dark'), classList.length,
         style.cssText, style.color, style.getPropertyValue('--size'), style.nothing].join('|')
        "#,
    );
    assert_eq!(
        facts,
        "js dark|false|true|2|color: red; margin-top: 2px; --size: 3px !important;|red|3px|"
    );
}

#[test]
fn custom_elements_run_their_callbacks() {
    let facts = run(
        "<!doctype html><body><my-box size=1><b>x</b></my-box></body>",
        r#"
        const log = [];
        customElements.define('my-box', class extends HTMLElement {
            static observedAttributes = ['size'];
            constructor() { super(); this.ready = true; }
            connectedCallback() { log.push('in ' + this.ready + this.children.length); }
            disconnectedCallback() { log.push('out'); }
            attributeChangedCallback(name, old, value) { log.push(name + old + value); }
        });
        const box = document.querySelector('my-box');
        box.setAttribute('size', 2);
        box.remove();
        document.body.innerHTML = '<div><my-box></my-box></div>';
        const Box = customElements.get('my-box');
        const made = new Box();
        document.body.append(made);
        log.push(made.localName, made instanceof Box, document.querySelectorAll('my-box').length);
        log.join('|')
        "#,
    );
    assert_eq!(
        facts,
        "sizenull1|in true1|size12|out|in true0|in true0|my-box|true|2"
    );
}

#[test]
fn fragments_templates_and_parsed_pages_are_separate_trees() {
    let facts = run(
        "<!doctype html><body><template id=t><p>1</p><p>2</p></template><ul></ul></body>",
        r#"
        const { content } = document.getElementById('t');
        const list = document.querySelector('ul');
        list.append(content.cloneNode(true));
        const fragment = document.createDocumentFragment();
        fragment.append('a', document.createElement('i'));
        const page = new DOMParser().parseFromString('<title>T</title><p class=x>y', 'text/html');
        const facts = [list.innerHTML, content.childNodes.length, fragment.childNodes.length,
            fragment.nodeType, fragment.firstChild.isConnected, page.title,
            page.querySelector('.x').textContent, page.nodeType, page.body.parentNode.parentNode === page];
        list.replaceChildren(fragment);
        const rows = document.createElement('template');
        rows.innerHTML = '<tr><td>1</td></tr>';
        facts.concat(list.innerHTML, fragment.childNodes.length, document.querySelectorAll('p').length,
            rows.content.firstChild.localName, rows.cloneNode(true).outerHTML).join('|')
        "#,
    );
    assert_eq!(
        facts,
        "<p>1</p><p>2</p>|2|2|11|false|T|y|9|true|a<i></i>|0|0|tr|\
         <template><tr><td>1</td></tr></template>"
    );
}

#[test]
fn window_knows_its_address_and_viewport() {
    let facts = run(
        "<!doctype html><body></body>",
        r#"
        localStorage.setItem('theme', 'dark');
        localStorage.size = 3;
        history.replaceState(null, '', '#new');
        const url = new URL('b/../c?x=1&y=a%20b', location.href);
        url.searchParams.set('x', '2 3');
        [location.hash, location.origin, document.URL, innerWidth, matchMedia('(min-width: 700px)').matches,
         matchMedia('(max-width: 700px)').matches, localStorage.theme, Object.keys(localStorage),
         localStorage.getItem('none'), url.href, url.searchParams.get('y'),
         URL.canParse('nope'), atob(btoa('hey')), new TextEncoder().encode('\u00e9').join(),
         window instanceof Window, typeof addEventListener,
         'a-b'.replace(/(\w)-(\w)/, () => RegExp.$2 + RegExp.$1 + RegExp.$3),
         (/(c)/.exec('c').pop(), RegExp.$1), new DOMException('', 'InvalidCharacterError').code].join('|')
        "#,
    );
    assert_eq!(
        facts,
        "#new|https://example.test|https://example.test/a/page.html?q=1#new|800|true|false|dark|\
         theme,size||https://example.test/a/c?x=2+3&y=a+b|a b|false|hey|195,169|true|function|ba|c|5"
    );
}

#[test]
fn page_events_reach_every_kind_of_listener() {
    let mut ctx = WebContext::new(document(
        "<!doctype html><body onload='log.push(event.type)'><p id=p onclick='log.push(this.id)'></p></body>",
    ))
    .expect("context");
    ctx.eval(
        r#"
        var log = [document.readyState];
        document.addEventListener('DOMContentLoaded', () => log.push(document.readyState));
        addEventListener('load', { handleEvent(event) { log.push(event.target === window); } });
        window.addEventListener('click', (event) => {
            log.push(event.composedPath().length, event.currentTarget === window);
        }, { once: true });
        const controller = new AbortController();
        document.addEventListener('click', () => log.push('never'), { signal: controller.signal });
        controller.abort();
        "#,
    )
    .expect("listeners");
    ctx.set_ready_state(ReadyState::Interactive);
    ctx.set_ready_state(ReadyState::Complete);
    ctx.eval("document.getElementById('p').click(); document.getElementById('p').click();")
        .expect("click");
    assert_eq!(
        ctx.eval("log.join('|')").expect("log").text,
        "loading|interactive|true|load|p|5|true|p"
    );
    assert!(ctx.take_errors().is_empty());
}

#[test]
fn mutation_observers_report_changes_together() {
    let mut ctx =
        WebContext::new(document("<!doctype html><body><p id=p>x</p></body>")).expect("context");
    ctx.eval(
        r#"
        var log = [];
        const observer = new MutationObserver((records) => log.push(records.map((record) => (
            record.type + record.addedNodes.length + record.removedNodes.length + record.oldValue
        )).join()));
        observer.observe(document.body, {
            childList: true, attributes: true, attributeOldValue: true, subtree: true,
        });
        const p = document.getElementById('p');
        p.id = 'q';
        p.textContent = 'y';
        "#,
    )
    .expect("script");
    assert_eq!(
        ctx.eval("log.join('|')").expect("log").text,
        "attributes00p,childList01null,childList10null"
    );
}

#[test]
fn inserted_and_waiting_scripts_run() {
    let mut ctx = WebContext::new(document(
        r#"<!doctype html><head>
        <script defer src="late.js"></script>
        <script>
            var order = ['inline'];
            const script = document.createElement('script');
            script.textContent = 'order.push("inserted"); var made = document.currentScript';
            document.head.append(script);
            const external = document.createElement('script');
            external.src = 'external.js';
            external.onload = () => order.push('loaded');
            document.head.append(external);
            order.push(made === script);
        </script></head>"#,
    ))
    .expect("context");
    let loader = MemoryScriptLoader::new()
        .insert("https://example.test/late.js", "order.push('late')")
        .insert("https://example.test/external.js", "order.push('external')");
    connect(&mut ctx, "https://example.test/", loader);
    ctx.run_document_scripts().expect("scripts");
    assert!(ctx.has_new_scripts());
    ctx.run_document_scripts().expect("scripts");
    assert!(!ctx.has_new_scripts());
    assert_eq!(
        ctx.eval("order.join('|')").expect("order").text,
        "inline|inserted|true|late|external|loaded"
    );
    assert!(ctx.take_errors().is_empty());
}

#[test]
fn fetch_waits_for_the_host() {
    let html = document("<!doctype html><html><head></head><body></body></html>");
    let mut ctx = WebContext::new(html).expect("context");
    ctx.set_page(
        &Url::parse("https://example.test/a/page.html").unwrap(),
        800.0,
        600.0,
    );
    ctx.eval(
        r#"
        globalThis.log = [];
        fetch('data.json', { method: 'post', headers: { 'X-Key': '1' }, body: 'é' })
          .then(async (response) => {
            log.push(response.ok, response.url, response.headers.get('X-B'));
            log.push((await response.clone().bytes()).length, (await response.json()).name);
          });
        fetch('/gone', { mode: 'no-cors', credentials: 'include' })
          .catch((error) => log.push(error instanceof TypeError));
        const controller = new AbortController();
        fetch('/never', { signal: controller.signal }).catch((error) => log.push(error.name));
        controller.abort();
        fetch('/a', { body: 'x' }).catch((error) => log.push(error.message));
        "#,
    )
    .expect("script");

    let mut fetches = ctx.take_fetches();
    assert!(ctx.take_fetches().is_empty());
    assert_eq!(fetches.len(), 2);
    let (failing, request) = fetches.pop().unwrap();
    assert_eq!(request.url.as_str(), "https://example.test/gone");
    assert_eq!(request.mode, FetchMode::NoCors);
    assert_eq!(request.credentials, CredentialMode::Include);
    let (id, request) = fetches.pop().unwrap();
    assert_eq!(request.url.as_str(), "https://example.test/a/data.json");
    assert_eq!(request.method, "POST");
    assert_eq!(request.body, "é".as_bytes());
    let header = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    assert_eq!(
        request.headers,
        [
            header("content-type", "text/plain;charset=UTF-8"),
            header("x-key", "1")
        ]
    );

    ctx.finish_fetch(failing, Err("a reason for the user".into()));
    let response = FetchResponse {
        kind: ResponseKind::Basic,
        url: Some(request.url),
        is_redirected: false,
        status: 200,
        headers: vec![header("x-b", "2")],
        body: "{\"name\":\"é\"}".into(),
    };
    ctx.finish_fetch(id, Ok(response.clone()));
    // A second answer has no effect.
    ctx.finish_fetch(id, Ok(response));
    assert_eq!(ctx.take_errors(), ["a reason for the user"]);
    let log = ctx.eval("log.join('|')").expect("log");
    assert_eq!(
        log.text,
        "a GET request has no body|AbortError|true|true|https://example.test/a/data.json|2|13|é"
    );
}

#[test]
fn modules_import_each_other() {
    let mut ctx = WebContext::new(document(
        r#"<head>
        <script>window.log = [];</script>
        <script type="importmap">{ "imports": { "lib": "/lib/index.js" } }</script>
        <script type="module">
            import { count, add } from 'lib';
            import data from './data.json' with { type: 'json' };
            log.push(`inline ${count} ${data.name} ${import.meta.url} ${typeof this}`);
            add();
            log.push(count);
            const hidden = 1;
            const again = await import('./lib/index.js');
            log.push(again.count, again.default);
        </script>
        <script type="module" src="app.js" onload="log.push('loaded')"></script>
        <script type="module" src="/lib/index.js"></script>
        <script>
            log.push('classic', typeof hidden);
            import('./late.js').then((late) => log.push(late.name));
            import('./missing.js').catch((error) => log.push(error.message));
            import('unknown').catch((error) => log.push(error.name));
            import('./data.json', { with: { type: 'css' } }).catch((error) => log.push(error.name));
        </script></head>"#,
    ))
    .expect("context");
    let loader = MemoryScriptLoader::new()
        .insert(
            "https://example.test/lib/index.js",
            "import { name } from '../app.js'; export let count = 1;
             export const add = () => { count += 1; }; export default () => name;
             log.push('lib');",
        )
        .insert(
            "https://example.test/app.js",
            "import * as lib from 'lib'; export const name = 'app'; log.push(typeof lib);",
        )
        .insert("https://example.test/data.json", r#"{ "name": "json" }"#)
        .insert(
            "https://example.test/late.js",
            "export const name = await Promise.resolve('late');",
        );
    connect(&mut ctx, "https://example.test/page.html", loader);
    ctx.run_document_scripts().expect("scripts");
    let log = ctx.eval("log.map(String).join('|')").expect("log").text;
    assert_eq!(
        log,
        "classic|undefined|TypeError|TypeError|\
         failed to load module https://example.test/missing.js|late|object|lib|inline 1 json https://example.test/page.html undefined|2|2|\
         () => name|loaded"
    );
    let errors = ctx.take_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("missing.js: script not available"));
}

#[test]
fn modules_that_fail_do_not_stop_others() {
    let mut ctx = WebContext::new(document(
        r#"<head><script>window.log = [];</script>
        <script type="module">import './gone.js'; log.push('not reached');</script>
        <script type="module">import { nothing } from './empty.js';</script>
        <script type="module">let = ;</script>
        <script type="module">throw new Error('oops');</script>
        <script type="module" src="throws.js" onload="log.push('load')"></script>
        <script type="module" src="gone.js" onerror="log.push('error')"></script>
        <script type="module">log.push('last');</script></head>"#,
    ))
    .expect("context");
    let loader = MemoryScriptLoader::new()
        .insert("https://example.test/empty.js", "")
        .insert("https://example.test/throws.js", "null.x;");
    connect(&mut ctx, "https://example.test/", loader);
    let reports = ctx.run_document_scripts().expect("scripts");
    let ok: Vec<bool> = reports.iter().map(|report| report.ok).collect();
    assert_eq!(ok, [true, false, false, false, false, false, false, true]);
    assert_eq!(ctx.eval("log.join()").expect("log").text, "load,error,last");
    let errors = ctx.take_errors();
    // One more, because the reason for the missing file comes on its own.
    assert_eq!(errors.len(), 7, "{errors:?}");
    assert!(errors.iter().all(|error| !error.contains("in promise")));
}

#[test]
fn xml_http_requests_use_the_fetch_queue() {
    let mut ctx = WebContext::new(document("<body></body>")).expect("context");
    connect(
        &mut ctx,
        "https://example.test/a/",
        MemoryScriptLoader::new(),
    );
    ctx.eval(
        r#"
        var log = [];
        var start = (method, url, setup, body) => {
            const xhr = new XMLHttpRequest();
            for (const type of ['readystatechange', 'load', 'error', 'abort', 'timeout', 'loadend']) {
                xhr.addEventListener(type, () => log.push(type[0] + xhr.readyState));
            }
            xhr.open(method, url);
            setup?.(xhr);
            xhr.send(body);
            return xhr;
        };
        var json = start('POST', 'data', (xhr) => {
            xhr.responseType = 'json';
            xhr.withCredentials = true;
            xhr.setRequestHeader('X-Key', '1');
            xhr.setRequestHeader('x-key', '2');
        }, new URLSearchParams({ a: 'b' }));
        var failing = start('GET', '/gone', undefined, 'ignored');
        "#,
    )
    .expect("script");
    let fetches = ctx.take_fetches();
    let [(id, request), (failing, get)] = fetches.as_slice() else {
        panic!("{fetches:?}");
    };
    assert_eq!(request.url.as_str(), "https://example.test/a/data");
    assert_eq!(
        (request.method.as_str(), get.method.as_str()),
        ("POST", "GET")
    );
    assert_eq!(request.credentials, CredentialMode::Include);
    assert_eq!((request.mode, get.mode), (FetchMode::Cors, FetchMode::Cors));
    assert_eq!((&request.body[..], &get.body[..]), (&b"a=b"[..], &b""[..]));
    let header = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    assert_eq!(
        request.headers,
        [
            header(
                "content-type",
                "application/x-www-form-urlencoded;charset=UTF-8"
            ),
            header("x-key", "1, 2")
        ]
    );

    assert_eq!(ctx.eval("log.splice(0).join()").expect("log").text, "r1,r1");
    ctx.finish_fetch(
        *id,
        Ok(FetchResponse {
            kind: ResponseKind::Basic,
            url: Some(request.url.clone()),
            is_redirected: false,
            status: 404,
            headers: vec![header("X-B", "2"), header("content-type", "text/html")],
            body: "{\"name\":\"é\"}".into(),
        }),
    );
    ctx.finish_fetch(*failing, Err("a reason for the user".into()));
    let result = ctx
        .eval(
            r#"
            let wrong;
            try { json.responseText; } catch (error) { wrong = error.name; }
            [log.splice(0).join(), json.status, json.response.name, json.response === json.response,
             json.getResponseHeader('x-b'), JSON.stringify(json.getAllResponseHeaders()), wrong,
             failing.status, failing.responseText === ''].join('|')
            "#,
        )
        .expect("result");
    assert_eq!(
        result.text,
        "r2,r3,r4,l4,l4,r4,e4,l4|404|é|true|2|\
         \"content-type: text/html\\r\\nx-b: 2\\r\\n\"|InvalidStateError|0|true"
    );

    // Requests that were stopped are not sent.
    ctx.eval(
        r#"
        var stopped = start('GET', '/stopped');
        stopped.abort();
        var slow = start('GET', '/slow', (xhr) => { xhr.timeout = 50; });
        var names = ['connect', 'a b'].map((method) => {
            try { start(method, '/'); } catch (error) { return error.name; }
        });
        "#,
    )
    .expect("script");
    let fetches = ctx.take_fetches();
    assert_eq!(fetches.len(), 1);
    ctx.advance_time(60, 10).expect("timers");
    ctx.finish_fetch(fetches[0].0, Err("too late".into()));
    let result = ctx
        .eval("[log, stopped.readyState, slow.readyState, names].join('|')")
        .expect("result");
    assert_eq!(
        result.text,
        "r1,r4,a4,l4,r1,r4,t4,l4|0|4|SecurityError,SyntaxError"
    );
}

/// Vue wraps objects that call themselves `Object`, and then calls DOM members on
/// the wrapper.
#[test]
fn objects_tell_their_class() {
    let mut ctx = WebContext::new(document(
        r#"<body><p id="p"></p><svg class="icon"></svg></body>"#,
    ))
    .expect("context");
    let result = ctx
        .eval(
            r#"
            const svg = document.querySelector('svg');
            svg.classList.add('big');
            [document.getElementById('p'), document.createTextNode(''), svg, window, new Event('x'),
             new CustomEvent('x'), new XMLHttpRequest(), new Headers()]
                .map((object) => Object.prototype.toString.call(object).slice(8, -1))
                .concat(svg.className.baseVal, svg.className instanceof SVGAnimatedString).join()
            "#,
        )
        .expect("script");
    assert_eq!(
        result.text,
        "HTMLParagraphElement,Text,SVGSVGElement,Window,Event,CustomEvent,XMLHttpRequest,Headers,\
         icon big,true"
    );
}

#[test]
fn loader_learns_early_what_the_page_needs() {
    #[derive(Default)]
    struct RecordingLoader {
        log: Vec<String>,
    }
    impl RecordingLoader {
        fn record(&mut self, action: &str, url: &str) {
            let name = url.rsplit('/').next().unwrap_or_default();
            self.log.push(format!("{action} {name}"));
        }
    }
    impl ScriptLoader for RecordingLoader {
        fn prepare(&mut self, url: &str, kind: ScriptFile) {
            self.record(&format!("{kind:?}"), url);
        }

        fn load(&mut self, url: &str) -> Result<String, String> {
            self.record("load", url);
            Ok(match url.rsplit('/').next() {
                Some("app.js") => {
                    "import './a.js'; import './b.js'; import './c.json' with { type: 'json' };"
                }
                Some("b.js") => "import './a.js';",
                Some("c.json") => "{}",
                _ => "",
            }
            .into())
        }
    }
    let mut ctx = WebContext::new(document(
        "<head><script type=module src=app.js></script><script src=one.js></script>
         <script>1</script><script src=two.js></script></head>",
    ))
    .expect("context");
    let loader = Rc::new(RefCell::new(RecordingLoader::default()));
    let script_loader = Rc::clone(&loader);
    let base = Url::parse("https://example.test/").expect("base");
    ctx.set_page(&base, 800.0, 600.0);
    ctx.set_script_loader(script_loader);
    ctx.run_document_scripts().expect("scripts");
    assert!(ctx.take_errors().is_empty());
    assert_eq!(
        loader.borrow().log,
        [
            "Classic one.js",
            "Classic two.js",
            "Module app.js",
            "load one.js",
            "load two.js",
            "load app.js",
            "Module a.js",
            "Module b.js",
            "Json c.json",
            "load a.js",
            "load b.js",
            "load c.json",
        ]
    );
}

/// A page at `https://example.test/a/page.html?q=1` with `script` in it.
fn page(html: &str, script: &str) -> WebContext {
    let mut ctx = WebContext::new(document(html)).expect("context");
    let url = "https://example.test/a/page.html?q=1";
    connect(&mut ctx, url, MemoryScriptLoader::new());
    ctx.eval("const log = []; const $ = (id) => document.getElementById(id);")
        .expect("helpers");
    ctx.eval(script).expect("script");
    ctx
}

fn log(ctx: &mut WebContext) -> String {
    let log = ctx.eval("log.splice(0).join(' ')").expect("log").value;
    log.as_string().expect("text").to_owned()
}

fn click(ctx: &mut WebContext, id: &str) {
    let node = ctx.document().get_element_by_id(id).expect(id);
    ctx.click(node, 3.0, 4.0, None, ClickKind::Main);
    assert_eq!(ctx.take_errors(), [""; 0]);
}

#[test]
fn clicks_reach_scripts_like_those_of_a_mouse() {
    let mut ctx = page(
        "<!doctype html><body><p id=p onclick='log.push(`attribute`)'><b id=b>x</b></p>
         <button id=off disabled>y</button></body>",
        "for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) {
           document.addEventListener(type, (event) => log.push(event.type, event.target.id,
             event.buttons, event.pageX, event.clientY, event.isTrusted));
         }",
    );
    click(&mut ctx, "b");
    assert_eq!(
        log(&mut ctx),
        "pointerdown b 1 3 4 true mousedown b 1 3 4 true pointerup b 0 3 4 true \
         mouseup b 0 3 4 true attribute click b 0 3 4 true"
    );
    click(&mut ctx, "off");
    assert!(!log(&mut ctx).contains("click"));
    ctx.eval("$('b').click()").expect("click");
    assert_eq!(log(&mut ctx), "attribute click b 0 0 0 true");
}

#[test]
fn links_open_in_other_tabs() {
    let mut ctx = page(
        "<!doctype html><head><base target=_top></head><body><a id=self href=/self>x</a>
         <a id=tab href=/tab target=_blank>x</a><a id=no href=/no onclick='return false'>x</a>
         <a id=run href='javascript:log.push(`run`)' target=_blank>x</a><p id=p>x</p>
         <form id=f action=/find target=other><input name=q value=1><button id=b>y</button></form>
         </body>",
        "for (const type of ['click', 'auxclick', 'mousedown']) {
           addEventListener(type, (event) => log.push(type, event.button, event.ctrlKey));
         }",
    );
    let mut opened = |script: &str, id: &str, kind| {
        ctx.eval(script).expect("script");
        let node = ctx.document().get_element_by_id(id).expect(id);
        ctx.click(node, 3.0, 4.0, None, kind);
        assert_eq!(ctx.take_errors(), [""; 0]);
        let places = ctx.take_navigations().into_iter().map(|place| match place {
            Navigation::Open { url, .. } => format!("here {}", url.path()),
            Navigation::OpenTab { url } => format!("tab {}", &url[url::Position::BeforePath..]),
            other => panic!("{other:?}"),
        });
        (places.collect::<Vec<_>>().join(" "), log(&mut ctx))
    };
    let main = "mousedown 0 false click 0 false";
    let control = "mousedown 0 true click 0 true";
    let middle = "mousedown 1 false auxclick 1 false";
    for (id, kind, place, events) in [
        ("self", ClickKind::Main, "here /self", main),
        ("self", ClickKind::Control, "tab /self", control),
        ("self", ClickKind::Middle, "tab /self", middle),
        ("tab", ClickKind::Main, "tab /tab", main),
        ("no", ClickKind::Control, "", control),
        ("p", ClickKind::Middle, "", middle),
        ("b", ClickKind::Middle, "", middle),
        ("b", ClickKind::Main, "tab /find?q=1", main),
    ] {
        let expected = (place.to_owned(), events.to_owned());
        assert_eq!(opened("", id, kind), expected, "{id} {kind:?}");
    }
    assert_eq!(opened("", "run", ClickKind::Main).0, "");

    // Scripts only open tabs for the user, and get nothing of them.
    let mut run = |script: &str| {
        let script = format!("$('p').onclick = () => {{ {script} }}");
        opened(&script, "p", ClickKind::Main).0
    };
    assert_eq!(
        run("open('/new'); open('/self', '_self')"),
        "tab /new here /self"
    );
    assert_eq!(
        run("const tab = open(); tab.location = '/later'; tab.location.href = '/again'"),
        "tab /later"
    );
    assert_eq!(
        run("globalThis.tab = open('/x'); if (tab.document) throw 1"),
        "tab /x"
    );
    ctx.advance_time(6000, 9).expect("timers");
    assert_eq!(ctx.eval("open('/y')").expect("open").value, HostValue::Null);
    assert_eq!(ctx.take_navigations(), []);
}

#[test]
fn clicks_change_controls_unless_scripts_prevent_it() {
    let mut ctx = page(
        "<!doctype html><body><label id=l><span id=s>x</span><input type=checkbox id=c></label>
         <form id=f><input type=radio name=r id=r1 checked><input type=radio name=r id=r2>
         <button id=b><i id=i>y</i></button></form>
         <details id=d><summary id=m>z</summary><p>more</p></details></body>",
        "for (const type of ['input', 'change', 'submit']) {
           document.addEventListener(type, (event) => {
             log.push(type, event.target.id, event.submitter?.id);
             event.preventDefault();
           });
         }
         $('d').addEventListener('toggle', () => log.push('toggle'));
         const state = () => log.push($('c').checked, $('r1').checked, $('r2').checked, $('d').open);",
    );
    let state = |ctx: &mut WebContext| {
        ctx.advance_time(1, 9).expect("timers");
        let before = log(ctx);
        ctx.eval("state()").expect("state");
        (before, log(ctx))
    };
    click(&mut ctx, "s");
    let expected = ("input c  change c ", "true true false false");
    assert_eq!(state(&mut ctx), (expected.0.into(), expected.1.into()));
    click(&mut ctx, "r2");
    let expected = ("input r2  change r2 ", "true false true false");
    assert_eq!(state(&mut ctx), (expected.0.into(), expected.1.into()));
    click(&mut ctx, "i");
    assert_eq!(log(&mut ctx), "submit f b");
    click(&mut ctx, "m");
    let expected = ("toggle", "true false true true");
    assert_eq!(state(&mut ctx), (expected.0.into(), expected.1.into()));

    // Handlers see the new state, and can take it back.
    ctx.eval(
        "document.addEventListener('click', (event) => {
           log.push($('c').checked, $('r1').checked);
           event.preventDefault();
         })",
    )
    .expect("listener");
    click(&mut ctx, "c");
    let expected = ("false false", "true false true true");
    assert_eq!(state(&mut ctx), (expected.0.into(), expected.1.into()));
    click(&mut ctx, "r1");
    let expected = ("true true", "true false true true");
    assert_eq!(state(&mut ctx), (expected.0.into(), expected.1.into()));
    click(&mut ctx, "m");
    click(&mut ctx, "b");
    let expected = ("true false true false", "true false true true");
    assert_eq!(state(&mut ctx), (expected.0.into(), expected.1.into()));
}

#[test]
fn links_and_scripts_ask_to_leave_the_page() {
    let open = |url: &str, replace| Navigation::Open {
        url: Url::parse(url).expect("address"),
        replace,
    };
    let show = |path: &str, replace| Navigation::Show {
        url: Url::parse(&format!("https://example.test{path}")).expect("address"),
        replace,
    };
    let mut ctx = page(
        "<!doctype html><body><a id=a href='b.html#x'><b id=b>x</b></a><a id=h href='#part'>y</a>
         <a id=j href='javascript:log.push(`run%20it`)'>z</a>
         <a id=n href=/no onclick='return false'>n</a></body>",
        "for (const type of ['hashchange', 'popstate']) {
           addEventListener(type, (event) => log.push(type, location.hash, String(event.state?.n)));
         }",
    );
    click(&mut ctx, "b");
    assert_eq!(
        ctx.take_navigations(),
        [open("https://example.test/a/b.html#x", false)]
    );
    click(&mut ctx, "n");
    click(&mut ctx, "j");
    assert_eq!(ctx.take_navigations(), []);
    assert_eq!(log(&mut ctx), "run it");

    click(&mut ctx, "h");
    assert_eq!(
        ctx.take_navigations(),
        [show("/a/page.html?q=1#part", false)]
    );
    let scroll = ctx.take_scroll_request();
    assert_eq!(scroll, Some(ScrollRequest::Fragment("part".into())));
    ctx.advance_time(1, 9).expect("timers");
    assert_eq!(log(&mut ctx), "hashchange #part undefined");

    ctx.eval(
        "location = '/x'; location.href = 'https://other.test/'; location.replace('y');
         location.reload(); history.back(); history.go(2); location.search = '?z';
         history.pushState({ n: 1 }, '', '/app/1'); history.replaceState({ n: 2 }, '', '2');
         location.hash = '';
         for (const run of [() => history.pushState(null, '', 'https://other.test/'),
           () => history.pushState(null, '', '//me@example.test/'), () => location.assign('//')]) {
           try { run(); } catch (error) { log.push(error.name); }
         }
         log.push(location.pathname, history.state.n, history.length);",
    )
    .expect("script");
    assert_eq!(
        ctx.take_navigations(),
        [
            open("https://example.test/x", false),
            open("https://other.test/", false),
            open("https://example.test/a/y", true),
            Navigation::Reload,
            Navigation::Go(-1),
            Navigation::Go(2),
            open("https://example.test/a/page.html?z#part", false),
            show("/app/1", false),
            show("/app/2", true),
        ]
    );
    assert_eq!(
        log(&mut ctx),
        "SecurityError SecurityError SyntaxError /app/2 2 3"
    );

    ctx.return_to(&Url::parse("https://example.test/app/1").expect("address"));
    assert_eq!(log(&mut ctx), "popstate  1");
    // A page cannot fill the memory of the browser.
    ctx.eval("for (let i = 0; i < 100; i += 1) location.reload()")
        .expect("script");
    assert_eq!(ctx.take_navigations().len(), 32);
}

#[test]
fn scripts_learn_what_the_user_does() {
    let mut ctx = page(
        "<!doctype html><body><p id=p>x</p><img id=i src=a.png></body>",
        "const narrow = matchMedia('(max-width: 500px)');
         narrow.addEventListener('change', (event) => log.push('narrow', event.matches));
         addEventListener('resize', () => log.push('resize', innerWidth));
         addEventListener('scroll', () => log.push('scroll', scrollY,
           document.documentElement.scrollTop));
         $('i').onload = () => log.push('load', $('i').complete, $('i').naturalWidth);
         $('i').onerror = () => log.push('error', $('i').complete);
         log.push($('i').complete);",
    );
    ctx.resize(600.0, 100.0);
    ctx.resize(400.0, 100.0);
    assert_eq!(log(&mut ctx), "false resize 600 resize 400 narrow true");
    assert!(ctx.set_scroll(0.0, 20.0));
    assert!(!ctx.set_scroll(0.0, 20.0));
    assert_eq!(log(&mut ctx), "scroll 20 20");
    let image = ctx.document().get_element_by_id("i").expect("image");
    ctx.finish_image(image, Some((7, 8)));
    ctx.finish_image(image, None);
    assert_eq!(log(&mut ctx), "load true 7 error true");

    let node = ctx.document().get_element_by_id("p").expect("element");
    for (code, expected) in [
        ("scrollTo(5, 6)", ScrollRequest::To(5.0, 6.0)),
        (
            "scrollTo({ top: 50, behavior: 'smooth' })",
            ScrollRequest::To(0.0, 50.0),
        ),
        ("scrollBy(0, 5)", ScrollRequest::To(0.0, 25.0)),
        ("scrollBy(0, -500)", ScrollRequest::To(0.0, 0.0)),
        (
            "document.documentElement.scrollTop = 9",
            ScrollRequest::To(0.0, 9.0),
        ),
        ("$('p').scrollIntoView()", ScrollRequest::Node(node)),
    ] {
        ctx.eval(code).expect(code);
        assert!(ctx.has_scroll_request());
        assert_eq!(ctx.take_scroll_request(), Some(expected), "{code}");
    }
    assert_eq!(ctx.next_timer_ms(), None);
    ctx.eval("setTimeout(() => {}, 30); setInterval(() => {}, 70)")
        .expect("timers");
    assert_eq!(ctx.next_timer_ms(), Some(30));
    ctx.skip_time(50);
    assert_eq!(ctx.next_timer_ms(), Some(0));
}

const ENTER: KeyPress<'_> = KeyPress {
    key: "Enter",
    code: "Enter",
    key_code: 13,
    shift: false,
    control: false,
    alt: false,
    is_repeated: false,
};
const DOWN: KeyPress<'_> = KeyPress {
    key: "ArrowDown",
    code: "ArrowDown",
    key_code: 40,
    ..ENTER
};
const SPACE: KeyPress<'_> = KeyPress {
    key: " ",
    code: "Space",
    key_code: 32,
    ..ENTER
};

fn node(ctx: &WebContext, id: &str) -> NodeId {
    ctx.document().get_element_by_id(id).expect(id)
}

/// Change the text of the focused control like the host does.
fn write(ctx: &mut WebContext, id: &str, text: &str) {
    assert!(!ctx.before_edit("insertText", Some(text)));
    let node = node(ctx, id);
    ctx.document_mut().set_control_text(node, text);
    ctx.after_edit("insertText", Some(text));
    assert_eq!(ctx.take_errors(), [""; 0]);
}

#[test]
fn the_focus_and_changes_reach_scripts() {
    let mut ctx = page(
        "<!doctype html><body><label for=a id=l>x</label><input id=a><input id=b autofocus>
         <p id=p>y</p></body>",
        "for (const type of ['focus', 'blur', 'focusin', 'change', 'input', 'keydown',
                             'keypress', 'keyup']) {
           document.addEventListener(type, (event) => log.push(
             type, event.target.id, ...[event.key ?? event.data ?? []].flat()), true);
         }
         const active = () => document.activeElement.id || document.activeElement.localName;",
    );
    ctx.set_ready_state(ReadyState::Complete);
    assert_eq!(log(&mut ctx), "focus b focusin b");
    click(&mut ctx, "l");
    assert_eq!(log(&mut ctx), "blur b focus a focusin a");
    write(&mut ctx, "a", "hello");
    assert_eq!(log(&mut ctx), "input a hello");
    click(&mut ctx, "p");
    assert_eq!(log(&mut ctx), "change a blur a");
    let a = node(&ctx, "a");
    ctx.move_focus(Some(a));
    ctx.eval(
        "log.push(active(), $('a').matches(':focus-visible')); $('a').blur(); log.push(active())",
    )
    .expect("script");
    assert_eq!(log(&mut ctx), "focus a focusin a a true blur a body");

    ctx.eval("$('a').focus(); log.length = 0").expect("script");
    let letter = KeyPress {
        key: "x",
        code: "KeyX",
        key_code: 88,
        ..ENTER
    };
    assert!(!ctx.press_key(&letter, true));
    assert!(!ctx.press_key(&letter, false));
    assert_eq!(log(&mut ctx), "keydown a x keypress a x keyup a x");
    ctx.eval(
        "$('a').onkeydown = () => false;
         $('a').onbeforeinput = (event) => { event.preventDefault(); };",
    )
    .expect("script");
    assert!(ctx.press_key(&letter, true));
    assert!(ctx.before_edit("insertText", Some("x")));
}

#[test]
fn keys_use_controls() {
    let mut ctx = page(
        "<!doctype html><body><input type=checkbox id=c>
         <input type=radio name=r id=r1 checked><input type=radio name=r id=r2 disabled>
         <input type=radio name=r id=r3>
         <select id=s><option>1<option disabled>2<option>3</select><button id=b>x</button>",
        "document.addEventListener('change', (event) => log.push(event.target.id));
         $('b').onclick = () => log.push('click');",
    );
    let mut press = |id: &str, key: &KeyPress<'_>| {
        let target = node(&ctx, id);
        ctx.move_focus(Some(target));
        let is_used = ctx.press_key(key, true);
        ctx.eval("log.push(document.activeElement.id, $('s').value)")
            .expect("state");
        assert_eq!(ctx.take_errors(), [""; 0]);
        (is_used, log(&mut ctx), ctx.take_open_select().is_some())
    };
    assert_eq!(press("c", &SPACE), (true, "c c 1".into(), false));
    assert_eq!(press("c", &DOWN), (false, "c 1".into(), false));
    assert_eq!(press("r1", &DOWN), (true, "r3 r3 1".into(), false));
    assert_eq!(press("s", &DOWN), (true, "s s 3".into(), false));
    assert_eq!(press("s", &DOWN), (true, "s 3".into(), false));
    assert_eq!(press("s", &ENTER), (true, "s 3".into(), true));
    assert_eq!(press("b", &ENTER), (true, "click b 3".into(), false));
    let list = node(&ctx, "s");
    ctx.choose_option(list, 1);
    ctx.choose_option(list, 99);
    assert_eq!(log(&mut ctx), "");
    ctx.choose_option(list, 0);
    ctx.eval("log.push($('s').selectedIndex)").expect("state");
    assert_eq!(log(&mut ctx), "s 0");
    click(&mut ctx, "s");
    assert_eq!(ctx.take_open_select(), Some(list));
}

#[test]
fn forms_are_sent_like_the_markup_says() {
    let mut ctx = page(
        "<!doctype html><body><form id=f action='/search?old=1'>
         <input name=q id=q required value='a b&amp;ü'><input name=off disabled value=x>
         <input type=checkbox name=c checked><input type=checkbox name=d checked value=1>
         <input type=radio name=e value=2><textarea name=t>x\ny</textarea>
         <select name=s><option value=3>three</select><input type=hidden name=h value=4>
         <input type=submit name=go value=Go id=go><input type=submit name=no value=No>
         </form><input name=out form=f value=5></body>",
        "",
    );
    let q = node(&ctx, "q");
    ctx.move_focus(Some(q));
    assert!(ctx.press_key(&ENTER, true));
    let entries = "q=a+b%26%C3%BC&c=on&d=1&t=x%0D%0Ay&s=3&h=4&go=Go&out=5";
    let open = Navigation::Open {
        url: Url::parse(&format!("https://example.test/search?{entries}")).unwrap(),
        replace: false,
    };
    assert_eq!(ctx.take_navigations(), [open]);

    let mut submit = |script: &str| {
        ctx.eval(script).expect("script");
        click(&mut ctx, "go");
        ctx.take_navigations()
    };
    let sent = |content_type: &str, body: &str| Navigation::Submit {
        url: Url::parse("https://example.test/search?old=1").unwrap(),
        content_type: content_type.into(),
        body: body.into(),
    };
    assert_eq!(
        submit("$('f').method = 'post'"),
        [sent("application/x-www-form-urlencoded", entries)]
    );
    let all = submit("$('f').enctype = 'multipart/form-data'");
    let [
        Navigation::Submit {
            content_type, body, ..
        },
    ] = &all[..]
    else {
        panic!("{all:?}");
    };
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .expect("boundary");
    let first = "\r\nContent-Disposition: form-data; name=\"q\"\r\n\r\na b&ü\r\n--";
    assert!(
        body.starts_with(&format!("--{boundary}{first}{boundary}\r\n")),
        "{body}"
    );
    assert!(
        body.ends_with(&format!("\r\n5\r\n--{boundary}--\r\n")),
        "{body}"
    );

    ctx.eval(
        "const form = document.forms.f;
         log.push(form === $('f'), form.q.value, form.e.value, form[0].id, form.nothing,
           form instanceof HTMLElement, document.forms.other);",
    )
    .expect("names");
    assert_eq!(log(&mut ctx), "true a b&ü 2 q  true ");
    let mut submit = |script: &str| {
        ctx.eval(script).expect("script");
        click(&mut ctx, "go");
        ctx.take_navigations()
    };
    // A rule is broken, and then a script takes care of it.
    assert_eq!(submit("$('q').value = ''"), []);
    let script = "$('q').value = '1';
         $('f').addEventListener('submit', (event) => {
           event.preventDefault();
           const data = new FormData(event.target);
           log.push(data.get('q'), data.has('go'), [...data.keys()].length);
         })";
    assert_eq!(submit(script), []);
    assert_eq!(log(&mut ctx), "1 false 7");
    // Scripts can send it themselves.
    ctx.eval("$('f').enctype = 'text/plain'; $('f').submit()")
        .expect("script");
    let lines = "q=1\r\nc=on\r\nd=1\r\nt=x\r\ny\r\ns=3\r\nh=4\r\nout=5\r\n";
    assert_eq!(ctx.take_navigations(), [sent("text/plain", lines)]);
}

/// A page with a console, whose timers and promises ran.
fn console_of(ctx: &mut WebContext) -> Vec<String> {
    ctx.run_event_loop(100).expect("event loop");
    let messages = ctx.take_console_messages();
    messages.into_iter().map(|message| message.text).collect()
}

const ASK: &str = "
    const log = (...parts) => console.log(parts.join(' '));
    const { geolocation, mediaDevices, permissions, clipboard } = navigator;
    geolocation.getCurrentPosition(
      () => log('found'),
      (error) => log('place', error.code === error.PERMISSION_DENIED),
    );
    permissions.query({ name: 'camera' }).then((status) => log('query', status.state));
    permissions.query({ name: 'mind' }).catch((error) => log('query', error.name));
    Notification.requestPermission().then((answer) => log(answer, Notification.permission));
    new Notification('Hello').onerror = () => log('not shown');
    if (isSecureContext) {
      mediaDevices.getUserMedia({ audio: true }).catch((error) => log('media', error.name));
      mediaDevices.getUserMedia({}).catch((error) => log('media', error.name));
      mediaDevices.enumerateDevices().then((devices) => log('devices', devices.length));
      clipboard.writeText('x').catch((error) => log('copy', error.name));
    }
    log(typeof mediaDevices, typeof clipboard);";

#[test]
fn pages_learn_at_once_that_they_do_not_get_devices() {
    for (url, is_secure) in [("https://a.example/", true), ("http://a.example/", false)] {
        let mut ctx = WebContext::new(document("<p>")).unwrap();
        ctx.set_page(&Url::parse(url).unwrap(), 100.0, 100.0);
        ctx.eval(ASK).unwrap();
        let mut lines = console_of(&mut ctx);
        lines.sort();
        let mut expected = vec![
            "denied denied",
            "not shown",
            "place true",
            "query TypeError",
            "query denied",
        ];
        let mut refused = vec![PermissionType::Geolocation, PermissionType::Notifications];
        if is_secure {
            expected.extend([
                "copy NotAllowedError",
                "devices 0",
                "media NotAllowedError",
                "media TypeError",
                "object object",
            ]);
            refused.extend([PermissionType::Microphone, PermissionType::ClipboardWrite]);
        } else {
            expected.push("undefined undefined");
        }
        expected.sort_unstable();
        assert_eq!(lines, expected, "{url}");
        assert_eq!(ctx.take_refused(), refused, "{url}");
        assert!(ctx.take_refused().is_empty());
        assert!(ctx.take_errors().is_empty());
    }
}

#[test]
fn granted_permissions_are_unavailable_not_denied() {
    let mut ctx = WebContext::new(document("<p>")).unwrap();
    ctx.set_page(&Url::parse("https://a.example/").unwrap(), 100.0, 100.0);
    ctx.set_granted_permissions(vec![
        PermissionType::Geolocation,
        PermissionType::Microphone,
        PermissionType::Camera,
        PermissionType::Notifications,
        PermissionType::ClipboardWrite,
    ]);
    ctx.eval(ASK).unwrap();
    let mut lines = console_of(&mut ctx);
    lines.sort();
    let mut expected = vec![
        "copy NotFoundError",
        "devices 0",
        "granted granted",
        "media NotFoundError",
        "media TypeError",
        "not shown",
        "object object",
        "place false",
        "query TypeError",
        "query granted",
    ];
    expected.sort_unstable();
    assert_eq!(lines, expected);
    // Nothing was refused: every ask had a grant.
    assert!(ctx.take_refused().is_empty());
    assert!(ctx.take_errors().is_empty());
}

#[test]
fn revoking_permissions_changes_what_an_open_page_is_told() {
    let mut ctx = WebContext::new(document("<p>")).unwrap();
    ctx.set_page(&Url::parse("https://a.example/").unwrap(), 100.0, 100.0);
    ctx.set_granted_permissions(vec![PermissionType::Notifications]);
    let granted = ctx.eval("Notification.permission").expect("script");
    assert_eq!(granted.value, HostValue::String("granted".into()));
    // The user revokes while the page is open; the browser re-reads the
    // grants before the page continues, so the same page now sees denied.
    ctx.set_granted_permissions(vec![]);
    let denied = ctx.eval("Notification.permission").expect("script");
    assert_eq!(denied.value, HostValue::String("denied".into()));
    assert!(ctx.take_refused().is_empty());
}

#[test]
fn fingerprint_surface_is_uniform() {
    let mut ctx = WebContext::new(document("<p>")).unwrap();
    ctx.set_page(&Url::parse("https://a.example/").unwrap(), 100.0, 100.0);
    let result = ctx
        .eval(
            "
            const canvas = document.createElement('canvas');
            [
              String(canvas.getContext('2d')),
              String(canvas.getContext('webgl')),
              navigator.userAgent,
              navigator.platform,
              navigator.vendor,
              navigator.hardwareConcurrency,
              navigator.maxTouchPoints,
              navigator.webdriver,
              new Date().getTimezoneOffset(),
            ].join('|')",
        )
        .expect("script");
    assert_eq!(
        result.value,
        HostValue::String("null|null|Aegis/0.1|Linux x86_64||2|0|false|0".into())
    );
}

#[test]
fn pages_work_without_their_scripts() {
    let html = "<body onload=\"document.title = 'ran'\"><title>old</title>\
        <script>document.title = 'ran'</script><noscript><p>None</p></noscript>\
        <button onclick=\"document.title = 'ran'\">B</button>\
        <a id=code href=\"javascript:document.title = 'ran'\">C</a><a id=link href=/next>D</a>";
    for runs_scripts in [true, false] {
        let config = WebConfig {
            runs_scripts,
            ..WebConfig::default()
        };
        let html = if runs_scripts {
            aegis_html::parse_document_with_scripts(html)
        } else {
            aegis_html::parse_document(html)
        };
        let mut ctx = WebContext::with_config(html.unwrap(), config).unwrap();
        ctx.set_page(&Url::parse("https://a.example/").unwrap(), 100.0, 100.0);
        let count = usize::from(runs_scripts);
        assert_eq!(ctx.run_document_scripts().unwrap().len(), count);
        ctx.set_ready_state(ReadyState::Complete);
        let (buttons, links) = {
            let document = ctx.document();
            let find = |tag: &str| {
                let nodes = document.descendants(document.root()).unwrap();
                let nodes = nodes.filter(|&node| document.tag_name(node) == Ok(tag));
                nodes.collect::<Vec<_>>()
            };
            assert_eq!(find("p").len(), 1 - count);
            (find("button"), find("a"))
        };
        for node in [buttons[0], links[0]] {
            ctx.click(node, 0.0, 0.0, None, ClickKind::Main);
        }
        // The user can still go on.
        ctx.click(links[1], 0.0, 0.0, None, ClickKind::Main);
        assert_eq!(ctx.take_navigations().len(), 1);
        assert!(ctx.take_errors().is_empty());
        let title = ctx.eval("document.title").unwrap().text;
        assert_eq!(title, if runs_scripts { "ran" } else { "old" });
    }
}

#[test]
fn computed_styles_answer_for_pseudo_elements() {
    let facts = run(
        "<!doctype html><body><p id=p>x</p></body>",
        r#"
        const p = document.getElementById('p');
        const before = getComputedStyle(p, '::before');
        const after = getComputedStyle(p, ':after');
        const marker = getComputedStyle(p, '::marker');
        [before.getPropertyValue('content'), before.getPropertyValue('color'),
         after.getPropertyValue('content'), marker.getPropertyValue('content'),
         getComputedStyle(p).getPropertyValue('content')].join('|');
        "#,
    );
    assert_eq!(facts, "none||none|none|");
}
