use tracing::warn;
use zenkit_rs_core::Asset;
use zenkit_rs_core::Error;
use zenkit_rs_core::Result;
use zenkit_rs_core::ResultExt;
use zenkit_rs_core::io::Reader;
use zenkit_rs_core::io::Writer;

use crate::DataType;
use crate::FORMAT;
use crate::Instruction;
use crate::Symbol;
use crate::SymbolKind;
use crate::symbol;

/// A compiled script: its symbol table and its bytecode.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Script {
    /// The format version the compiler wrote.
    pub version: u8,
    pub symbols: Vec<Symbol>,
    pub code: Vec<u8>,
}

impl Script {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let version = r.u8()?;
        let count = r.u32()? as usize;
        // The table that lists the symbols sorted by name is rebuilt on writing.
        r.skip(count.checked_mul(4).ok_or_else(|| Error::malformed(FORMAT, "symbol count"))?)?;

        // Every symbol takes at least 28 bytes, so a count past what is there fails below
        // without allocating for it.
        let mut symbols = Vec::with_capacity(count.min(r.remaining() / 28));
        for index in 0..count {
            symbols.push(Symbol::read(&mut r).context(|| format!("symbol {index}"))?);
        }

        let size = r.u32()? as usize;
        let code = r.bytes(size).context(|| "bytecode")?.to_vec();
        if !r.is_eof() {
            warn!("the script goes on past offset {}, where reading it ended", r.offset());
        }
        Ok(Self { version, symbols, code })
    }

    /// Writes the script as the compiler does, with the table of symbols sorted by name, which
    /// the engine searches by name.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let count = u32::try_from(self.symbols.len())
            .map_err(|_| Error::unwritable(FORMAT, "more symbols than a u32 can count"))?;
        let code_size = u32::try_from(self.code.len())
            .map_err(|_| Error::unwritable(FORMAT, "more bytecode than a u32 can measure"))?;

        let mut w = Writer::with_capacity(self.code.len() + self.symbols.len() * 48);
        w.u8(self.version);
        w.u32(count);
        // The engine compares names with `strcmp`, so byte by byte, unsigned: the names it made up,
        // starting with 0xFF, sort last.
        let mut sorted: Vec<(Vec<u8>, u32)> =
            (self.symbols.iter()).zip(0..).map(|(s, i)| (symbol::name_bytes(&s.name), i)).collect();
        sorted.sort();
        sorted.iter().for_each(|&(_, i)| w.u32(i));

        for symbol in &self.symbols {
            symbol.write(&mut w)?;
        }
        w.u32(code_size);
        w.bytes(&self.code);
        Ok(w.into_inner())
    }

    pub fn symbol(&self, index: u32) -> Option<&Symbol> {
        self.symbols.get(index as usize)
    }

    /// The index of the symbol with this name. Names are compared ignoring ASCII case, as the
    /// engine stores them in upper case.
    ///
    /// This looks through every symbol; the virtual machine keeps an index instead.
    pub fn index_of(&self, name: &str) -> Option<u32> {
        let position = self.symbols.iter().position(|s| s.name.eq_ignore_ascii_case(name))?;
        Some(position as u32)
    }

    /// The symbol with this name, ignoring ASCII case.
    pub fn find(&self, name: &str) -> Option<&Symbol> {
        self.symbol(self.index_of(name)?)
    }

    /// The function, prototype or instance whose code starts at `address`.
    pub fn index_at_address(&self, address: u32) -> Option<u32> {
        let position = (self.symbols.iter())
            .position(|s| s.has_code() && s.kind.address() == Some(address))?;
        Some(position as u32)
    }

    /// The parameters of a function, in order. Empty for symbols that are not functions.
    pub fn parameters(&self, function: u32) -> &[Symbol] {
        let start = function as usize + 1;
        match self.symbol(function).map(|s| &s.kind) {
            Some(SymbolKind::Function { params, .. }) => {
                self.symbols.get(start..start + *params as usize).unwrap_or_default()
            }
            _ => &[],
        }
    }

    /// The parameters and local variables of a function: the symbols after it that are named
    /// after it, like `B_GIVEXP.ADD_XP`.
    pub fn locals(&self, function: u32) -> std::ops::Range<u32> {
        let start = function + 1;
        let Some(owner) = self.symbol(function) else { return start..start };
        let prefix = format!("{}.", owner.name);
        let end = (self.symbols.iter().skip(start as usize))
            .take_while(|s| s.name.len() > prefix.len() && s.name.starts_with(&prefix))
            .count() as u32;
        start..start + end
    }

    /// The indices of a class's members.
    pub fn members(&self, class: u32) -> impl Iterator<Item = u32> + '_ {
        (self.symbols.iter().zip(0..))
            .filter(move |(s, _)| s.is_member() && s.parent == Some(class))
            .map(|(_, i)| i)
    }

    /// The class an instance, prototype or instance variable is ultimately of.
    pub fn class_of(&self, symbol: u32) -> Option<u32> {
        let mut current = symbol;
        // Each step goes one level up; more steps than symbols means a cycle.
        for _ in 0..=self.symbols.len() {
            let s = self.symbol(current)?;
            if s.data_type() == DataType::Class {
                return Some(current);
            }
            current = s.parent?;
        }
        None
    }

    /// The indices of every instance whose class is `class`, directly or through a prototype.
    pub fn instances_of(&self, class: u32) -> impl Iterator<Item = u32> + '_ {
        (self.symbols.iter().zip(0..))
            .filter(|(s, _)| matches!(s.kind, SymbolKind::Instance { .. }) && s.is_const())
            .filter(move |&(_, i)| self.class_of(i) == Some(class))
            .map(|(_, i)| i)
    }

    pub fn instruction_at(&self, address: u32) -> Result<Instruction> {
        Instruction::decode(&self.code, address)
    }

    /// Every instruction with its address, in order, to disassemble the script. Stops after the
    /// first one that cannot be decoded, giving its error.
    pub fn instructions(&self) -> impl Iterator<Item = Result<(u32, Instruction)>> + '_ {
        let mut address = 0u32;
        let mut failed = false;
        std::iter::from_fn(move || {
            if failed || address as usize >= self.code.len() {
                return None;
            }
            let result = self.instruction_at(address).map(|i| (address, i));
            match &result {
                Ok((_, instruction)) => address += instruction.size(),
                Err(_) => failed = true,
            }
            Some(result)
        })
    }
}

impl Asset for Script {
    fn from_bytes(data: &[u8]) -> Result<Self> {
        Script::from_bytes(data)
    }
}
