use std::cell::{Cell, RefCell};
use std::rc::Rc;

use aegis_js::{
    FunctionId, HostMethod, HostObjectRef, HostObjectType, HostProperty, HostValue, JsError,
    JsLimits, JsRuntime,
};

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
            Rc::new(|_call, args| {
                let left = args.first().map(number).transpose()?.unwrap_or(0.0);
                let right = args.get(1).map(number).transpose()?.unwrap_or(0.0);
                Ok(HostValue::Number(left + right))
            }),
        )
        .expect("register add");
    runtime
        .register_function(
            "fail",
            0,
            Rc::new(|_call, _| Err(JsError::host("host failure"))),
        )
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
            Rc::new(move |_call, args| {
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
fn host_objects_have_stable_identity_and_live_properties() {
    let mut runtime = JsRuntime::new().expect("runtime");
    let count = Rc::new(Cell::new(1));
    let get_count = Rc::clone(&count);
    let set_count = Rc::clone(&count);
    let method_count = Rc::clone(&count);

    let spec = HostObjectType::new("Counter")
        .property(
            "count",
            HostProperty::accessor(
                Rc::new(move |_| Ok(HostValue::Number(f64::from(get_count.get())))),
                Rc::new(move |_, value| {
                    let number = value
                        .as_number()
                        .ok_or_else(|| JsError::host("expected number"))?;
                    set_count.set(number as i32);
                    Ok(())
                }),
            ),
        )
        .method(HostMethod::new(
            "increment",
            0,
            Rc::new(move |_, _call, _| {
                let next = method_count.get() + 1;
                method_count.set(next);
                Ok(HostValue::Number(f64::from(next)))
            }),
        ));
    runtime.register_host_type(spec).expect("register type");
    runtime
        .register_global_object("counter", HostObjectRef::new("Counter", "main"))
        .expect("register global object");

    assert_eq!(
        runtime.eval("counter.count").expect("getter").value,
        HostValue::Number(1.0)
    );
    runtime.eval("counter.count = 10").expect("setter");
    assert_eq!(count.get(), 10);
    assert_eq!(
        runtime.eval("counter.increment()").expect("method").value,
        HostValue::Number(11.0)
    );
    assert_eq!(
        runtime
            .eval("counter === counter && counter.count")
            .expect("identity")
            .value,
        HostValue::Number(11.0)
    );

    runtime.eval("globalThis.saved = counter;").expect("save");
    count.set(5);
    assert_eq!(
        runtime.eval("saved.count").expect("saved getter").value,
        HostValue::Number(5.0)
    );
    assert!(matches!(
        runtime.eval("counter.missing()"),
        Err(JsError::Runtime { .. })
    ));
}

#[test]
fn rejects_duplicate_host_types_and_unknown_objects() {
    let mut runtime = JsRuntime::new().expect("runtime");
    runtime
        .register_host_type(HostObjectType::new("Thing"))
        .expect("first registration");
    assert!(matches!(
        runtime.register_host_type(HostObjectType::new("Thing")),
        Err(JsError::InvalidHostBinding { .. })
    ));
    assert!(matches!(
        runtime.register_global_object("ghost", HostObjectRef::new("Missing", "x")),
        Err(JsError::InvalidHostBinding { .. })
    ));
}

#[test]
fn global_values_and_window_alias_work() {
    let mut runtime = JsRuntime::new().expect("runtime");
    runtime
        .register_global_value("answer", &HostValue::Number(42.0))
        .expect("global value");
    runtime
        .register_global_alias("window")
        .expect("global alias");
    assert_eq!(
        runtime.eval("window.answer").expect("alias").value,
        HostValue::Number(42.0)
    );
    assert_eq!(
        runtime
            .eval("window === globalThis")
            .expect("identity")
            .value,
        HostValue::Bool(true)
    );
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
