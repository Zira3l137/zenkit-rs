//! A virtual machine that runs compiled scripts: it fills instances in, calls script functions
//! and hands the calls the scripts make to the engine (externals) to Rust functions.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use zenkit_rs_daedalus::Script;
//! use zenkit_rs_daedalus::vm::InstanceId;
//! use zenkit_rs_daedalus::vm::Vm;
//!
//! let script = Script::from_bytes(&std::fs::read("GOTHIC.DAT")?)?;
//! let mut vm = Vm::new(script);
//! vm.register_external("HLP_RANDOM", |_: &mut Vm, max: i32| max / 2)?;
//! vm.register_external("PRINT", |_: &mut Vm, text: String| println!("{text}"))?;
//! vm.set_default_external(|vm, symbol| {
//!     eprintln!("{} is not implemented", vm.script().symbols[symbol as usize].name);
//!     Ok(())
//! });
//!
//! let hero = vm.init_instance("PC_HERO")?;
//! let name = vm.member("C_NPC.NAME")?;
//! println!("the hero is {}", vm.instance(hero).unwrap().string(name, 0)?);
//! let xp: i32 = vm.call("B_GETLEARNCOSTTALENT", (hero, 1, 1))?;
//! # let _: InstanceId = hero;
//! # Ok(()) }
//! ```
//!
//! Unlike ZenKit's, this machine keeps instances itself: their values are not bound to fields of
//! the host's objects. The host reads and changes them through [`Member`] handles. Strings pushed
//! by externals live on the stack, rather than in a made-up symbol.

mod error;
mod external;
mod instance;

use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;
use std::rc::Rc;

pub use error::Error;
pub use error::Result;
pub use external::CallArgs;
pub use external::CallReturn;
pub use external::External;
pub use external::ExternalReturn;
pub use external::FromStack;
pub use external::Function;
pub use external::IntoStack;
pub use instance::Field;
pub use instance::Instance;
pub use instance::InstanceId;
pub use instance::Member;
use tracing::debug;
use tracing::warn;

use crate::DataType;
use crate::Instruction;
use crate::Script;
use crate::Symbol;
use crate::SymbolKind;

/// How many values the stack holds at most, as in ZenKit.
pub const STACK_SIZE: usize = 2048;

/// How deep calls may nest before the machine gives up, which only runaway recursion reaches.
pub const MAX_CALL_DEPTH: usize = 4096;

/// One value on the stack.
#[derive(Debug, Clone, PartialEq)]
pub enum StackValue {
    /// An int, or a float pushed as its bits, which is how the compiler pushes float constants.
    Int(i32),
    Float(f32),
    String(String),
    Instance(Option<InstanceId>),
    /// An element of a variable, or of a member of the instance that was current when it was
    /// pushed. Instructions read or write it when they pop it.
    Reference {
        symbol: u32,
        index: u8,
        context: Option<InstanceId>,
    },
}

impl StackValue {
    fn kind(&self) -> &'static str {
        match self {
            Self::Int(_) => "an int",
            Self::Float(_) => "a float",
            Self::String(_) => "a string",
            Self::Instance(_) => "an instance",
            Self::Reference { .. } => "a reference",
        }
    }
}

/// How strictly the machine holds scripts to rules the engine itself does not always enforce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Options {
    /// Reading a member without a current instance gives 0 or an empty string, and writing one
    /// does nothing, instead of failing.
    pub allow_null_instance_access: bool,
    /// Refuses the script's assignments to constants, as ZenKit does by default. The engine lets
    /// them through, and Ikarus, which many mods are built on, keeps its state in constants.
    pub protect_constants: bool,
}

/// What the machine does after an instruction failed, as an [error handler](Vm::set_error_handler)
/// decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorStrategy {
    /// Go on with the next instruction.
    Continue,
    /// Return from the function the error happened in.
    Return,
    /// Stop and return the error from the call that started the script.
    Fail,
}

/// Something that names a symbol: its index, or its name in any case.
pub trait Lookup {
    fn resolve(&self, vm: &Vm) -> Result<u32>;
}

impl Lookup for u32 {
    fn resolve(&self, vm: &Vm) -> Result<u32> {
        vm.symbol(*self).map(|_| *self).ok_or(Error::NoSymbol(*self))
    }
}

impl Lookup for &str {
    fn resolve(&self, vm: &Vm) -> Result<u32> {
        vm.index_of(self).ok_or_else(|| Error::NotFound((*self).to_owned()))
    }
}

impl Lookup for String {
    fn resolve(&self, vm: &Vm) -> Result<u32> {
        self.as_str().resolve(vm)
    }
}

type HostFunction = Rc<dyn Fn(&mut Vm) -> Result<()>>;
type DefaultExternal = Rc<dyn Fn(&mut Vm, u32) -> Result<()>>;
type ErrorHandler = Rc<dyn Fn(&mut Vm, &Error, Instruction) -> ErrorStrategy>;

struct Frame {
    function: u32,
    return_pc: u32,
    /// Where the stack started below the function's arguments.
    base: usize,
    context: Option<InstanceId>,
    /// The parameters and locals of a recursive call's caller, put back when it returns.
    saved: Vec<(u32, SymbolKind, Option<InstanceId>)>,
}

/// Where a reference points.
enum Place {
    Global(u32, usize),
    Field(InstanceId, usize),
    /// A member without an instance, when [`Options::allow_null_instance_access`] lets that pass.
    Nowhere,
}

