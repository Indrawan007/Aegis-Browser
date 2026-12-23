use std::rc::Rc;

use boa_engine::object::builtins::{JsArray, JsFunction};
use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::{Attribute, PropertyDescriptor};
use boa_engine::{Context, JsObject, JsString, JsValue, NativeFunction, Source, js_string};

use crate::error::JsError;
use crate::host::{
    FunctionId, HostFn, HostMethod, HostObjectRef, HostObjectType, HostProperty, HostValue,
    NativeHostFn, allocate_function_id, get_callback, get_host_type, host_error_to_js,
    map_engine_error, next_runtime_id, register_callback, register_host_type, register_runtime,
    unregister_runtime,
};

const HIDDEN_FUNCTIONS: &str = "__aegis_functions";
const HIDDEN_OBJECTS: &str = "__aegis_objects";
const HIDDEN_REF: &str = "__aegis_ref";
const HIDDEN_FN_ID: &str = "__aegis_function_id";

/// Resource limits applied to a JavaScript runtime.
///
/// The limits are enforced by Boa's runtime checks plus wrapper-level source
/// and callback-handle limits. They are application-level guards, not a
/// substitute for operating-system process limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsLimits {
    /// Maximum script source size in bytes.
    pub max_script_bytes: usize,
    /// Maximum loop iterations per execution. `u64::MAX` disables the guard.
    pub max_loop_iterations: u64,
    /// Maximum JavaScript function recursion depth.
    pub max_recursion_depth: usize,
    /// Maximum VM stack size.
    pub max_stack_size: usize,
    /// Maximum number of JavaScript functions retained across callbacks.
    pub max_function_handles: u32,
}

impl Default for JsLimits {
    fn default() -> Self {
        Self {
            max_script_bytes: 2 * 1024 * 1024,
            max_loop_iterations: 2_000_000,
            max_recursion_depth: 256,
            max_stack_size: 10 * 1024,
            max_function_handles: 65_536,
        }
    }
}

impl JsLimits {
    /// Returns false if any guard is disabled with a zero value.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.max_script_bytes > 0
            && self.max_loop_iterations > 0
            && self.max_recursion_depth > 0
            && self.max_stack_size > 0
            && self.max_function_handles > 0
    }
}

/// Configuration for a [`JsRuntime`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JsConfig {
    pub limits: JsLimits,
}

/// Result of evaluating a script.
#[derive(Clone, Debug, PartialEq)]
pub struct JsEvaluation {
    /// Result value converted across the host boundary.
    pub value: HostValue,
    /// JavaScript string coercion of the result, for console/debug display.
    pub text: String,
    /// JavaScript `typeof` result.
    pub value_type: String,
}

/// Re-entrant host call context passed to Rust callbacks invoked by JavaScript.
///
/// It allows a host method (for example DOM event dispatch) to synchronously
/// invoke a JavaScript callback while still inside the JavaScript call. Host
/// code must not hold a `RefCell` borrow of shared host state across a nested
/// JavaScript call, because the callback may re-enter host bindings.
pub struct HostCall<'a> {
    pub(crate) runtime_id: u64,
    pub(crate) context: &'a mut Context,
}

impl HostCall<'_> {
    /// Call a retained JavaScript function with `undefined` as `this`.
    pub fn call_function(
        &mut self,
        id: FunctionId,
        args: &[HostValue],
    ) -> Result<HostValue, JsError> {
        self.call_function_with_this(id, None, args)
    }

    /// Call a retained JavaScript function with an optional `this` value.
    pub fn call_function_with_this(
        &mut self,
        id: FunctionId,
        this: Option<&HostValue>,
        args: &[HostValue],
    ) -> Result<HostValue, JsError> {
        call_function_in_context(self.runtime_id, id, this, args, self.context)
    }
}

