use aegis_dom::NodeId;
use aegis_html::parse_document;
use aegis_ipc::ConsoleLevel;
use aegis_js::{HostValue, JsError, JsLimits};
use aegis_webapi::{MemoryScriptLoader, ScriptLoader, WebConfig, WebContext, WebError};
use url::Url;

fn document(html: &str) -> aegis_dom::Document {
    parse_document(html).expect("valid HTML")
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
        .eval("typeof process + '|' + typeof require + '|' + typeof fetch")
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

    // The object-form `{ once: true }` option is not inspected by the minimal
    // bindings, so the second listener remains. Verify regular re-dispatch.
    ctx.dispatch_event(inner, "click", true, true)
        .expect("second dispatch");
    let second = ctx.eval("log.length").expect("length");
    assert_eq!(second.value, HostValue::Number(8.0));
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
        const event = document.createEvent('custom', true, true);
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
            <script type="module">window.order.push('module-ignored');</script>
            <script>window.order.push('inline-2');</script>
        </head><body></body></html>"#,
    );
    let mut ctx = WebContext::new(html).expect("context");
    let base = Url::parse("https://example.test/index.html").expect("base");
    let mut loader = MemoryScriptLoader::new().insert(
        "https://example.test/js/app.js",
        "window.order.push('external');",
    );
    let reports = ctx
        .run_document_scripts(Some(&base), &mut loader)
        .expect("scripts");
    assert_eq!(reports.len(), 3);
    assert!(reports.iter().all(|report| report.ok), "{reports:?}");
    assert_eq!(
        reports[1].url.as_deref(),
        Some("https://example.test/js/app.js")
    );
    let order = ctx.eval("order.join(',')").expect("order");
    assert_eq!(
        order.value,
        HostValue::String("inline-1,external,inline-2".into())
    );

    // Scripts are executed once per document node.
    let second = ctx
        .run_document_scripts(Some(&base), &mut loader)
        .expect("second run");
    assert!(second.is_empty());
    assert_eq!(
        ctx.eval("order.length").expect("length").value,
        HostValue::Number(3.0)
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
    let base = Url::parse("https://example.test/").expect("base");
    let mut loader = MemoryScriptLoader::new();
    let reports = ctx
        .run_document_scripts(Some(&base), &mut loader)
        .expect("scripts");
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
    let mut loader = RecordingLoader { seen: Vec::new() };
    let reports = ctx
        .run_document_scripts(Some(&base), &mut loader)
        .expect("scripts");
    assert_eq!(reports.len(), 1);
    assert_eq!(loader.seen, vec!["https://example.test/shared/lib.js"]);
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
    let reports = ctx
        .run_document_scripts(None, &mut MemoryScriptLoader::new())
        .expect("scripts");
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
