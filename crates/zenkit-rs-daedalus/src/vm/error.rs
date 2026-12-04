use std::fmt;

use crate::DataType;
use crate::vm::InstanceId;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What went wrong while running a script, or while setting the machine up.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("no symbol named {0:?}")]
    NotFound(String),

    #[error("no symbol {0}")]
    NoSymbol(u32),

    #[error("no function starts at address {0:#x}")]
    NoFunctionAt(u32),

    /// A symbol was used as something it is not, like calling a variable.
    #[error("{name} is not {expected}")]
    WrongKind { name: String, expected: &'static str },

    /// A value of one type was read or written as another.
    #[error("{name} holds {found} values, not {expected}")]
    TypeMismatch { name: String, expected: DataType, found: DataType },

    /// The stack held another kind of value than the instruction needed.
    #[error("expected {expected} on the stack, found {found}")]
    StackMismatch { expected: &'static str, found: &'static str },

    #[error("the stack is empty")]
    StackUnderflow,

    #[error("the stack holds more than {0} values")]
    StackOverflow(usize),

    #[error("calls are nested more than {0} deep")]
    CallDepth(usize),

    #[error("division by zero")]
    DivisionByZero,

    #[error("cannot assign to the constant {0}")]
    Constant(String),

    #[error("index {index} is past the {count} elements of {name}")]
    OutOfBounds { name: String, index: u32, count: u32 },

    #[error("member {0} accessed without an instance")]
    NoInstance(String),

    #[error("member {member} accessed on an instance of {class}")]
    WrongClass { member: String, class: String },

    /// An instance was needed, but the value was null.
    #[error("null instance where {0} needs one")]
    NullInstance(&'static str),

    #[error("instance {0:?} was removed")]
    Removed(InstanceId),

    #[error("{name} has no class")]
    NoClass { name: String },

    #[error("no external registered for {0}")]
    MissingExternal(String),

    /// A host function or a call does not match the function the script declares.
    #[error("{name} {reason}")]
    Signature { name: String, reason: String },

    #[error("cannot jump to {0:#x}, past the end of the code")]
    BadAddress(u32),

    #[error("{0} is not supported")]
    Unsupported(&'static str),

    /// The bytecode could not be decoded.
    #[error(transparent)]
    Script(#[from] zenkit_rs_core::Error),

    /// An error an external or override returned.
    #[error(transparent)]
    External(Box<dyn std::error::Error + Send + Sync>),

    /// Where in the script the inner error happened: the innermost function first.
    #[error("in {}", Trace(trace))]
    At {
        trace: Vec<(String, u32)>,
        #[source]
        source: Box<Error>,
    },
}

impl Error {
    /// Wraps an error from an external, to return it from one.
    pub fn external(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::External(error.into())
    }

    /// The error under [`At`](Self::At), to match on what actually went wrong.
    pub fn root(&self) -> &Error {
        match self {
            Self::At { source, .. } => source.root(),
            other => other,
        }
    }
}

struct Trace<'a>(&'a [(String, u32)]);

impl fmt::Display for Trace<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (function, address)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(", called from ")?;
            }
            write!(f, "{function} at {address:#x}")?;
        }
        Ok(())
    }
}
