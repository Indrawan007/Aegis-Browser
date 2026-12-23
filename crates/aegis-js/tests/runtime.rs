use std::cell::RefCell;
use std::rc::Rc;

use aegis_js::{FunctionId, HostFn, HostValue, JsError, JsLimits, JsRuntime};

fn number(value: &HostValue) -> Result<f64, JsError> {
    value
        .as_number()
        .ok_or_else(|| JsError::host("expected a number"))
}

#[test]
fn executes_ecmascript_and_runs_microtasks() {
    let mut runtime = JsRuntime::new().expect("runtime");
    let result = runtime
        .eval(
            "let total = 1 + 2;\n\
             Promise.resolve().then(() => { globalThis.done = 42; });\n\
             total;",
        )
        .expect("script should run");
    assert_eq!(result.value, HostValue::Number(3.0));
    assert_eq!(result.text, "3");
    assert_eq!(result.value_type, "number");

    let done = runtime.eval("done").expect("microtask value");
    assert_eq!(done.value, HostValue::Number(42.0));
}

#[test]
fn reports_syntax_and_runtime_errors_without_panicking() {
    let mut runtime = JsRuntime::new().expect("runtime");

    assert!(matches!(
        runtime.eval("let = ;"),
        Err(JsError::Syntax { .. })
    ));
    assert!(matches!(
        runtime.eval("(() => { throw new Error('boom'); })()"),
        Err(JsError::Runtime { .. })
    ));
    assert!(matches!(
        runtime.eval("missingVariable"),
        Err(JsError::Runtime { .. })
    ));
    assert!(matches!(
        runtime.eval("null.value"),
        Err(JsError::Runtime { .. })
    ));

    // The runtime remains usable after errors.
    assert_eq!(
        runtime.eval("40 + 2").expect("usable").value,
        HostValue::Number(42.0)
    );
}

#[test]
fn enforces_script_size_loop_and_recursion_limits() {
    let mut runtime = JsRuntime::with_limits(JsLimits {
        max_script_bytes: 64,
        max_loop_iterations: 100,
        max_recursion_depth: 16,
        max_stack_size: 1024,
        max_function_handles: 8,
    })
    .expect("runtime");

    assert!(matches!(
        runtime.eval(&"1".repeat(100)),
        Err(JsError::ScriptTooLarge { .. })
    ));
    assert!(runtime.eval("while (false) {}").is_ok());

    let mut limited = JsRuntime::with_limits(JsLimits {
        max_loop_iterations: 100,
        ..JsLimits::default()
    })
    .expect("runtime");
    assert!(matches!(
        limited.eval("while (true) {}"),
        Err(JsError::LimitExceeded { .. })
    ));

    let mut recursive = JsRuntime::with_limits(JsLimits {
        max_recursion_depth: 8,
        ..JsLimits::default()
    })
    .expect("runtime");
    assert!(matches!(
        recursive.eval("function f() { return f(); } f();"),
        Err(JsError::LimitExceeded { .. })
    ));
}

#[test]
fn rejects_invalid_resource_limits() {
    let limits = JsLimits {
        max_loop_iterations: 0,
        ..JsLimits::default()
    };
    assert!(!limits.is_valid());
    assert!(matches!(
        JsRuntime::with_limits(limits),
        Err(JsError::InvalidHostBinding { .. })
    ));
}

#[test]
fn host_functions_bridge_values_and_errors() {
    let mut runtime = JsRuntime::new().expect("runtime");

    runtime
        .register_function(
            "add",
            2,
            Rc::new(|args| {
                let left = args.first().map(number).transpose()?.unwrap_or(0.0);
                let right = args.get(1).map(number).transpose()?.unwrap_or(0.0);
                Ok(HostValue::Number(left + right))
            }),
        )
        .expect("register add");
    runtime
        .register_function("fail", 0, Rc::new(|_| Err(JsError::host("host failure"))))
        .expect("register fail");

    assert_eq!(
        runtime.eval("add(20, 22)").expect("call").value,
        HostValue::Number(42.0)
    );
    let caught = runtime
        .eval("try { fail(); } catch (error) { error.message; }")
        .expect("caught");
    assert_eq!(caught.value, HostValue::String("host failure".into()));
}

#[test]
fn retains_and_calls_javascript_callback_handles() {
    let mut runtime = JsRuntime::new().expect("runtime");
    let saved: Rc<RefCell<Option<FunctionId>>> = Rc::new(RefCell::new(None));
    let saved_clone = Rc::clone(&saved);

    runtime
        .register_function(
            "saveCallback",
            1,
            Rc::new(move |args| {
                let id = args
                    .first()
                    .and_then(HostValue::as_function)
                    .ok_or_else(|| JsError::host("expected callback"))?;
                *saved_clone.borrow_mut() = Some(id);
                Ok(HostValue::Undefined)
            }),
        )
        .expect("register saveCallback");

    runtime
        .eval("saveCallback(function (value) { globalThis.answer = value * 2; });")
        .expect("register callback");
    let id = saved.borrow().expect("callback id");
    runtime
        .call_function(id, &[HostValue::Number(21.0)])
        .expect("invoke callback");
    assert_eq!(
        runtime.eval("answer").expect("answer").value,
        HostValue::Number(42.0)
    );
}

#[test]
fn prelude_gets_functions_that_scripts_cannot_reach() {
    let mut runtime = JsRuntime::new().expect("runtime");
    let join: HostFn = Rc::new(|args| {
        let texts: Vec<HostValue> = args.iter().rev().cloned().collect();
        Ok(HostValue::List(texts))
    });
    runtime
        .run_prelude(
            "(function (host) { globalThis.reversed = (...all) => host.reverse(...all).join(); })",
            [("reverse", join)],
        )
        .expect("prelude");
    assert_eq!(
        runtime
            .eval("reversed(1, null, 'x') + typeof host")
            .expect("call")
            .value,
        HostValue::String("x,,1undefined".into())
    );
    assert!(matches!(
        runtime.run_prelude("1", []),
        Err(JsError::Runtime { .. })
    ));
}

#[test]
fn collects_errors_of_promises_without_a_handler() {
    let mut runtime = JsRuntime::new().expect("runtime");
    runtime
        .eval(
            "Promise.reject(new Error('lost'));\n\
             Promise.reject(new Error('found')).catch(() => {});\n\
             (async () => { await null; missing(); })(); 1",
        )
        .expect("script");
    let errors = runtime.take_uncaught_errors();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors.iter().any(|error| error.contains("lost")));
    assert!(errors.iter().any(|error| error.contains("missing")));
    assert!(runtime.take_uncaught_errors().is_empty());
}

#[test]
fn host_layer_does_not_expose_process_or_filesystem_globals() {
    let mut runtime = JsRuntime::new().expect("runtime");
    assert_eq!(
        runtime
            .eval("typeof process + ',' + typeof require + ',' + typeof Deno")
            .expect("globals")
            .value,
        HostValue::String("undefined,undefined,undefined".into())
    );
}
