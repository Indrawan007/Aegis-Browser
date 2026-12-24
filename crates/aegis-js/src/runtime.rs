use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use boa_engine::builtins::promise::PromiseState;
use boa_engine::context::ContextBuilder;
use boa_engine::object::FunctionObjectBuilder;
use boa_engine::object::builtins::{JsArray, JsFunction, JsPromise};
use boa_engine::property::Attribute;
use boa_engine::{
    Context, JsNativeError, JsNativeErrorKind, JsObject, JsResult, JsString, JsValue, JsVariant,
    Module, NativeFunction, Source,
};

use crate::error::JsError;
use crate::host::{FunctionId, HostFn, HostValue};
use crate::jobs::{Hooks, JobQueue, UncaughtErrors};
use crate::modules::{ModuleHost, Modules};

/// Lines of an uncaught error that are kept: the message and the innermost
/// calls.
const MAX_ERROR_LINES: usize = 3;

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

/// A module that is ready to run.
pub struct JsModule(Module);

/// What native functions need while a script runs. Kept inside the context.
struct HostState {
    callbacks: RefCell<Vec<HostFn>>,
    functions: RefCell<Functions>,
    max_functions: usize,
}

/// JavaScript functions that the host holds.
#[derive(Default)]
struct Functions {
    list: Vec<JsObject>,
    ids: HashMap<JsObject, FunctionId>,
}

