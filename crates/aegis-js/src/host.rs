use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::JsError;
use crate::runtime::HostCall;

/// An opaque handle to a JavaScript function retained by the runtime.
///
/// Host objects (for example event listeners or timers) can store a
/// [`HostValue::Function`] and invoke it later through
/// [`JsRuntime::call_function`](crate::JsRuntime::call_function).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FunctionId(pub u32);

/// A host object identity exposed to JavaScript.
///
/// The runtime maps each `(type_name, key)` pair to a single stable JavaScript
/// object, so `document.body === document.body` holds while the runtime is
/// alive. `aegis-js` itself assigns no meaning to either string; host layers
/// such as `aegis-webapi` define the types and keys.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HostObjectRef {
    pub type_name: String,
    pub key: String,
}

impl HostObjectRef {
    #[must_use]
    pub fn new(type_name: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            type_name: type_name.into(),
            key: key.into(),
        }
    }

    pub(crate) fn encoded(&self) -> String {
        format!("{}\u{1f}{}", self.type_name, self.key)
    }
}

/// Values crossing the boundary between Rust host code and JavaScript.
#[derive(Clone, Debug, PartialEq)]
pub enum HostValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Function(FunctionId),
    Object(HostObjectRef),
    /// Passed to JavaScript as a new array. Arrays from JavaScript arrive as
    /// strings instead.
    List(Vec<HostValue>),
}

impl HostValue {
    /// Interpret the value as a string when it is a primitive string.
    #[must_use]
    pub fn as_string(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    /// Interpret the value as a number when it is a primitive number.
    #[must_use]
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    /// Interpret the value as a boolean when it is a primitive boolean.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// Interpret the value as a host object reference.
    #[must_use]
    pub fn as_object(&self) -> Option<&HostObjectRef> {
        match self {
            Self::Object(reference) => Some(reference),
            _ => None,
        }
    }

    /// Interpret the value as a retained function handle.
    #[must_use]
    pub fn as_function(&self) -> Option<FunctionId> {
        match self {
            Self::Function(id) => Some(*id),
            _ => None,
        }
    }

    /// Whether the value is `undefined` or `null`.
    #[must_use]
    pub fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }
}

/// A Rust callback callable from JavaScript.
pub type HostFn = Rc<dyn Fn(&mut HostCall<'_>, &[HostValue]) -> Result<HostValue, JsError>>;
/// Getter for a host object property.
pub type HostGetter = Rc<dyn Fn(&HostObjectRef) -> Result<HostValue, JsError>>;
/// Setter for a host object property.
pub type HostSetter = Rc<dyn Fn(&HostObjectRef, &HostValue) -> Result<(), JsError>>;

/// Property definition on a host object type.
#[derive(Clone)]
pub struct HostProperty {
    pub get: Option<HostGetter>,
    pub set: Option<HostSetter>,
}

impl HostProperty {
    #[must_use]
    pub fn new(get: Option<HostGetter>, set: Option<HostSetter>) -> Self {
        Self { get, set }
    }

    /// Read-only property.
    #[must_use]
    pub fn getter(get: HostGetter) -> Self {
        Self {
            get: Some(get),
            set: None,
        }
    }

    /// Writable property.
    #[must_use]
    pub fn accessor(get: HostGetter, set: HostSetter) -> Self {
        Self {
            get: Some(get),
            set: Some(set),
        }
    }
}

pub(crate) type HostMethodHandler =
    dyn Fn(&HostObjectRef, &mut HostCall<'_>, &[HostValue]) -> Result<HostValue, JsError>;

/// Method definition on a host object type.
#[derive(Clone)]
pub struct HostMethod {
    pub(crate) name: String,
    pub(crate) length: usize,
    pub(crate) handler: Rc<HostMethodHandler>,
}

impl HostMethod {
    #[must_use]
    pub fn new(name: impl Into<String>, length: usize, handler: Rc<HostMethodHandler>) -> Self {
        Self {
            name: name.into(),
            length,
            handler,
        }
    }
}

/// Description of one kind of host object exposed to JavaScript.
#[derive(Clone)]
pub struct HostObjectType {
    pub name: String,
    pub properties: Vec<(String, HostProperty)>,
    pub methods: Vec<HostMethod>,
}

impl HostObjectType {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            properties: Vec::new(),
            methods: Vec::new(),
        }
    }

    #[must_use]
    pub fn property(mut self, name: impl Into<String>, property: HostProperty) -> Self {
        self.properties.push((name.into(), property));
        self
    }

    #[must_use]
    pub fn method(mut self, method: HostMethod) -> Self {
        self.methods.push(method);
        self
    }
}