/// A single-threaded Boa JavaScript context with safe host bindings.
///
/// The wrapper never exposes filesystem, network, or process APIs to scripts.
/// Host layers explicitly register the functions and objects they want to
/// expose, keeping the runtime independent from DOM and browser APIs.
pub struct JsRuntime {
    context: Context,
    runtime_id: u64,
    limits: JsLimits,
}

impl JsRuntime {
    /// Create a runtime with default limits.
    pub fn new() -> Result<Self, JsError> {
        Self::with_limits(JsLimits::default())
    }

    /// Create a runtime with custom limits.
    pub fn with_limits(limits: JsLimits) -> Result<Self, JsError> {
        if !limits.is_valid() {
            return Err(JsError::InvalidHostBinding {
                message: "all JavaScript limits must be non-zero".into(),
            });
        }
        let runtime_id = next_runtime_id();
        register_runtime(runtime_id, limits.max_function_handles);

        let mut context = Context::default();
        {
            let runtime_limits = context.runtime_limits_mut();
            runtime_limits.set_loop_iteration_limit(limits.max_loop_iterations);
            runtime_limits.set_recursion_limit(limits.max_recursion_depth);
            runtime_limits.set_stack_size_limit(limits.max_stack_size);
        }

        let functions = ObjectInitializer::new(&mut context).build();
        let objects = ObjectInitializer::new(&mut context).build();
        context
            .register_global_property(js_string!(HIDDEN_FUNCTIONS), functions, Attribute::empty())
            .map_err(map_engine_error)?;
        context
            .register_global_property(js_string!(HIDDEN_OBJECTS), objects, Attribute::empty())
            .map_err(map_engine_error)?;

        Ok(Self {
            context,
            runtime_id,
            limits,
        })
    }

    /// The active resource limits.
    #[must_use]
    pub const fn limits(&self) -> JsLimits {
        self.limits
    }

    /// Register a host function as a global non-constructor callable.
    pub fn register_function(
        &mut self,
        name: &str,
        arity: usize,
        function: HostFn,
    ) -> Result<(), JsError> {
        if name.is_empty() {
            return Err(JsError::InvalidHostBinding {
                message: "host function name must not be empty".into(),
            });
        }
        let native = make_native(self.runtime_id, function);
        self.context
            .register_global_builtin_callable(JsString::from(name), arity, native)
            .map_err(map_engine_error)
    }

    /// Register a host object type. Objects are created lazily when a host
    /// function or global binding returns a reference of that type.
    pub fn register_host_type(&mut self, spec: HostObjectType) -> Result<(), JsError> {
        register_host_type(self.runtime_id, Rc::new(spec))
    }

    /// Register a host object as a global property.
    pub fn register_global_object(
        &mut self,
        name: &str,
        reference: HostObjectRef,
    ) -> Result<(), JsError> {
        if name.is_empty() {
            return Err(JsError::InvalidHostBinding {
                message: "global object name must not be empty".into(),
            });
        }
        let value = host_value_to_js(
            &HostValue::Object(reference),
            self.runtime_id,
            &mut self.context,
        )?;
        self.context
            .register_global_property(JsString::from(name), value, Attribute::all())
            .map_err(map_engine_error)
    }

    /// Register a primitive host value as a global property.
    pub fn register_global_value(&mut self, name: &str, value: &HostValue) -> Result<(), JsError> {
        let js_value = host_value_to_js(value, self.runtime_id, &mut self.context)?;
        self.context
            .register_global_property(JsString::from(name), js_value, Attribute::all())
            .map_err(map_engine_error)
    }

    /// Bind an alias such as `window` to the global object.
    pub fn register_global_alias(&mut self, name: &str) -> Result<(), JsError> {
        let global = self.context.global_object();
        self.context
            .register_global_property(JsString::from(name), global, Attribute::all())
            .map_err(map_engine_error)
    }