/// A single-threaded Boa JavaScript context with safe host bindings.
///
/// The wrapper never exposes filesystem, network, or process APIs to scripts.
/// Host layers explicitly register the functions they want to expose, keeping
/// the runtime independent from DOM and browser APIs.
pub struct JsRuntime {
    context: Context,
    uncaught: Rc<UncaughtErrors>,
    modules: Rc<Modules>,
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
        let uncaught = Rc::new(UncaughtErrors::default());
        let modules = Rc::new(Modules::new(limits.max_script_bytes));
        let mut context = ContextBuilder::new()
            .host_hooks(Rc::new(Hooks {
                uncaught: Rc::clone(&uncaught),
            }))
            .job_executor(Rc::new(JobQueue::new(Rc::clone(&uncaught))))
            // Boa's default loader reads files of the working directory.
            .module_loader(Rc::clone(&modules))
            .can_block(false)
            .build()
            .map_err(|error| map_engine_error(&error))?;
        let runtime_limits = context.runtime_limits_mut();
        runtime_limits.set_loop_iteration_limit(limits.max_loop_iterations);
        runtime_limits.set_recursion_limit(limits.max_recursion_depth);
        runtime_limits.set_stack_size_limit(limits.max_stack_size);
        context.insert_data(HostState {
            callbacks: RefCell::default(),
            functions: RefCell::default(),
            max_functions: limits.max_function_handles as usize,
        });
        Ok(Self {
            context,
            uncaught,
            modules,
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
        let function = native_function(name, arity, function, &mut self.context)?;
        self.context
            .register_global_property(
                JsString::from(name),
                function,
                Attribute::WRITABLE | Attribute::CONFIGURABLE,
            )
            .map_err(|error| map_engine_error(&error))
    }

    /// Run trusted host code before any script. `source` must evaluate to a
    /// function; it receives an object with `functions` that scripts cannot
    /// reach otherwise. The limit for loops does not apply to it.
    pub fn run_prelude(
        &mut self,
        source: &str,
        functions: impl IntoIterator<Item = (&'static str, HostFn)>,
    ) -> Result<(), JsError> {
        let host = JsObject::with_null_proto();
        for (name, function) in functions {
            let function = native_function(name, 0, function, &mut self.context)?;
            host.create_data_property_or_throw(JsString::from(name), function, &mut self.context)
                .map_err(|error| map_engine_error(&error))?;
        }
        let limit = self.limits.max_loop_iterations;
        let runtime_limits = self.context.runtime_limits_mut();
        runtime_limits.set_loop_iteration_limit(u64::MAX);
        let prelude = Source::from_bytes(source).with_path(Path::new("aegis:prelude"));
        let result = self.context.eval(prelude).and_then(|prelude| {
            let prelude = prelude.as_callable().ok_or_else(|| {
                JsNativeError::typ().with_message("the prelude is not a function")
            })?;
            prelude.call(&JsValue::undefined(), &[host.into()], &mut self.context)
        });
        let runtime_limits = self.context.runtime_limits_mut();
        runtime_limits.set_loop_iteration_limit(limit);
        result.map(drop).map_err(|error| map_engine_error(&error))
    }

    /// Evaluate a classic script and run queued promise microtasks.
    pub fn eval(&mut self, source: &str) -> Result<JsEvaluation, JsError> {
        let result = self.evaluate(source, "")?;
        let text = result
            .to_string(&mut self.context)
            .map(|value| value.to_std_string_lossy())
            .unwrap_or_default();
        Ok(JsEvaluation {
            value: value_to_host(&result, &mut self.context)?,
            text,
            value_type: result.type_of().to_owned(),
        })
    }

    /// Run a classic script and queued promise microtasks. `name` stands for
    /// the script in error messages.
    pub fn run_script(&mut self, source: &str, name: &str) -> Result<(), JsError> {
        self.evaluate(source, name).map(drop)
    }

    fn evaluate(&mut self, source: &str, name: &str) -> Result<JsValue, JsError> {
        if source.len() > self.limits.max_script_bytes {
            return Err(JsError::ScriptTooLarge {
                actual: source.len(),
                max: self.limits.max_script_bytes,
            });
        }
        let source = Source::from_bytes(source);
        let result = if name.is_empty() {
            self.context.eval(source)
        } else {
            self.context.eval(source.with_path(Path::new(name)))
        };
        self.run_jobs();
        result.map_err(|error| map_engine_error(&error))
    }

    /// Let scripts import the modules that `host` finds. Without a host, every
    /// import fails.
    pub fn set_module_host(&mut self, host: Rc<dyn ModuleHost>) {
        self.modules.set_host(host);
    }

    /// Load all modules that the given one imports. `url` is its address, or the
    /// one of the page that has it.
    pub fn load_inline_module(&mut self, source: &str, url: &str) -> Result<JsModule, JsError> {
        let module = self.modules.parse(source, url, &mut self.context);
        self.load_imports(module)
    }

    /// Load a module and all modules that it imports.
    pub fn load_module(&mut self, url: &str) -> Result<JsModule, JsError> {
        let module = self.modules.get(url, false, &mut self.context);
        self.load_imports(module)
    }

    /// Run a module and queued promise microtasks. A module that ran before does
    /// not run again. An error after the module had to wait is an uncaught one.
    pub fn run_module(&mut self, module: &JsModule) -> Result<(), JsError> {
        let result = module.0.evaluate(&mut self.context);
        let result = result.and_then(|promise| self.settle(&promise));
        self.run_jobs();
        result.map_err(|error| map_engine_error(&error))
    }

    fn load_imports(&mut self, module: JsResult<Module>) -> Result<JsModule, JsError> {
        let result = module.and_then(|module| {
            let promise = module.load(&mut self.context);
            self.settle(&promise)?;
            module.link(&mut self.context)?;
            Ok(JsModule(module))
        });
        self.run_jobs();
        result.map_err(|error| map_engine_error(&error))
    }

    /// Run jobs. The caller gets the error of the promise, so that it is not an
    /// uncaught one.
    fn settle(&mut self, promise: &JsPromise) -> JsResult<()> {
        self.drain_jobs();
        let PromiseState::Rejected(reason) = promise.state() else {
            return Ok(());
        };
        let ignore = NativeFunction::from_fn_ptr(|_, _, _| Ok(JsValue::undefined()));
        let ignore = ignore.to_js_function(self.context.realm());
        promise.catch(ignore, &mut self.context)?;
        Err(boa_engine::JsError::from_opaque(reason))
    }

    /// Call a retained JavaScript function with `undefined` as `this`, and run
    /// queued promise microtasks.
    pub fn call_function(
        &mut self,
        id: FunctionId,
        args: &[HostValue],
    ) -> Result<HostValue, JsError> {
        let function = host_state(&self.context)?
            .functions
            .borrow()
            .list
            .get(id.0 as usize)
            .cloned()
            .ok_or(JsError::InvalidFunctionHandle)?;
        let args: Vec<JsValue> = args
            .iter()
            .map(|arg| host_value_to_js(arg, &mut self.context))
            .collect::<Result<_, _>>()?;
        let result = function.call(&JsValue::undefined(), &args, &mut self.context);
        self.run_jobs();
        value_to_host(
            &result.map_err(|error| map_engine_error(&error))?,
            &mut self.context,
        )
    }

    /// Run queued promise jobs/microtasks.
    pub fn run_jobs(&mut self) {
        self.drain_jobs();
        self.uncaught.collect_rejected();
    }

    fn drain_jobs(&mut self) {
        if let Err(error) = self.context.run_jobs() {
            self.uncaught.push(describe(&error));
        }
    }

    /// Remove and return the errors of promises that no script handled.
    pub fn take_uncaught_errors(&mut self) -> Vec<String> {
        self.uncaught.take()
    }
}

fn host_state(context: &Context) -> Result<&HostState, JsError> {
    context
        .get_data::<HostState>()
        .ok_or_else(|| JsError::host("the runtime has no host state"))
}

fn native_function(
    name: &str,
    arity: usize,
    callback: HostFn,
    context: &mut Context,
) -> Result<JsFunction, JsError> {
    let mut callbacks = host_state(context)?.callbacks.borrow_mut();
    let index = callbacks.len();
    callbacks.push(callback);
    drop(callbacks);
    let native = NativeFunction::from_copy_closure(move |_this, args, context| {
        let mut call = || {
            let callback = host_state(context)?.callbacks.borrow().get(index).cloned();
            let callback = callback.ok_or(JsError::InvalidFunctionHandle)?;
            let args: Vec<HostValue> = args
                .iter()
                .map(|arg| value_to_host(arg, context))
                .collect::<Result<_, _>>()?;
            host_value_to_js(&callback(&args)?, context)
        };
        call().map_err(|error: JsError| {
            let message = match error {
                JsError::Host { message } | JsError::Runtime { message } => message,
                error => error.to_string(),
            };
            JsNativeError::error().with_message(message).into()
        })
    });
    Ok(FunctionObjectBuilder::new(context.realm(), native)
        .name(JsString::from(name))
        .length(arity)
        .build())
}

fn retain_function(function: &JsObject, context: &Context) -> Result<FunctionId, JsError> {
    let state = host_state(context)?;
    let mut functions = state.functions.borrow_mut();
    if let Some(&id) = functions.ids.get(function) {
        return Ok(id);
    }
    if functions.list.len() >= state.max_functions {
        return Err(JsError::TooManyFunctionHandles);
    }
    let id = u32::try_from(functions.list.len()).map_err(|_| JsError::TooManyFunctionHandles)?;
    functions.list.push(function.clone());
    functions.ids.insert(function.clone(), FunctionId(id));
    Ok(FunctionId(id))
}

fn value_to_host(value: &JsValue, context: &mut Context) -> Result<HostValue, JsError> {
    Ok(match value.variant() {
        JsVariant::Undefined => HostValue::Undefined,
        JsVariant::Null => HostValue::Null,
        JsVariant::Boolean(value) => HostValue::Bool(value),
        JsVariant::Integer32(value) => HostValue::Number(f64::from(value)),
        JsVariant::Float64(value) => HostValue::Number(value),
        JsVariant::String(value) => HostValue::String(value.to_std_string_lossy()),
        JsVariant::Object(object) if object.is_callable() => {
            HostValue::Function(retain_function(&object, context)?)
        }
        JsVariant::BigInt(_) | JsVariant::Symbol(_) | JsVariant::Object(_) => {
            let text = value.to_string(context);
            HostValue::String(text.map_or_else(
                |_| value.type_of().to_owned(),
                |text| text.to_std_string_lossy(),
            ))
        }
    })
}

fn host_value_to_js(value: &HostValue, context: &mut Context) -> Result<JsValue, JsError> {
    Ok(match value {
        HostValue::Undefined => JsValue::undefined(),
        HostValue::Null => JsValue::null(),
        HostValue::Bool(value) => JsValue::from(*value),
        HostValue::Number(value) => JsValue::from(*value),
        HostValue::String(value) => JsValue::from(JsString::from(value.as_str())),
        HostValue::Function(id) => {
            let functions = host_state(context)?.functions.borrow();
            let function = functions.list.get(id.0 as usize).cloned();
            JsValue::from(function.ok_or(JsError::InvalidFunctionHandle)?)
        }
        HostValue::List(values) => {
            let values = values
                .iter()
                .map(|value| host_value_to_js(value, context))
                .collect::<Result<Vec<_>, _>>()?;
            JsValue::from(JsArray::from_iter(values, context))
        }
    })
}

/// The message of an error and the innermost calls.
pub(crate) fn describe(error: &boa_engine::JsError) -> String {
    let text = error.to_string();
    let lines: Vec<&str> = text.lines().take(MAX_ERROR_LINES).map(str::trim).collect();
    lines.join(" ")
}

fn map_engine_error(error: &boa_engine::JsError) -> JsError {
    let message = describe(error);
    let is_syntax_error = error
        .as_native()
        .is_some_and(|error| matches!(error.kind(), JsNativeErrorKind::Syntax));
    if error.as_engine().is_some() {
        JsError::LimitExceeded { message }
    } else if is_syntax_error {
        JsError::Syntax { message }
    } else {
        JsError::Runtime { message }
    }
}
