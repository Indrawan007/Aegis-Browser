use std::rc::Rc;

use crate::JsError;

/// An opaque handle to a JavaScript function retained by the runtime.
///
/// It can be invoked later through
/// [`JsRuntime::call_function`](crate::JsRuntime::call_function).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FunctionId(pub u32);

/// Values crossing the boundary between Rust host code and JavaScript.
#[derive(Clone, Debug, PartialEq)]
pub enum HostValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    /// Also stands for JavaScript objects, which arrive as their string form.
    String(String),
    Function(FunctionId),
    /// Passed to JavaScript as a new array.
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

    /// Interpret the value as a retained function handle.
    #[must_use]
    pub fn as_function(&self) -> Option<FunctionId> {
        match self {
            Self::Function(id) => Some(*id),
            _ => None,
        }
    }
}

impl From<bool> for HostValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<f64> for HostValue {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<&str> for HostValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for HostValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

/// `None` becomes `null`.
impl<T: Into<HostValue>> From<Option<T>> for HostValue {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

/// A Rust callback callable from JavaScript.
pub type HostFn = Rc<dyn Fn(&[HostValue]) -> Result<HostValue, JsError>>;