    /// Evaluate a classic script and run queued promise microtasks.
    pub fn eval(&mut self, source: &str) -> Result<JsEvaluation, JsError> {
        if source.len() > self.limits.max_script_bytes {
            return Err(JsError::ScriptTooLarge {
                actual: source.len(),
                max: self.limits.max_script_bytes,
            });
        }
        let result = self
            .context
            .eval(Source::from_bytes(source))
            .map_err(map_engine_error)?;
        self.context.run_jobs();
        let text = result
            .to_string(&mut self.context)
            .map(|value| value.to_std_string_lossy())
            .unwrap_or_default();
        let value_type = result.type_of().to_owned();
        let value = value_to_host(&result, self.runtime_id, &mut self.context)?;
        Ok(JsEvaluation {
            value,
            text,
            value_type,
        })
    }

    /// Call a retained JavaScript function with `undefined` as `this`.
    pub fn call_function(
        &mut self,
        id: FunctionId,
        args: &[HostValue],
    ) -> Result<HostValue, JsError> {
        self.call_function_with_this(id, None, args)
    }

    /// Call a retained JavaScript function with an optional `this` value.
    pub fn call_function_with_this(
        &mut self,
        id: FunctionId,
        this: Option<&HostValue>,
        args: &[HostValue],
    ) -> Result<HostValue, JsError> {
        let result = call_function_in_context(self.runtime_id, id, this, args, &mut self.context)?;
        self.context.run_jobs();
        Ok(result)
    }

    /// Run queued promise jobs/microtasks.
    pub fn run_jobs(&mut self) {
        self.context.run_jobs();
    }
}

impl Drop for JsRuntime {
    fn drop(&mut self) {
        unregister_runtime(self.runtime_id);
    }
}

fn call_function_in_context(
    runtime_id: u64,
    id: FunctionId,
    this: Option<&HostValue>,
    args: &[HostValue],
    context: &mut Context,
) -> Result<HostValue, JsError> {
    let function = resolve_function(runtime_id, id, context)?;
    let mut js_args = Vec::with_capacity(args.len());
    for arg in args {
        js_args.push(host_value_to_js(arg, runtime_id, context)?);
    }
    let this_value = match this {
        Some(value) => host_value_to_js(value, runtime_id, context)?,
        None => JsValue::undefined(),
    };
    let result = function
        .call(&this_value, &js_args, context)
        .map_err(map_engine_error)?;
    value_to_host(&result, runtime_id, context)
}

fn make_native(runtime_id: u64, callback: NativeHostFn) -> NativeFunction {
    let token = register_callback(runtime_id, callback);
    NativeFunction::from_copy_closure(move |_this, args, context| {
        let Some(callback) = get_callback(token, runtime_id) else {
            return Err(boa_engine::JsNativeError::error()
                .with_message("host callback is no longer registered")
                .into());
        };
        let mut host_args = Vec::with_capacity(args.len());
        for arg in args {
            host_args.push(value_to_host(arg, runtime_id, context).map_err(host_error_to_js)?);
        }
        let mut call = HostCall {
            runtime_id,
            context,
        };
        let result = callback(&mut call, &host_args).map_err(host_error_to_js)?;
        host_value_to_js(&result, runtime_id, call.context).map_err(host_error_to_js)
    })
}

fn hidden_object(context: &mut Context, name: &str) -> Result<JsObject, JsError> {
    let global = context.global_object();
    let value = global
        .get(JsString::from(name), context)
        .map_err(map_engine_error)?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| JsError::InvalidHostBinding {
            message: format!("hidden runtime object `{name}` is missing"),
        })
}