/// Runs a [`Script`].
pub struct Vm {
    script: Script,
    names: HashMap<String, u32>,
    addresses: HashMap<u32, u32>,
    members: HashMap<u32, Member>,
    /// Every class's fields with their initial values.
    templates: HashMap<u32, Vec<Field>>,
    /// The instance every instance symbol and variable refers to.
    refs: Vec<Option<InstanceId>>,
    instances: Vec<Option<Instance>>,
    stack: Vec<StackValue>,
    calls: Vec<Frame>,
    current: Option<InstanceId>,
    pc: u32,
    externals: HashMap<u32, HostFunction>,
    overrides: HashMap<u32, (u32, HostFunction)>,
    default_external: Option<DefaultExternal>,
    error_handler: Option<ErrorHandler>,
    recursive: HashSet<u32>,
    self_symbol: Option<u32>,
    pub options: Options,
}

impl fmt::Debug for Vm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vm")
            .field("symbols", &self.script.symbols.len())
            .field("instances", &self.instances.iter().flatten().count())
            .field("stack", &self.stack)
            .field("calls", &self.calls.len())
            .field("current", &self.current)
            .field("pc", &self.pc)
            .field("externals", &self.externals.len())
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl Vm {
    pub fn new(script: Script) -> Self {
        let mut names = HashMap::with_capacity(script.symbols.len());
        let mut addresses = HashMap::new();
        let mut members = HashMap::new();
        let mut templates: HashMap<u32, Vec<Field>> = HashMap::new();

        for (symbol, index) in script.symbols.iter().zip(0u32..) {
            names.entry(symbol.name.to_ascii_uppercase()).or_insert(index);
            if symbol.has_code() {
                let address = symbol.kind.address().expect("code has an address");
                addresses.entry(address).or_insert(index);
            }
            if let (SymbolKind::Member { data_type, count, .. }, Some(class)) =
                (&symbol.kind, symbol.parent)
            {
                let fields = templates.entry(class).or_default();
                members.insert(
                    index,
                    Member {
                        symbol: index,
                        class,
                        slot: fields.len() as u32,
                        count: *count,
                        data_type: *data_type,
                    },
                );
                fields.extend((0..*count).map(|_| Field::default_for(*data_type)));
            }
        }

        let self_symbol = names.get("SELF").copied();
        Self {
            refs: vec![None; script.symbols.len()],
            script,
            names,
            addresses,
            members,
            templates,
            instances: Vec::new(),
            stack: Vec::new(),
            calls: Vec::new(),
            current: None,
            pc: 0,
            externals: HashMap::new(),
            overrides: HashMap::new(),
            default_external: None,
            error_handler: None,
            recursive: HashSet::new(),
            self_symbol,
            options: Options::default(),
        }
    }

    /// The script, with the values its variables hold now.
    pub fn script(&self) -> &Script {
        &self.script
    }

    pub fn into_script(self) -> Script {
        self.script
    }

    pub fn symbol(&self, index: u32) -> Option<&Symbol> {
        self.script.symbol(index)
    }

    /// The index of the symbol with this name, in any case.
    pub fn index_of(&self, name: &str) -> Option<u32> {
        self.names.get(&name.to_ascii_uppercase()).copied()
    }

    /// The address of the instruction the machine runs next.
    pub fn pc(&self) -> u32 {
        self.pc
    }

    /// The functions being run, innermost first, with the address each one is at.
    pub fn call_stack(&self) -> Vec<(u32, u32)> {
        let mut address = self.pc;
        let mut stack = Vec::with_capacity(self.calls.len());
        for frame in self.calls.iter().rev() {
            stack.push((frame.function, address));
            address = frame.return_pc.saturating_sub(Instruction::Call { address: 0 }.size());
        }
        stack
    }

    // Values of variables and constants.

    pub fn int(&self, symbol: impl Lookup, index: u32) -> Result<i32> {
        let symbol = symbol.resolve(self)?;
        self.read_int(symbol, index, None)
    }

    pub fn float(&self, symbol: impl Lookup, index: u32) -> Result<f32> {
        let symbol = symbol.resolve(self)?;
        self.read_float(symbol, index, None)
    }

    pub fn string(&self, symbol: impl Lookup, index: u32) -> Result<&str> {
        let symbol = symbol.resolve(self)?;
        match self.place(symbol, index, None)? {
            Place::Global(s, i) => match &self.script.symbols[s as usize].kind {
                SymbolKind::String(values) => Ok(&values[i]),
                _ => Err(self.mismatch(s, DataType::String)),
            },
            Place::Nowhere | Place::Field(..) => Ok(""),
        }
    }

    /// Sets a variable, or a constant: the host may change those.
    pub fn set_int(&mut self, symbol: impl Lookup, index: u32, value: i32) -> Result<()> {
        let symbol = symbol.resolve(self)?;
        self.write_int(symbol, index, None, value, false)
    }

    pub fn set_float(&mut self, symbol: impl Lookup, index: u32, value: f32) -> Result<()> {
        let symbol = symbol.resolve(self)?;
        self.write_float(symbol, index, None, value, false)
    }

    pub fn set_string(&mut self, symbol: impl Lookup, index: u32, value: &str) -> Result<()> {
        let symbol = symbol.resolve(self)?;
        self.write_string(symbol, index, None, value.to_owned(), false)
    }

    /// The instance an instance symbol or variable, like `SELF`, refers to.
    pub fn instance_of(&self, symbol: impl Lookup) -> Result<Option<InstanceId>> {
        let symbol = symbol.resolve(self)?;
        self.read_instance(symbol, 0, None)
    }

    pub fn set_instance_of(
        &mut self,
        symbol: impl Lookup,
        instance: Option<InstanceId>,
    ) -> Result<()> {
        let symbol = symbol.resolve(self)?;
        self.write_instance(symbol, 0, None, instance)
    }

    // Instances.

    pub fn member(&self, name: &str) -> Result<Member> {
        let symbol = name.resolve(self)?;
        self.members.get(&symbol).copied().ok_or_else(|| Error::WrongKind {
            name: self.name(symbol).to_owned(),
            expected: "a member",
        })
    }

    pub fn instance(&self, id: InstanceId) -> Option<&Instance> {
        self.instances.get(id.0 as usize)?.as_ref()
    }

    pub fn instance_mut(&mut self, id: InstanceId) -> Option<&mut Instance> {
        self.instances.get_mut(id.0 as usize)?.as_mut()
    }

    /// Every instance the machine holds.
    pub fn instances(&self) -> impl Iterator<Item = (InstanceId, &Instance)> {
        (self.instances.iter().zip(0..)).filter_map(|(i, id)| Some((InstanceId(id), i.as_ref()?)))
    }

    /// Removes an instance. Symbols, fields and stack values that still refer to it make the
    /// script fail with [`Error::Removed`] when it uses them.
    pub fn remove_instance(&mut self, id: InstanceId) -> Option<Instance> {
        self.instances.get_mut(id.0 as usize)?.take()
    }

    /// A new instance of a class, with every member zero or empty, that no symbol refers to.
    pub fn new_instance(&mut self, class: impl Lookup) -> Result<InstanceId> {
        let class = class.resolve(self)?;
        if self.script.symbols[class as usize].data_type() != DataType::Class {
            return Err(self.wrong_kind(class, "a class"));
        }
        Ok(self.add_instance(None, class))
    }

    /// A new instance for an instance symbol, with every member zero or empty, which the symbol
    /// now refers to. Its code does not run; [`initialize`](Self::initialize) runs it.
    pub fn allocate_instance(&mut self, symbol: impl Lookup) -> Result<InstanceId> {
        let symbol = symbol.resolve(self)?;
        if !matches!(self.script.symbols[symbol as usize].kind, SymbolKind::Instance { .. }) {
            return Err(self.wrong_kind(symbol, "an instance"));
        }
        let class = self
            .script
            .class_of(symbol)
            .ok_or_else(|| Error::NoClass { name: self.name(symbol).to_owned() })?;
        let id = self.add_instance(Some(symbol), class);
        self.refs[symbol as usize] = Some(id);
        Ok(id)
    }

    /// Makes an instance for an instance symbol, like `PC_HERO`, and runs its code, which runs
    /// its prototype's first.
    pub fn init_instance(&mut self, symbol: impl Lookup) -> Result<InstanceId> {
        let symbol = symbol.resolve(self)?;
        let id = self.allocate_instance(symbol)?;
        self.initialize(id, symbol)?;
        Ok(id)
    }

    /// Runs an instance symbol's code on an instance, with it as the current instance and as
    /// `SELF`, as the engine does.
    pub fn initialize(&mut self, id: InstanceId, symbol: impl Lookup) -> Result<()> {
        let symbol = symbol.resolve(self)?;
        let sym = &self.script.symbols[symbol as usize];
        let address = match sym.kind {
            SymbolKind::Instance { address, .. } if sym.is_const() => address,
            _ => return Err(self.wrong_kind(symbol, "an instance with code")),
        };
        let class = self.instance(id).ok_or(Error::Removed(id))?.class;
        if self.script.class_of(symbol) != Some(class) {
            return Err(Error::WrongClass {
                member: self.name(symbol).to_owned(),
                class: self.name(class).to_owned(),
            });
        }

        let old_current = self.current.replace(id);
        let old_self = self.self_symbol.map(|s| self.refs[s as usize].replace(id));
        let result = self.run_code(symbol, address);
        self.current = old_current;
        if let (Some(s), Some(old)) = (self.self_symbol, old_self) {
            self.refs[s as usize] = old;
        }
        result
    }

    /// The instance member references apply to.
    pub fn current_instance(&self) -> Option<InstanceId> {
        self.current
    }

    pub fn set_current_instance(&mut self, instance: Option<InstanceId>) {
        self.current = instance;
    }

    // Calls between the script and the host.

    /// Calls a script function with a tuple of arguments, like `(hero, 1)`, and gives back what
    /// it returns: `()` to drop the return value, or the Rust type of the value.
    ///
    /// Calling an external calls the Rust function registered for it.
    pub fn call<R: CallReturn, A: CallArgs>(
        &mut self,
        function: impl Lookup,
        args: A,
    ) -> Result<R> {
        let function = function.resolve(self)?;
        let symbol = &self.script.symbols[function as usize];
        let (returns, address) = match symbol.kind {
            SymbolKind::Function { returns, address, .. } if symbol.is_const() => {
                (symbol.has_return().then_some(returns), address)
            }
            _ => return Err(self.wrong_kind(function, "a function")),
        };
        let signature = |reason| Error::Signature { name: symbol.name.clone(), reason };
        A::check(self.script.parameters(function)).map_err(signature)?;
        if !R::fits(returns) {
            let reason = match returns {
                Some(returns) => format!("returns {returns}"),
                None => "returns nothing".to_owned(),
            };
            return Err(signature(reason));
        }

        let base = self.stack.len();
        let external = symbol.is_external();
        let result = args.push(self).and_then(|()| {
            if external {
                self.call_external(function)
            } else if let Some((_, host)) = self.overrides.get(&address).cloned() {
                self.invoke_host(function, &host)
            } else {
                self.run_code(function, address)
            }
        });
        if let Err(error) = result {
            self.stack.truncate(base);
            return Err(error);
        }
        R::take(self, returns.is_some())
    }

    /// Makes a Rust function stand in for an external, the functions the engine provides. Its
    /// parameters and return type must match the script's declaration: `i32` or `bool` for ints,
    /// `f32`, `String`, [`InstanceId`] or `Option<InstanceId>` for instances, and
    /// `Option<Function>` for functions. It may return a `Result`.
    ///
    /// Externals the script does not declare are ignored, so one host can register the
    /// externals of both games.
    ///
    /// ```
    /// # use zenkit_rs_daedalus::vm::{Vm, InstanceId};
    /// # fn register(vm: &mut Vm) -> zenkit_rs_daedalus::vm::Result<()> {
    /// vm.register_external("NPC_GETDISTTONPC", |vm: &mut Vm, a: InstanceId, b: InstanceId| {
    ///     let _ = (vm, a, b);
    ///     500
    /// })?;
    /// # Ok(()) }
    /// ```
    pub fn register_external<Args, F: External<Args>>(
        &mut self,
        name: &str,
        function: F,
    ) -> Result<()> {
        let Some(symbol) = self.index_of(name) else {
            debug!("the script declares no external {name}");
            return Ok(());
        };
        if !self.script.symbols[symbol as usize].is_external() {
            return Err(self.wrong_kind(symbol, "an external"));
        }
        let host = self.host_function(symbol, function)?;
        self.externals.insert(symbol, host);
        Ok(())
    }

    /// Makes a Rust function run instead of a script function, wherever the script calls it.
    pub fn override_function<Args, F: External<Args>>(
        &mut self,
        name: &str,
        function: F,
    ) -> Result<()> {
        let symbol = name.resolve(self)?;
        let sym = &self.script.symbols[symbol as usize];
        let address = match sym.kind {
            SymbolKind::Function { address, .. } if sym.is_const() && !sym.is_external() => address,
            _ => return Err(self.wrong_kind(symbol, "a function with code")),
        };
        let host = self.host_function(symbol, function)?;
        self.overrides.insert(address, (symbol, host));
        Ok(())
    }

    /// What runs when the script calls an external that has no Rust function. It gets the
    /// external's symbol, after the arguments were dropped and a zero or empty return value
    /// pushed. Without one, such a call fails.
    pub fn set_default_external(&mut self, handler: impl Fn(&mut Vm, u32) -> Result<()> + 'static) {
        self.default_external = Some(Rc::new(handler));
    }

    /// Decides what happens when an instruction fails. Without a handler, the error ends the
    /// call; [`lenient`] goes on like the games do.
    pub fn set_error_handler(
        &mut self,
        handler: impl Fn(&mut Vm, &Error, Instruction) -> ErrorStrategy + 'static,
    ) {
        self.error_handler = Some(Rc::new(handler));
    }

    /// Makes a function keep its own parameters and locals when it calls itself.
    ///
    /// Like the engine, the machine keeps one copy of each function's variables, so a recursive
    /// call overwrites its caller's. For a function made recursive with this, the caller's values
    /// are put back when the recursive call returns. ZenKit puts back only the locals; this puts
    /// back the parameters too, which a function needs after calling itself as much.
    pub fn enable_recursion(&mut self, function: impl Lookup) -> Result<()> {
        let function = function.resolve(self)?;
        if self.script.symbols[function as usize].data_type() != DataType::Function {
            return Err(self.wrong_kind(function, "a function"));
        }
        self.recursive.insert(function);
        Ok(())
    }

    // The stack, for externals that work with it directly.

    pub fn stack(&self) -> &[StackValue] {
        &self.stack
    }

    pub fn push(&mut self, value: StackValue) -> Result<()> {
        if self.stack.len() >= STACK_SIZE {
            return Err(Error::StackOverflow(STACK_SIZE));
        }
        self.stack.push(value);
        Ok(())
    }

    pub fn pop(&mut self) -> Option<StackValue> {
        self.stack.pop()
    }

    /// Pops an int, reading it if a reference was pushed. An empty stack gives 0, as in ZenKit.
    pub fn pop_int(&mut self) -> Result<i32> {
        let value = self.stack.pop();
        self.int_value(value)
    }

    pub fn pop_float(&mut self) -> Result<f32> {
        let value = self.stack.pop();
        self.float_value(value)
    }

    pub fn pop_string(&mut self) -> Result<String> {
        let value = self.stack.pop();
        self.string_value(value)
    }

    pub fn pop_instance(&mut self) -> Result<Option<InstanceId>> {
        let value = self.stack.pop();
        self.instance_value(value)
    }

    /// The int a stack value stands for, reading it if it is a reference.
    pub fn int_value(&self, value: Option<StackValue>) -> Result<i32> {
        match value {
            None => Ok(0),
            Some(StackValue::Int(v)) => Ok(v),
            Some(StackValue::Reference { symbol, index, context }) => {
                self.read_int(symbol, index.into(), context)
            }
            Some(other) => Err(Error::StackMismatch { expected: "an int", found: other.kind() }),
        }
    }

    /// The float a stack value stands for. An int stands for the float with the same bits.
    pub fn float_value(&self, value: Option<StackValue>) -> Result<f32> {
        match value {
            None => Ok(0.0),
            Some(StackValue::Float(v)) => Ok(v),
            Some(StackValue::Int(v)) => Ok(f32::from_bits(v as u32)),
            Some(StackValue::Reference { symbol, index, context }) => {
                self.read_float(symbol, index.into(), context)
            }
            Some(other) => Err(Error::StackMismatch { expected: "a float", found: other.kind() }),
        }
    }

    pub fn string_value(&self, value: Option<StackValue>) -> Result<String> {
        match value.ok_or(Error::StackUnderflow)? {
            StackValue::String(v) => Ok(v),
            StackValue::Reference { symbol, index, context } => {
                self.read_string(symbol, index.into(), context)
            }
            other => Err(Error::StackMismatch { expected: "a string", found: other.kind() }),
        }
    }

    pub fn instance_value(&self, value: Option<StackValue>) -> Result<Option<InstanceId>> {
        match value.ok_or(Error::StackUnderflow)? {
            StackValue::Instance(v) => Ok(v),
            StackValue::Reference { symbol, index, context } => {
                self.read_instance(symbol, index.into(), context)
            }
            other => Err(Error::StackMismatch { expected: "an instance", found: other.kind() }),
        }
    }

    /// The function an int names: a function symbol, or a variable that holds one, followed to
    /// the function.
    pub fn resolve_function(&self, value: i32) -> Option<u32> {
        let mut index = u32::try_from(value).ok()?;
        for _ in 0..=self.script.symbols.len() {
            let symbol = self.symbol(index)?;
            match symbol.kind {
                SymbolKind::Function { .. } if symbol.is_const() => return Some(index),
                SymbolKind::Function { address, .. } => index = address,
                _ => return None,
            }
        }
        None
    }

    // Running code.

    fn run_code(&mut self, symbol: u32, address: u32) -> Result<()> {
        self.check_address(address)?;
        self.enter(symbol)?;
        self.pc = address;
        self.run(self.calls.len() - 1)
    }

    /// Runs until the call at `depth` returns.
    fn run(&mut self, depth: usize) -> Result<()> {
        while self.calls.len() > depth {
            let pc = self.pc;
            let instruction = match self.script.instruction_at(pc) {
                Ok(instruction) => instruction,
                Err(error) => return Err(self.fail(error.into(), pc, depth)),
            };
            self.pc = pc + instruction.size();
            let Err(error) = self.execute(instruction) else { continue };

            let strategy = match self.error_handler.clone() {
                Some(handler) => handler(self, &error, instruction),
                None => ErrorStrategy::Fail,
            };
            match strategy {
                ErrorStrategy::Continue => {}
                ErrorStrategy::Return => self.leave(),
                ErrorStrategy::Fail => return Err(self.fail(error, pc, depth)),
            }
        }
        Ok(())
    }

    /// Says where the error happened, and unwinds the calls this run made.
    fn fail(&mut self, error: Error, pc: u32, depth: usize) -> Error {
        let error = match error {
            Error::At { .. } => error,
            error => {
                self.pc = pc;
                let trace = (self.call_stack().into_iter())
                    .map(|(function, address)| (self.name(function).to_owned(), address))
                    .collect();
                Error::At { trace, source: Box::new(error) }
            }
        };
        debug!("script failed: {error}");
        while self.calls.len() > depth {
            let frame = self.calls.pop().expect("deeper than depth");
            self.restore(frame.saved);
            self.stack.truncate(frame.base);
            self.pc = frame.return_pc;
            self.current = frame.context;
        }
        error
    }

    fn execute(&mut self, instruction: Instruction) -> Result<()> {
        use Instruction as I;
        match instruction {
            I::Add => self.binary(|a, b| Ok(a.wrapping_add(b))),
            I::Subtract => self.binary(|a, b| Ok(a.wrapping_sub(b))),
            I::Multiply => self.binary(|a, b| Ok(a.wrapping_mul(b))),
            I::Divide => self.binary(|a, b| divide(a, b, i32::wrapping_div)),
            I::Modulo => self.binary(|a, b| divide(a, b, i32::wrapping_rem)),
            I::BitOr => self.binary(|a, b| Ok(a | b)),
            I::BitAnd => self.binary(|a, b| Ok(a & b)),
            I::Less => self.binary(|a, b| Ok((a < b).into())),
            I::Greater => self.binary(|a, b| Ok((a > b).into())),
            I::Or => self.binary(|a, b| Ok((a != 0 || b != 0).into())),
            I::And => self.binary(|a, b| Ok((a != 0 && b != 0).into())),
            I::ShiftLeft => self.binary(|a, b| Ok(a.wrapping_shl(b as u32))),
            I::ShiftRight => self.binary(|a, b| Ok(a.wrapping_shr(b as u32))),
            I::LessOrEqual => self.binary(|a, b| Ok((a <= b).into())),
            I::Equal => self.binary(|a, b| Ok((a == b).into())),
            I::NotEqual => self.binary(|a, b| Ok((a != b).into())),
            I::GreaterOrEqual => self.binary(|a, b| Ok((a >= b).into())),
            I::Plus => self.unary(|a| a),
            I::Negate => self.unary(i32::wrapping_neg),
            I::Not => self.unary(|a| (a == 0).into()),
            I::Complement => self.unary(|a| !a),
            I::Nop => Ok(()),
            I::Return => {
                self.leave();
                Ok(())
            }
            I::Call { address } => self.call_address(address),
            I::CallExternal { symbol } => self.call_external(symbol),
            I::PushInt(value) => self.push(StackValue::Int(value)),
            I::PushVar { symbol } | I::PushInstance { symbol } => self.push_reference(symbol, 0),
            I::PushArrayVar { symbol, index } => self.push_reference(symbol, index),
            I::AssignInt | I::AssignFunction => {
                let (symbol, index, context) = self.pop_reference()?;
                let value = self.pop_int()?;
                self.write_int(symbol, index, context, value, true)
            }
            I::AssignFloat => {
                let (symbol, index, context) = self.pop_reference()?;
                let value = self.pop_float()?;
                self.write_float(symbol, index, context, value, true)
            }
            I::AssignString => {
                let (symbol, index, context) = self.pop_reference()?;
                let value = self.pop_string()?;
                self.write_string(symbol, index, context, value, true)
            }
            I::AssignStringRef => Err(Error::Unsupported("assigning strings by reference (movss)")),
            I::AssignInstance => {
                let (symbol, index, context) = self.pop_reference()?;
                let value = self.pop_instance()?;
                self.write_instance(symbol, index, context, value)
            }
            I::AssignAdd => self.compound(|a, b| Ok(a.wrapping_add(b))),
            I::AssignSubtract => self.compound(|a, b| Ok(a.wrapping_sub(b))),
            I::AssignMultiply => self.compound(|a, b| Ok(a.wrapping_mul(b))),
            I::AssignDivide => self.compound(|a, b| divide(a, b, i32::wrapping_div)),
            I::Jump { address } => self.jump(address),
            I::JumpIfZero { address } => match self.pop_int()? {
                0 => self.jump(address),
                _ => Ok(()),
            },
            I::SetInstance { symbol } => {
                self.current = self.read_instance(symbol, 0, None)?;
                Ok(())
            }
        }
    }

    /// The first operand popped is the left one.
    fn binary(&mut self, op: impl FnOnce(i32, i32) -> Result<i32>) -> Result<()> {
        let a = self.pop_int()?;
        let b = self.pop_int()?;
        self.push(StackValue::Int(op(a, b)?))
    }

    fn unary(&mut self, op: impl FnOnce(i32) -> i32) -> Result<()> {
        let a = self.pop_int()?;
        self.push(StackValue::Int(op(a)))
    }

    fn compound(&mut self, op: impl FnOnce(i32, i32) -> Result<i32>) -> Result<()> {
        let (symbol, index, context) = self.pop_reference()?;
        let value = self.pop_int()?;
        let result = op(self.read_int(symbol, index, context)?, value)?;
        self.write_int(symbol, index, context, result, true)
    }

    fn push_reference(&mut self, symbol: u32, index: u8) -> Result<()> {
        self.symbol(symbol).ok_or(Error::NoSymbol(symbol))?;
        self.push(StackValue::Reference { symbol, index, context: self.current })
    }

    fn pop_reference(&mut self) -> Result<(u32, u32, Option<InstanceId>)> {
        match self.stack.pop().ok_or(Error::StackUnderflow)? {
            StackValue::Reference { symbol, index, context } => Ok((symbol, index.into(), context)),
            other => Err(Error::StackMismatch { expected: "a reference", found: other.kind() }),
        }
    }

    fn check_address(&self, address: u32) -> Result<()> {
        if (address as usize) < self.script.code.len() {
            Ok(())
        } else {
            Err(Error::BadAddress(address))
        }
    }

    fn jump(&mut self, address: u32) -> Result<()> {
        self.check_address(address)?;
        self.pc = address;
        Ok(())
    }

    fn call_address(&mut self, address: u32) -> Result<()> {
        if let Some((symbol, host)) = self.overrides.get(&address).cloned() {
            return self.invoke_host(symbol, &host);
        }
        let symbol = *self.addresses.get(&address).ok_or(Error::NoFunctionAt(address))?;
        self.check_address(address)?;
        self.enter(symbol)?;
        self.pc = address;
        Ok(())
    }

    fn call_external(&mut self, symbol: u32) -> Result<()> {
        let sym = self.symbol(symbol).ok_or(Error::NoSymbol(symbol))?;
        if let Some(host) = self.externals.get(&symbol).cloned() {
            return self.invoke_host(symbol, &host);
        }
        let Some(handler) = self.default_external.clone() else {
            return Err(Error::MissingExternal(sym.name.clone()));
        };
        let returns = match sym.kind {
            SymbolKind::Function { returns, .. } if sym.has_return() => Some(returns),
            _ => None,
        };
        let params = self.script.parameters(symbol).len();
        self.stack.truncate(self.stack.len().saturating_sub(params));
        if let Some(returns) = returns {
            self.push(default_value(returns))?;
        }
        handler(self, symbol)
    }

    /// Runs a Rust function in a call frame of its own, so the stack is set right after it,
    /// whatever it pushed or popped.
    fn invoke_host(&mut self, symbol: u32, host: &HostFunction) -> Result<()> {
        self.enter(symbol)?;
        let result = host(self);
        self.leave();
        result
    }

    fn host_function<Args, F: External<Args>>(
        &self,
        symbol: u32,
        function: F,
    ) -> Result<HostFunction> {
        let sym = &self.script.symbols[symbol as usize];
        let returns = match sym.kind {
            SymbolKind::Function { returns, .. } if sym.has_return() => Some(returns),
            _ => None,
        };
        F::check(self.script.parameters(symbol), returns)
            .map_err(|reason| Error::Signature { name: sym.name.clone(), reason })?;
        Ok(Rc::new(move |vm: &mut Vm| function.invoke(vm)))
    }

    fn enter(&mut self, function: u32) -> Result<()> {
        if self.calls.len() >= MAX_CALL_DEPTH {
            return Err(Error::CallDepth(MAX_CALL_DEPTH));
        }
        let params = self.script.parameters(function).len();
        let saved = if self.recursive.contains(&function)
            && self.calls.iter().any(|f| f.function == function)
        {
            (self.script.locals(function))
                .map(|i| (i, self.script.symbols[i as usize].kind.clone(), self.refs[i as usize]))
                .collect()
        } else {
            Vec::new()
        };
        self.calls.push(Frame {
            function,
            return_pc: self.pc,
            base: self.stack.len().saturating_sub(params),
            context: self.current,
            saved,
        });
        Ok(())
    }

    /// Returns from the current function, leaving exactly its return value, if it has one, where
    /// its arguments were: compilers do not always leave the stack tidy.
    fn leave(&mut self) {
        let Some(frame) = self.calls.pop() else { return };
        let symbol = &self.script.symbols[frame.function as usize];
        let returns = match symbol.kind {
            SymbolKind::Function { returns, .. } if symbol.has_return() => Some(returns),
            _ => None,
        };
        match returns {
            None => self.stack.truncate(frame.base),
            Some(returns) => {
                let value = if self.stack.len() > frame.base { self.stack.pop() } else { None };
                self.stack.truncate(frame.base);
                self.stack.push(value.unwrap_or_else(|| {
                    warn!("{} returned no value", symbol.name);
                    default_value(returns)
                }));
            }
        }
        self.restore(frame.saved);
        self.pc = frame.return_pc;
        self.current = frame.context;
    }

    fn restore(&mut self, saved: Vec<(u32, SymbolKind, Option<InstanceId>)>) {
        for (index, kind, instance) in saved {
            self.script.symbols[index as usize].kind = kind;
            self.refs[index as usize] = instance;
        }
    }

    // Reading and writing what references point to.

    fn place(&self, symbol: u32, index: u32, context: Option<InstanceId>) -> Result<Place> {
        let sym = self.symbol(symbol).ok_or(Error::NoSymbol(symbol))?;
        if let Some(member) = self.members.get(&symbol) {
            if index >= member.count {
                return Err(self.out_of_bounds(symbol, index, member.count));
            }
            let Some(id) = context else {
                if self.options.allow_null_instance_access {
                    warn!("member {} accessed without an instance", sym.name);
                    return Ok(Place::Nowhere);
                }
                return Err(Error::NoInstance(sym.name.clone()));
            };
            let instance = self.instance(id).ok_or(Error::Removed(id))?;
            if instance.class != member.class {
                return Err(Error::WrongClass {
                    member: sym.name.clone(),
                    class: self.name(instance.class).to_owned(),
                });
            }
            return Ok(Place::Field(id, (member.slot + index) as usize));
        }
        let count = match sym.kind {
            SymbolKind::Int(_) | SymbolKind::Float(_) | SymbolKind::String(_) => sym.kind.count(),
            _ => 1,
        };
        if index >= count {
            return Err(self.out_of_bounds(symbol, index, count));
        }
        Ok(Place::Global(symbol, index as usize))
    }

    fn field(&self, id: InstanceId, slot: usize) -> &Field {
        &self.instance(id).expect("place checked the instance").fields[slot]
    }

    fn field_mut(&mut self, id: InstanceId, slot: usize) -> &mut Field {
        &mut self.instance_mut(id).expect("place checked the instance").fields[slot]
    }

    fn read_int(&self, symbol: u32, index: u32, context: Option<InstanceId>) -> Result<i32> {
        match self.place(symbol, index, context)? {
            Place::Nowhere => Ok(0),
            Place::Field(id, slot) => match self.field(id, slot) {
                Field::Int(v) => Ok(*v),
                _ => Err(self.mismatch(symbol, DataType::Int)),
            },
            Place::Global(s, i) => {
                let sym = &self.script.symbols[s as usize];
                match &sym.kind {
                    SymbolKind::Int(values) => Ok(values[i]),
                    // A function's value is itself; a function variable's, the function it holds.
                    SymbolKind::Function { .. } if sym.is_const() => Ok(s as i32),
                    SymbolKind::Function { address, .. } => Ok(*address as i32),
                    _ => Err(self.mismatch(s, DataType::Int)),
                }
            }
        }
    }

    fn read_float(&self, symbol: u32, index: u32, context: Option<InstanceId>) -> Result<f32> {
        match self.place(symbol, index, context)? {
            Place::Nowhere => Ok(0.0),
            Place::Field(id, slot) => match self.field(id, slot) {
                Field::Float(v) => Ok(*v),
                _ => Err(self.mismatch(symbol, DataType::Float)),
            },
            Place::Global(s, i) => match &self.script.symbols[s as usize].kind {
                SymbolKind::Float(values) => Ok(values[i]),
                _ => Err(self.mismatch(s, DataType::Float)),
            },
        }
    }

    fn read_string(&self, symbol: u32, index: u32, context: Option<InstanceId>) -> Result<String> {
        match self.place(symbol, index, context)? {
            Place::Nowhere => Ok(String::new()),
            Place::Field(id, slot) => match self.field(id, slot) {
                Field::String(v) => Ok(v.clone()),
                _ => Err(self.mismatch(symbol, DataType::String)),
            },
            Place::Global(s, i) => match &self.script.symbols[s as usize].kind {
                SymbolKind::String(values) => Ok(values[i].clone()),
                _ => Err(self.mismatch(s, DataType::String)),
            },
        }
    }

    fn read_instance(
        &self,
        symbol: u32,
        index: u32,
        context: Option<InstanceId>,
    ) -> Result<Option<InstanceId>> {
        match self.place(symbol, index, context)? {
            Place::Nowhere => Ok(None),
            Place::Field(id, slot) => match self.field(id, slot) {
                Field::Instance(v) => Ok(*v),
                _ => Err(self.mismatch(symbol, DataType::Instance)),
            },
            Place::Global(s, _) => match self.script.symbols[s as usize].kind {
                SymbolKind::Instance { .. } => Ok(self.refs[s as usize]),
                _ => Err(self.mismatch(s, DataType::Instance)),
            },
        }
    }

    /// Finds where a write goes, refusing constants when `checked` and the options say so.
    fn place_mut(
        &self,
        symbol: u32,
        index: u32,
        context: Option<InstanceId>,
        checked: bool,
    ) -> Result<Place> {
        let place = self.place(symbol, index, context)?;
        if checked
            && self.options.protect_constants
            && self.script.symbols[symbol as usize].is_const()
        {
            return Err(Error::Constant(self.name(symbol).to_owned()));
        }
        Ok(place)
    }

    fn write_int(
        &mut self,
        symbol: u32,
        index: u32,
        context: Option<InstanceId>,
        value: i32,
        checked: bool,
    ) -> Result<()> {
        match self.place_mut(symbol, index, context, checked)? {
            Place::Nowhere => {}
            Place::Field(id, slot) => match self.field_mut(id, slot) {
                Field::Int(v) => *v = value,
                _ => return Err(self.mismatch(symbol, DataType::Int)),
            },
            Place::Global(s, i) => match &mut self.script.symbols[s as usize].kind {
                SymbolKind::Int(values) => values[i] = value,
                SymbolKind::Function { address, .. } => *address = value as u32,
                _ => return Err(self.mismatch(s, DataType::Int)),
            },
        }
        Ok(())
    }

    fn write_float(
        &mut self,
        symbol: u32,
        index: u32,
        context: Option<InstanceId>,
        value: f32,
        checked: bool,
    ) -> Result<()> {
        match self.place_mut(symbol, index, context, checked)? {
            Place::Nowhere => {}
            Place::Field(id, slot) => match self.field_mut(id, slot) {
                Field::Float(v) => *v = value,
                _ => return Err(self.mismatch(symbol, DataType::Float)),
            },
            Place::Global(s, i) => match &mut self.script.symbols[s as usize].kind {
                SymbolKind::Float(values) => values[i] = value,
                _ => return Err(self.mismatch(s, DataType::Float)),
            },
        }
        Ok(())
    }

    fn write_string(
        &mut self,
        symbol: u32,
        index: u32,
        context: Option<InstanceId>,
        value: String,
        checked: bool,
    ) -> Result<()> {
        match self.place_mut(symbol, index, context, checked)? {
            Place::Nowhere => {}
            Place::Field(id, slot) => match self.field_mut(id, slot) {
                Field::String(v) => *v = value,
                _ => return Err(self.mismatch(symbol, DataType::String)),
            },
            Place::Global(s, i) => match &mut self.script.symbols[s as usize].kind {
                SymbolKind::String(values) => values[i] = value,
                _ => return Err(self.mismatch(s, DataType::String)),
            },
        }
        Ok(())
    }

    /// Instance symbols are constants, but scripts point them at instances all the same, so this
    /// is never refused as a write to a constant.
    fn write_instance(
        &mut self,
        symbol: u32,
        index: u32,
        context: Option<InstanceId>,
        value: Option<InstanceId>,
    ) -> Result<()> {
        match self.place(symbol, index, context)? {
            Place::Nowhere => {}
            Place::Field(id, slot) => match self.field_mut(id, slot) {
                Field::Instance(v) => *v = value,
                _ => return Err(self.mismatch(symbol, DataType::Instance)),
            },
            Place::Global(s, _) => match self.script.symbols[s as usize].kind {
                SymbolKind::Instance { .. } => self.refs[s as usize] = value,
                _ => return Err(self.mismatch(s, DataType::Instance)),
            },
        }
        Ok(())
    }

    // Helpers.

    fn add_instance(&mut self, symbol: Option<u32>, class: u32) -> InstanceId {
        let fields = self.templates.get(&class).cloned().unwrap_or_default();
        let id = InstanceId(self.instances.len() as u32);
        self.instances.push(Some(Instance { symbol, class, fields }));
        id
    }

    /// Pops a function's arguments, first argument first. Missing ones are `None`.
    pub(crate) fn pop_arguments(&mut self, count: usize) -> Vec<Option<StackValue>> {
        let start = self.stack.len().saturating_sub(count);
        let mut values = vec![None; count - (self.stack.len() - start)];
        values.extend(self.stack.drain(start..).map(Some));
        values
    }

    fn name(&self, symbol: u32) -> &str {
        self.symbol(symbol).map_or("?", |s| s.name.as_str())
    }

    fn wrong_kind(&self, symbol: u32, expected: &'static str) -> Error {
        Error::WrongKind { name: self.name(symbol).to_owned(), expected }
    }

    fn mismatch(&self, symbol: u32, expected: DataType) -> Error {
        Error::TypeMismatch {
            name: self.name(symbol).to_owned(),
            expected,
            found: self.symbol(symbol).map_or(DataType::Void, Symbol::data_type),
        }
    }

    fn out_of_bounds(&self, symbol: u32, index: u32, count: u32) -> Error {
        Error::OutOfBounds { name: self.name(symbol).to_owned(), index, count }
    }
}

