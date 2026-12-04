//! How Rust values and functions meet the script's stack: the traits that let externals,
//! overrides and calls take and give plain Rust types.

use crate::DataType;
use crate::Symbol;
use crate::vm::Error;
use crate::vm::InstanceId;
use crate::vm::Result;
use crate::vm::StackValue;
use crate::vm::Vm;

/// A script function, as externals take and give them: the index of a function symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Function(pub u32);

/// A value an external takes, or a call gives back, from the stack.
pub trait FromStack: Sized {
    /// Whether a parameter or return value of this type can be read as `Self`.
    fn accepts(data_type: DataType) -> bool;

    /// Reads the value. `None` is an empty stack, which reads as 0 for numbers, as in ZenKit.
    fn from_stack(vm: &Vm, value: Option<StackValue>) -> Result<Self>;
}

/// A value an external returns, or a call passes, onto the stack.
pub trait IntoStack {
    fn fits(data_type: DataType) -> bool;

    fn into_stack(self) -> StackValue;
}

impl FromStack for i32 {
    fn accepts(data_type: DataType) -> bool {
        matches!(data_type, DataType::Int | DataType::Function)
    }

    fn from_stack(vm: &Vm, value: Option<StackValue>) -> Result<Self> {
        vm.int_value(value)
    }
}

impl FromStack for bool {
    fn accepts(data_type: DataType) -> bool {
        data_type == DataType::Int
    }

    fn from_stack(vm: &Vm, value: Option<StackValue>) -> Result<Self> {
        Ok(vm.int_value(value)? != 0)
    }
}

impl FromStack for f32 {
    fn accepts(data_type: DataType) -> bool {
        data_type == DataType::Float
    }

    fn from_stack(vm: &Vm, value: Option<StackValue>) -> Result<Self> {
        vm.float_value(value)
    }
}

impl FromStack for String {
    fn accepts(data_type: DataType) -> bool {
        data_type == DataType::String
    }

    fn from_stack(vm: &Vm, value: Option<StackValue>) -> Result<Self> {
        vm.string_value(value)
    }
}

/// An instance, which may be null.
impl FromStack for Option<InstanceId> {
    fn accepts(data_type: DataType) -> bool {
        data_type == DataType::Instance
    }

    fn from_stack(vm: &Vm, value: Option<StackValue>) -> Result<Self> {
        vm.instance_value(value)
    }
}

/// An instance that must not be null.
impl FromStack for InstanceId {
    fn accepts(data_type: DataType) -> bool {
        data_type == DataType::Instance
    }

    fn from_stack(vm: &Vm, value: Option<StackValue>) -> Result<Self> {
        vm.instance_value(value)?.ok_or(Error::NullInstance("an external"))
    }
}

/// A function, followed through variables that hold one; `None` when it leads to no function.
impl FromStack for Option<Function> {
    fn accepts(data_type: DataType) -> bool {
        matches!(data_type, DataType::Int | DataType::Function)
    }

    fn from_stack(vm: &Vm, value: Option<StackValue>) -> Result<Self> {
        Ok(vm.resolve_function(vm.int_value(value)?).map(Function))
    }
}

impl FromStack for StackValue {
    fn accepts(_: DataType) -> bool {
        true
    }

    fn from_stack(_: &Vm, value: Option<StackValue>) -> Result<Self> {
        value.ok_or(Error::StackUnderflow)
    }
}

impl IntoStack for i32 {
    fn fits(data_type: DataType) -> bool {
        matches!(data_type, DataType::Int | DataType::Function)
    }

    fn into_stack(self) -> StackValue {
        StackValue::Int(self)
    }
}

impl IntoStack for bool {
    fn fits(data_type: DataType) -> bool {
        data_type == DataType::Int
    }

    fn into_stack(self) -> StackValue {
        StackValue::Int(self.into())
    }
}

impl IntoStack for f32 {
    fn fits(data_type: DataType) -> bool {
        data_type == DataType::Float
    }

    fn into_stack(self) -> StackValue {
        StackValue::Float(self)
    }
}

impl IntoStack for String {
    fn fits(data_type: DataType) -> bool {
        data_type == DataType::String
    }

    fn into_stack(self) -> StackValue {
        StackValue::String(self)
    }
}

impl IntoStack for &str {
    fn fits(data_type: DataType) -> bool {
        data_type == DataType::String
    }

    fn into_stack(self) -> StackValue {
        StackValue::String(self.to_owned())
    }
}

impl IntoStack for Option<InstanceId> {
    fn fits(data_type: DataType) -> bool {
        data_type == DataType::Instance
    }

    fn into_stack(self) -> StackValue {
        StackValue::Instance(self)
    }
}

impl IntoStack for InstanceId {
    fn fits(data_type: DataType) -> bool {
        data_type == DataType::Instance
    }

    fn into_stack(self) -> StackValue {
        StackValue::Instance(Some(self))
    }
}

impl IntoStack for Function {
    fn fits(data_type: DataType) -> bool {
        matches!(data_type, DataType::Int | DataType::Function)
    }

    fn into_stack(self) -> StackValue {
        StackValue::Int(self.0 as i32)
    }
}

/// What an external or override returns: nothing, a value, or a `Result` of either.
pub trait ExternalReturn {
    /// Whether it fits a function returning `returns`, `None` meaning no return value.
    fn fits(returns: Option<DataType>) -> bool;

    fn push(self, vm: &mut Vm) -> Result<()>;
}