fn intern_function(
    runtime_id: u64,
    function: &JsObject,
    context: &mut Context,
) -> Result<FunctionId, JsError> {
    if let Ok(existing) = function.get(JsString::from(HIDDEN_FN_ID), context) {
        if let Some(number) = existing.as_number() {
            let value = number as u32;
            if f64::from(value) == number {
                return Ok(FunctionId(value));
            }
        }
    }
    let id = allocate_function_id(runtime_id)?;
    let functions = hidden_object(context, HIDDEN_FUNCTIONS)?;
    let key = JsString::from(id.0.to_string());
    functions
        .set(key, function.clone(), true, context)
        .map_err(map_engine_error)?;
    let descriptor = PropertyDescriptor::builder()
        .value(JsValue::from(i64::from(id.0)))
        .writable(false)
        .enumerable(false)
        .configurable(false)
        .build();
    function
        .define_property_or_throw(JsString::from(HIDDEN_FN_ID), descriptor, context)
        .map_err(|_| JsError::InvalidHostBinding {
            message: "JavaScript function cannot be retained as a host handle".into(),
        })?;
    Ok(id)
}

fn resolve_function(
    runtime_id: u64,
    id: FunctionId,
    context: &mut Context,
) -> Result<JsObject, JsError> {
    let _ = runtime_id;
    let functions = hidden_object(context, HIDDEN_FUNCTIONS)?;
    let key = JsString::from(id.0.to_string());
    let value = functions.get(key, context).map_err(map_engine_error)?;
    let object = value
        .as_object()
        .cloned()
        .ok_or(JsError::InvalidFunctionHandle)?;
    if !object.is_callable() {
        return Err(JsError::InvalidFunctionHandle);
    }
    Ok(object)
}

fn parse_host_ref(value: &str) -> Option<HostObjectRef> {
    let (type_name, key) = value.split_once('\u{1f}')?;
    if type_name.is_empty() {
        return None;
    }
    Some(HostObjectRef::new(type_name, key))
}

fn value_to_host(
    value: &JsValue,
    runtime_id: u64,
    context: &mut Context,
) -> Result<HostValue, JsError> {
    match value {
        JsValue::Undefined => Ok(HostValue::Undefined),
        JsValue::Null => Ok(HostValue::Null),
        JsValue::Boolean(value) => Ok(HostValue::Bool(*value)),
        JsValue::Integer(value) => Ok(HostValue::Number(f64::from(*value))),
        JsValue::Rational(value) => Ok(HostValue::Number(*value)),
        JsValue::String(value) => Ok(HostValue::String(value.to_std_string_lossy())),
        JsValue::BigInt(_) | JsValue::Symbol(_) => {
            let text = value
                .to_string(context)
                .map(|text| text.to_std_string_lossy())
                .unwrap_or_default();
            Ok(HostValue::String(text))
        }
        JsValue::Object(object) => {
            if object.is_callable() {
                return Ok(HostValue::Function(intern_function(
                    runtime_id, object, context,
                )?));
            }
            let reference = object
                .get(JsString::from(HIDDEN_REF), context)
                .ok()
                .and_then(|hidden| hidden.as_string().map(|value| value.to_std_string_lossy()))
                .and_then(|value| parse_host_ref(&value));
            if let Some(reference) = reference {
                return Ok(HostValue::Object(reference));
            }
            let text = JsValue::Object(object.clone())
                .to_string(context)
                .map(|text| text.to_std_string_lossy())
                .unwrap_or_default();
            Ok(HostValue::String(text))
        }
    }
}

fn host_value_to_js(
    value: &HostValue,
    runtime_id: u64,
    context: &mut Context,
) -> Result<JsValue, JsError> {
    match value {
        HostValue::Undefined => Ok(JsValue::undefined()),
        HostValue::Null => Ok(JsValue::null()),
        HostValue::Bool(value) => Ok(JsValue::from(*value)),
        HostValue::Number(value) => Ok(JsValue::from(*value)),
        HostValue::String(value) => Ok(JsValue::from(JsString::from(value.as_str()))),
        HostValue::Function(id) => {
            let function = resolve_function(runtime_id, *id, context)?;
            Ok(JsValue::from(function))
        }
        HostValue::Object(reference) => {
            let objects = hidden_object(context, HIDDEN_OBJECTS)?;
            let key = JsString::from(reference.encoded());
            let existing = objects
                .get(key.clone(), context)
                .map_err(map_engine_error)?;
            if let Some(object) = existing.as_object() {
                return Ok(JsValue::from(object.clone()));
            }
            let object = build_host_object(reference, runtime_id, context)?;
            objects
                .set(key, object.clone(), true, context)
                .map_err(map_engine_error)?;
            Ok(JsValue::from(object))
        }
        HostValue::List(values) => {
            let values = values
                .iter()
                .map(|value| host_value_to_js(value, runtime_id, context))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(JsValue::from(JsArray::from_iter(values, context)))
        }
    }
}