pub(crate) type NativeHostFn =
    Rc<dyn Fn(&mut HostCall<'_>, &[HostValue]) -> Result<HostValue, JsError>>;

pub(crate) struct CallbackEntry {
    pub(crate) runtime_id: u64,
    pub(crate) callback: NativeHostFn,
}

struct RuntimeState {
    next_function_id: u32,
    max_function_handles: u32,
}

thread_local! {
    static NEXT_RUNTIME_ID: Cell<u64> = const { Cell::new(1) };
    static NEXT_CALLBACK_TOKEN: Cell<u64> = const { Cell::new(1) };
    static CALLBACKS: RefCell<HashMap<u64, CallbackEntry>> = RefCell::new(HashMap::new());
    static HOST_TYPES: RefCell<HashMap<u64, HashMap<String, Rc<HostObjectType>>>> =
        RefCell::new(HashMap::new());
    static RUNTIME_STATE: RefCell<HashMap<u64, RuntimeState>> = RefCell::new(HashMap::new());
}

pub(crate) fn next_runtime_id() -> u64 {
    NEXT_RUNTIME_ID.with(|next| {
        let current = next.get();
        next.set(current.wrapping_add(1).max(1));
        current
    })
}

pub(crate) fn register_runtime(runtime_id: u64, max_function_handles: u32) {
    HOST_TYPES.with(|types| {
        types.borrow_mut().insert(runtime_id, HashMap::new());
    });
    RUNTIME_STATE.with(|state| {
        state.borrow_mut().insert(
            runtime_id,
            RuntimeState {
                next_function_id: 0,
                max_function_handles,
            },
        );
    });
}

pub(crate) fn unregister_runtime(runtime_id: u64) {
    CALLBACKS.with(|callbacks| {
        callbacks
            .borrow_mut()
            .retain(|_, entry| entry.runtime_id != runtime_id);
    });
    HOST_TYPES.with(|types| {
        types.borrow_mut().remove(&runtime_id);
    });
    RUNTIME_STATE.with(|state| {
        state.borrow_mut().remove(&runtime_id);
    });
}

pub(crate) fn register_host_type(runtime_id: u64, spec: Rc<HostObjectType>) -> Result<(), JsError> {
    if spec.name.is_empty() {
        return Err(JsError::InvalidHostBinding {
            message: "host object type name must not be empty".into(),
        });
    }
    HOST_TYPES.with(|types| {
        let mut types = types.borrow_mut();
        let Some(entry) = types.get_mut(&runtime_id) else {
            return Err(JsError::InvalidHostBinding {
                message: "runtime is not registered".into(),
            });
        };
        if entry.contains_key(&spec.name) {
            return Err(JsError::InvalidHostBinding {
                message: format!("host object type `{}` is already registered", spec.name),
            });
        }
        entry.insert(spec.name.clone(), spec);
        Ok(())
    })
}

pub(crate) fn get_host_type(runtime_id: u64, name: &str) -> Option<Rc<HostObjectType>> {
    HOST_TYPES.with(|types| {
        types
            .borrow()
            .get(&runtime_id)
            .and_then(|entry| entry.get(name))
            .cloned()
    })
}

pub(crate) fn register_callback(runtime_id: u64, callback: NativeHostFn) -> u64 {
    let token = NEXT_CALLBACK_TOKEN.with(|next| {
        let current = next.get();
        next.set(current.wrapping_add(1).max(1));
        current
    });
    CALLBACKS.with(|callbacks| {
        callbacks.borrow_mut().insert(
            token,
            CallbackEntry {
                runtime_id,
                callback,
            },
        );
    });
    token
}

pub(crate) fn get_callback(token: u64, runtime_id: u64) -> Option<NativeHostFn> {
    CALLBACKS.with(|callbacks| {
        callbacks
            .borrow()
            .get(&token)
            .filter(|entry| entry.runtime_id == runtime_id)
            .map(|entry| entry.callback.clone())
    })
}

pub(crate) fn allocate_function_id(runtime_id: u64) -> Result<FunctionId, JsError> {
    RUNTIME_STATE.with(|state| {
        let mut state = state.borrow_mut();
        let Some(runtime) = state.get_mut(&runtime_id) else {
            return Err(JsError::InvalidFunctionHandle);
        };
        if runtime.next_function_id >= runtime.max_function_handles {
            return Err(JsError::TooManyFunctionHandles);
        }
        let id = FunctionId(runtime.next_function_id);
        runtime.next_function_id = runtime.next_function_id.saturating_add(1);
        Ok(id)
    })
}

fn map_boa_error(error: boa_engine::JsError) -> JsError {
    let message = error.to_string();
    if let Some(native) = error.as_native() {
        match native.kind {
            boa_engine::JsNativeErrorKind::Syntax => JsError::Syntax { message },
            boa_engine::JsNativeErrorKind::RuntimeLimit => JsError::LimitExceeded { message },
            _ => JsError::Runtime { message },
        }
    } else if message.contains("RuntimeLimitError") {
        JsError::LimitExceeded { message }
    } else if message.contains("SyntaxError") {
        JsError::Syntax { message }
    } else {
        JsError::Runtime { message }
    }
}

pub(crate) fn host_error_to_js(error: JsError) -> boa_engine::JsError {
    match error {
        JsError::Runtime { message }
        | JsError::Syntax { message }
        | JsError::LimitExceeded { message }
        | JsError::Host { message }
        | JsError::InvalidHostBinding { message } => boa_engine::JsNativeError::error()
            .with_message(message)
            .into(),
        JsError::ScriptTooLarge { actual, max } => boa_engine::JsNativeError::error()
            .with_message(format!(
                "script exceeds maximum size: {actual} > {max} bytes"
            ))
            .into(),
        JsError::InvalidFunctionHandle => boa_engine::JsNativeError::typ()
            .with_message("invalid function handle")
            .into(),
        JsError::TooManyFunctionHandles => boa_engine::JsNativeError::error()
            .with_message("too many retained JavaScript function handles")
            .into(),
    }
}

pub(crate) fn map_engine_error(error: boa_engine::JsError) -> JsError {
    map_boa_error(error)
}