impl ExternalReturn for () {
    fn fits(returns: Option<DataType>) -> bool {
        returns.is_none()
    }

    fn push(self, _: &mut Vm) -> Result<()> {
        Ok(())
    }
}

impl<T: IntoStack> ExternalReturn for T {
    fn fits(returns: Option<DataType>) -> bool {
        returns.is_some_and(T::fits)
    }

    fn push(self, vm: &mut Vm) -> Result<()> {
        vm.push(self.into_stack())
    }
}

impl<T: ExternalReturn> ExternalReturn for Result<T> {
    fn fits(returns: Option<DataType>) -> bool {
        T::fits(returns)
    }

    fn push(self, vm: &mut Vm) -> Result<()> {
        self?.push(vm)
    }
}

/// What a [`Vm::call`] gives back: nothing, which drops a return value, or a value.
pub trait CallReturn: Sized {
    fn fits(returns: Option<DataType>) -> bool;

    fn take(vm: &mut Vm, returns: bool) -> Result<Self>;
}

impl CallReturn for () {
    fn fits(_: Option<DataType>) -> bool {
        true
    }

    fn take(vm: &mut Vm, returns: bool) -> Result<Self> {
        if returns {
            vm.pop();
        }
        Ok(())
    }
}

impl<T: FromStack> CallReturn for T {
    fn fits(returns: Option<DataType>) -> bool {
        returns.is_some_and(T::accepts)
    }

    fn take(vm: &mut Vm, _: bool) -> Result<Self> {
        let value = vm.pop();
        T::from_stack(vm, value)
    }
}

/// The arguments of a [`Vm::call`]: a tuple of values.
pub trait CallArgs {
    /// Checks the arguments against the function's parameters, giving the mismatch if any.
    fn check(params: &[Symbol]) -> Result<(), String>;

    fn push(self, vm: &mut Vm) -> Result<()>;
}

/// A Rust function that stands in for a script function: an external, or an override. It takes
/// the machine and the function's parameters, as types that implement [`FromStack`], and returns
/// an [`ExternalReturn`].
pub trait External<Args>: 'static {
    /// Checks the Rust function against the script's, giving the mismatch if any.
    fn check(params: &[Symbol], returns: Option<DataType>) -> Result<(), String>;

    fn invoke(&self, vm: &mut Vm) -> Result<()>;
}

fn check_count(declared: usize, expected: usize) -> Result<(), String> {
    if declared == expected {
        Ok(())
    } else {
        Err(format!("takes {expected} parameters, not {declared}"))
    }
}

fn check_param(position: usize, symbol: &Symbol, fits: bool) -> Result<(), String> {
    if fits {
        Ok(())
    } else {
        Err(format!("parameter {} ({}) is {}", position + 1, symbol.name, symbol.data_type()))
    }
}

macro_rules! arities {
    ($($count:literal: ($($arg:ident $value:ident),*);)*) => {$(
        impl<$($arg: IntoStack),*> CallArgs for ($($arg,)*) {
            #[allow(unused_variables, unused_mut, unused_assignments)]
            fn check(params: &[Symbol]) -> Result<(), String> {
                check_count($count, params.len())?;
                let mut position = 0;
                $(
                    check_param(position, &params[position], $arg::fits(params[position].data_type()))?;
                    position += 1;
                )*
                Ok(())
            }

            #[allow(unused_variables)]
            fn push(self, vm: &mut Vm) -> Result<()> {
                let ($($value,)*) = self;
                $(vm.push($value.into_stack())?;)*
                Ok(())
            }
        }

        impl<Func, Ret, $($arg),*> External<($($arg,)*)> for Func
        where
            Func: Fn(&mut Vm, $($arg),*) -> Ret + 'static,
            Ret: ExternalReturn,
            $($arg: FromStack,)*
        {
            #[allow(unused_variables, unused_mut, unused_assignments)]
            fn check(params: &[Symbol], returns: Option<DataType>) -> Result<(), String> {
                check_count($count, params.len())?;
                let mut position = 0;
                $(
                    check_param(position, &params[position], $arg::accepts(params[position].data_type()))?;
                    position += 1;
                )*
                if Ret::fits(returns) {
                    Ok(())
                } else {
                    match returns {
                        Some(returns) => Err(format!("returns {returns}")),
                        None => Err("returns nothing".into()),
                    }
                }
            }

            #[allow(unused_mut, unused_variables)]
            fn invoke(&self, vm: &mut Vm) -> Result<()> {
                let mut values = vm.pop_arguments($count).into_iter();
                $(let $value = $arg::from_stack(vm, values.next().flatten())?;)*
                ExternalReturn::push((self)(vm, $($value),*), vm)
            }
        }
    )*};
}

arities! {
    0: ();
    1: (A a);
    2: (A a, B b);
    3: (A a, B b, C c);
    4: (A a, B b, C c, D d);
    5: (A a, B b, C c, D d, E e);
    6: (A a, B b, C c, D d, E e, F f);
    7: (A a, B b, C c, D d, E e, F f, G g);
    8: (A a, B b, C c, D d, E e, F f, G g, H h);
    9: (A a, B b, C c, D d, E e, F f, G g, H h, I i);
    10: (A a, B b, C c, D d, E e, F f, G g, H h, I i, J j);
    11: (A a, B b, C c, D d, E e, F f, G g, H h, I i, J j, K k);
    12: (A a, B b, C c, D d, E e, F f, G g, H h, I i, J j, K k, L l);
}