fn build_host_object(
    reference: &HostObjectRef,
    runtime_id: u64,
    context: &mut Context,
) -> Result<JsObject, JsError> {
    let spec = get_host_type(runtime_id, &reference.type_name).ok_or_else(|| {
        JsError::InvalidHostBinding {
            message: format!(
                "host object type `{}` is not registered",
                reference.type_name
            ),
        }
    })?;

    let mut accessors: Vec<(String, Option<JsFunction>, Option<JsFunction>)> =
        Vec::with_capacity(spec.properties.len());
    for (name, property) in &spec.properties {
        let getter = build_accessor_function(name, property, reference, runtime_id, context)?;
        accessors.push((name.clone(), getter.0, getter.1));
    }

    let mut builder = ObjectInitializer::new(context);
    builder.property(
        js_string!(HIDDEN_REF),
        JsString::from(reference.encoded()),
        Attribute::empty(),
    );
    for (name, getter, setter) in accessors {
        builder.accessor(JsString::from(name), getter, setter, Attribute::all());
    }
    for method in &spec.methods {
        let reference = reference.clone();
        let handler = method.handler.clone();
        let callback: NativeHostFn = Rc::new(move |call, args| handler(&reference, call, args));
        let native = make_native(runtime_id, callback);
        builder.function(native, JsString::from(method.name.as_str()), method.length);
    }
    Ok(builder.build())
}

type AccessorPair = (Option<JsFunction>, Option<JsFunction>);

fn build_accessor_function(
    name: &str,
    property: &HostProperty,
    reference: &HostObjectRef,
    runtime_id: u64,
    context: &mut Context,
) -> Result<AccessorPair, JsError> {
    let getter = if let Some(handler) = property.get.clone() {
        let reference = reference.clone();
        let callback: NativeHostFn = Rc::new(move |_call, _args| handler(&reference));
        let native = make_native(runtime_id, callback);
        Some(
            FunctionObjectBuilder::new(context.realm(), native)
                .name(JsString::from(name))
                .length(0)
                .constructor(false)
                .build(),
        )
    } else {
        None
    };
    let setter = if let Some(handler) = property.set.clone() {
        let reference = reference.clone();
        let callback: NativeHostFn = Rc::new(move |_call, args| {
            let value = args.first().cloned().unwrap_or(HostValue::Undefined);
            handler(&reference, &value)?;
            Ok(HostValue::Undefined)
        });
        let native = make_native(runtime_id, callback);
        Some(
            FunctionObjectBuilder::new(context.realm(), native)
                .name(JsString::from(format!("set_{name}")))
                .length(1)
                .constructor(false)
                .build(),
        )
    } else {
        None
    };
    if getter.is_none() && setter.is_none() {
        return Err(JsError::InvalidHostBinding {
            message: format!("property `{name}` has neither getter nor setter"),
        });
    }
    Ok((getter, setter))
}

/// Re-exported method wrapper used by host layers when constructing specs.
#[must_use]
pub fn host_method(
    name: impl Into<String>,
    arity: usize,
    handler: Rc<crate::host::HostMethodHandler>,
) -> HostMethod {
    HostMethod::new(name, arity, handler)
}