fn divide(a: i32, b: i32, op: fn(i32, i32) -> i32) -> Result<i32> {
    if b == 0 { Err(Error::DivisionByZero) } else { Ok(op(a, b)) }
}

fn default_value(data_type: DataType) -> StackValue {
    match data_type {
        DataType::Float => StackValue::Float(0.0),
        DataType::String => StackValue::String(String::new()),
        DataType::Instance => StackValue::Instance(None),
        _ => StackValue::Int(0),
    }
}

/// An error handler that goes on past every error, as the games mostly do: an instruction that
/// should have left a value leaves 0 instead. Logs each error as a warning.
pub fn lenient(vm: &mut Vm, error: &Error, instruction: Instruction) -> ErrorStrategy {
    use Instruction as I;
    warn!("script error, going on: {error}");
    let leaves_value = matches!(
        instruction,
        I::Add
            | I::Subtract
            | I::Multiply
            | I::Divide
            | I::Modulo
            | I::BitOr
            | I::BitAnd
            | I::Less
            | I::Greater
            | I::Or
            | I::And
            | I::ShiftLeft
            | I::ShiftRight
            | I::LessOrEqual
            | I::Equal
            | I::NotEqual
            | I::GreaterOrEqual
            | I::Plus
            | I::Negate
            | I::Not
            | I::Complement
            | I::PushInt(_)
            | I::PushVar { .. }
            | I::PushInstance { .. }
            | I::PushArrayVar { .. }
    );
    if leaves_value {
        // Only fails when the stack is full, which a later instruction reports again.
        let _ = vm.push(StackValue::Int(0));
    }
    ErrorStrategy::Continue
}
