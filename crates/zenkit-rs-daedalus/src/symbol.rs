use std::fmt;

use bitflags::bitflags;
use tracing::warn;
use zenkit_rs_core::Error;
use zenkit_rs_core::Result;
use zenkit_rs_core::io::Reader;
use zenkit_rs_core::io::Writer;
use zenkit_rs_core::text;

use crate::FORMAT;

/// The type of a symbol's value, or of what a function returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DataType {
    #[default]
    Void,
    Float,
    Int,
    String,
    Class,
    /// A function, or a variable holding one, which is the index of a function symbol.
    Function,
    Prototype,
    /// An instance, or a variable referring to one.
    Instance,
}

impl DataType {
    const ALL: [Self; 8] = [
        Self::Void,
        Self::Float,
        Self::Int,
        Self::String,
        Self::Class,
        Self::Function,
        Self::Prototype,
        Self::Instance,
    ];

    /// The type a value as stored in a file stands for, or `None` past the last one.
    pub fn from_raw(raw: u32) -> Option<Self> {
        Self::ALL.get(raw as usize).copied()
    }

    pub fn raw(self) -> u32 {
        self as u32
    }
}

impl fmt::Display for DataType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Void => "void",
            Self::Float => "float",
            Self::Int => "int",
            Self::String => "string",
            Self::Class => "class",
            Self::Function => "func",
            Self::Prototype => "prototype",
            Self::Instance => "instance",
        })
    }
}

bitflags! {
    /// The six flags a symbol stores. Bit 5 has no known meaning and is kept as it is.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct SymbolFlags: u32 {
        /// A constant: a `const`, a function, an instance or a prototype.
        const CONST = 1 << 0;
        /// A function that returns a value.
        const RETURN = 1 << 1;
        /// A class member. Always matches [`SymbolKind::Member`]: the writer sets it from the
        /// kind.
        const MEMBER = 1 << 2;
        /// A function the engine provides, which scripts declare but have no code for.
        const EXTERNAL = 1 << 3;
        /// Set by the compiler on symbols it merged; nothing reads it.
        const MERGED = 1 << 4;
        const _ = 1 << 5;
    }
}

/// Where in the script sources a symbol was declared.
///
/// The compiler numbers the source files in the order it read them; the file names themselves
/// are not stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SourceLocation {
    pub file_index: u32,
    pub line: u32,
    pub line_count: u32,
    /// Offset of the declaration's first character in its file.
    pub char_start: u32,
    pub char_count: u32,
}

/// What a symbol is, with what it holds.
#[derive(Debug, Clone, PartialEq)]
pub enum SymbolKind {
    Void,
    Int(Vec<i32>),
    Float(Vec<f32>),
    /// String values, with `\n` escapes already turned into line breaks.
    String(Vec<String>),
    Class {
        /// How many members the class has. They follow it in the symbol table.
        members: u32,
        /// The size of the engine object the class describes, in bytes.
        size: u32,
        /// Set by the engine when it binds the class; the compiler writes −1 or 0.
        offset: i32,
    },
    /// A function, or a variable holding a function when the symbol is not
    /// [`CONST`](SymbolFlags::CONST).
    Function {
        /// How many parameters it takes. They follow it in the symbol table, as variables named
        /// `FUNCTION.PARAMETER`.
        params: u32,
        /// [`DataType::Void`] for a function without a return value.
        returns: DataType,
        /// Where its code starts. For an external, the engine's own function stands in instead.
        address: u32,
    },
    /// A prototype: code that sets up instances of a class before their own code runs.
    Prototype {
        address: u32,
    },
    /// An instance's code, or a variable that refers to an instance when not
    /// [`CONST`](SymbolFlags::CONST).
    Instance {
        address: u32,
        /// 0 for instances; 1 for most instance variables, but 0 for parameters of externals,
        /// and for Gothic II's `SELF`, `OTHER`, `VICTIM`, `ITEM` and `HERO`. Nothing reads it.
        count: u32,
    },
    /// A member of the class that is the symbol's parent.
    Member {
        data_type: DataType,
        /// How many elements it has: more than 1 for arrays.
        count: u32,
        /// Where the member lies in the engine object, in bytes.
        offset: u32,
    },
}

impl SymbolKind {
    pub fn data_type(&self) -> DataType {
        match self {
            Self::Void => DataType::Void,
            Self::Int(_) => DataType::Int,
            Self::Float(_) => DataType::Float,
            Self::String(_) => DataType::String,
            Self::Class { .. } => DataType::Class,
            Self::Function { .. } => DataType::Function,
            Self::Prototype { .. } => DataType::Prototype,
            Self::Instance { .. } => DataType::Instance,
            Self::Member { data_type, .. } => *data_type,
        }
    }

    /// The count the symbol stores: elements, members or parameters.
    pub fn count(&self) -> u32 {
        match self {
            Self::Int(v) => v.len() as u32,
            Self::Float(v) => v.len() as u32,
            Self::String(v) => v.len() as u32,
            Self::Class { members, .. } => *members,
            Self::Function { params, .. } => *params,
            Self::Member { count, .. } => *count,
            Self::Instance { count, .. } => *count,
            Self::Void | Self::Prototype { .. } => 0,
        }
    }

    /// Where the symbol's code starts, for functions, prototypes and instances.
    pub fn address(&self) -> Option<u32> {
        match self {
            Self::Function { address, .. }
            | Self::Prototype { address }
            | Self::Instance { address, .. } => Some(*address),
            _ => None,
        }
    }
}

/// One entry of a script's symbol table: a class, a member, a function, a variable or a constant.
///
/// Symbols refer to each other by their index in [`Script::symbols`](crate::Script::symbols).
#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    /// The name in upper case. Members, parameters and locals carry their owner's name too, like
    /// `C_NPC.NAME` or `B_GIVEXP.ADD_XP`. Names the compiler made up, like those of string
    /// literals, start with `$`.
    pub name: String,
    pub flags: SymbolFlags,
    pub kind: SymbolKind,
    /// The class of a member, the class or prototype of a prototype or an instance, and the class
    /// of an instance variable.
    pub parent: Option<u32>,
    pub source: SourceLocation,
}

/// The compiler marks the names it makes up with this byte where it had no `$`.
const GENERATED: u8 = 0xFF;

const COUNT_BITS: u32 = 12;
/// Set on every symbol of both games' scripts and of a mod's; ZenKit ignores it.
const ALWAYS_SET: u32 = 1 << 22;
const LINE_MASK: u32 = (1 << 19) - 1;
const CHAR_MASK: u32 = (1 << 24) - 1;

impl Symbol {
    /// A symbol with no parent, no source location and no flags, except
    /// [`MEMBER`](SymbolFlags::MEMBER) for a member.
    pub fn new(name: impl Into<String>, kind: SymbolKind) -> Self {
        let mut flags = SymbolFlags::empty();
        flags.set(SymbolFlags::MEMBER, matches!(kind, SymbolKind::Member { .. }));
        Self { name: name.into(), flags, kind, parent: None, source: SourceLocation::default() }
    }

    pub fn data_type(&self) -> DataType {
        self.kind.data_type()
    }

    pub fn is_const(&self) -> bool {
        self.flags.contains(SymbolFlags::CONST)
    }

    pub fn is_member(&self) -> bool {
        matches!(self.kind, SymbolKind::Member { .. })
    }

    pub fn is_external(&self) -> bool {
        self.flags.contains(SymbolFlags::EXTERNAL)
    }

    pub fn has_return(&self) -> bool {
        self.flags.contains(SymbolFlags::RETURN)
    }

    /// Whether the compiler made the symbol up, like a string literal or `$INSTANCE_HELP`.
    pub fn is_generated(&self) -> bool {
        self.name.starts_with('$')
    }

    /// Whether code starts at this symbol's address: a function that is not an external, an
    /// instance (not a variable holding one), or a prototype. Externals have no code in the
    /// script, whatever their address says; ZenKit counts them too.
    pub fn has_code(&self) -> bool {
        match self.kind {
            SymbolKind::Function { .. } => self.is_const() && !self.is_external(),
            SymbolKind::Instance { .. } => self.is_const(),
            SymbolKind::Prototype { .. } => true,
            _ => false,
        }
    }

    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self> {
        let name = if r.u32()? != 0 { decode_name(line(r)?) } else { String::new() };
        let vary = r.u32()?;
        let properties = r.u32()?;
        let count = properties & ((1 << COUNT_BITS) - 1);
        let raw_type = (properties >> 12) & 0xF;
        let data_type = DataType::from_raw(raw_type).ok_or_else(|| {
            Error::malformed(FORMAT, format!("symbol {name:?} has unknown type {raw_type}"))
        })?;
        let flags = SymbolFlags::from_bits_retain((properties >> 16) & 0x3F);

        let source = SourceLocation {
            file_index: r.u32()? & LINE_MASK,
            line: r.u32()? & LINE_MASK,
            line_count: r.u32()? & LINE_MASK,
            char_start: r.u32()? & CHAR_MASK,
            char_count: r.u32()? & CHAR_MASK,
        };

        let kind = if flags.contains(SymbolFlags::MEMBER) {
            SymbolKind::Member { data_type, count, offset: vary }
        } else {
            match data_type {
                DataType::Void => SymbolKind::Void,
                DataType::Float => {
                    SymbolKind::Float((0..count).map(|_| r.f32()).collect::<Result<_>>()?)
                }
                DataType::Int => {
                    SymbolKind::Int((0..count).map(|_| r.i32()).collect::<Result<_>>()?)
                }
                DataType::String => SymbolKind::String(
                    (0..count).map(|_| line(r).map(decode_string)).collect::<Result<_>>()?,
                ),
                DataType::Class => {
                    SymbolKind::Class { members: count, size: vary, offset: r.i32()? }
                }
                DataType::Function => {
                    let returns = DataType::from_raw(vary).unwrap_or_else(|| {
                        warn!("function {name:?} returns unknown type {vary}, reading it as void");
                        DataType::Void
                    });
                    SymbolKind::Function { params: count, returns, address: r.u32()? }
                }
                DataType::Prototype => SymbolKind::Prototype { address: r.u32()? },
                DataType::Instance => SymbolKind::Instance { address: r.u32()?, count },
            }
        };

        let parent = Some(r.u32()?).filter(|&p| p != u32::MAX);
        Ok(Self { name, flags, kind, parent, source })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        if self.name.is_empty() {
            w.u32(0);
        } else {
            w.u32(1);
            w.line(&encode_name(&self.name)?);
        }

        let vary = match &self.kind {
            SymbolKind::Member { offset, .. } => *offset,
            SymbolKind::Class { size, .. } => *size,
            SymbolKind::Function { returns, .. } => returns.raw(),
            _ => 0,
        };
        w.u32(vary);

        let count = self.kind.count();
        if count >= 1 << COUNT_BITS {
            return Err(self.unwritable(format!("{count} elements, at most 4095 fit")));
        }
        let mut flags = self.flags.difference(SymbolFlags::MEMBER);
        flags.set(SymbolFlags::MEMBER, self.is_member());
        if flags.bits() > 0x3F {
            return Err(self.unwritable(format!("flags {:#x} beyond the six stored", flags.bits())));
        }
        w.u32(count | self.data_type().raw() << 12 | flags.bits() << 16 | ALWAYS_SET);

        let s = &self.source;
        for (value, mask) in [
            (s.file_index, LINE_MASK),
            (s.line, LINE_MASK),
            (s.line_count, LINE_MASK),
            (s.char_start, CHAR_MASK),
            (s.char_count, CHAR_MASK),
        ] {
            if value > mask {
                return Err(self.unwritable(format!("source position {value} is too large")));
            }
            w.u32(value);
        }

        match &self.kind {
            SymbolKind::Int(values) => values.iter().for_each(|&v| w.i32(v)),
            SymbolKind::Float(values) => values.iter().for_each(|&v| w.f32(v)),
            SymbolKind::String(values) => {
                for value in values {
                    let bytes = encode_string(value).ok_or_else(|| {
                        self.unwritable(format!("{value:?} has characters beyond Latin-1"))
                    })?;
                    w.line(&bytes);
                }
            }
            SymbolKind::Class { offset, .. } => w.i32(*offset),
            SymbolKind::Function { address, .. }
            | SymbolKind::Prototype { address }
            | SymbolKind::Instance { address, .. } => w.u32(*address),
            SymbolKind::Void | SymbolKind::Member { .. } => {}
        }

        w.u32(self.parent.unwrap_or(u32::MAX));
        Ok(())
    }

    fn unwritable(&self, reason: String) -> Error {
        Error::unwritable(FORMAT, format!("symbol {:?}: {reason}", self.name))
    }
}

/// Names and strings end at a line feed. ZenKit also stops at a carriage return and then has to
/// guess where the symbol goes on, since some scripts have strings with one before the line feed;
/// here the carriage return stays part of the string.
fn line<'a>(r: &mut Reader<'a>) -> Result<&'a [u8]> {
    let rest = r.rest();
    let end = rest.iter().position(|&b| b == b'\n').ok_or(Error::UnexpectedEof {
        offset: r.offset(),
        needed: rest.len() + 1,
        available: rest.len(),
    })?;
    let line = r.bytes(end)?;
    r.skip(1)?;
    Ok(line)
}

fn decode_name(bytes: &[u8]) -> String {
    match bytes.split_first() {
        Some((&GENERATED, rest)) => format!("${}", text::latin1(rest)),
        _ => text::latin1(bytes),
    }
}

fn encode_name(name: &str) -> Result<Vec<u8>> {
    let mut bytes = text::to_line(FORMAT, name)?;
    if bytes.first() == Some(&b'$') {
        bytes[0] = GENERATED;
    }
    Ok(bytes)
}

/// The bytes a name is stored as, for sorting; names that cannot be stored are refused when the
/// symbol is written.
pub(crate) fn name_bytes(name: &str) -> Vec<u8> {
    encode_name(name).unwrap_or_default()
}

/// Turns `\n` into a line break, as ZenKit does on loading. ZenKit turns `\t` into a tab as well,
/// but no game script uses it, and Archolos has real tabs in strings, which writing them back as
/// `\t` would change.
fn decode_string(bytes: &[u8]) -> String {
    text::latin1(bytes).replace("\\n", "\n")
}

fn encode_string(value: &str) -> Option<Vec<u8>> {
    text::to_latin1(&value.replace('\n', "\\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_turn_line_break_escapes_into_line_breaks_and_back() {
        assert_eq!(decode_string(br"Line\nnext\tcol \\x"), "Line\nnext\\tcol \\\\x");
        assert_eq!(decode_string(br"\\n"), "\\\n");
        assert_eq!(decode_string(br"ends in \"), "ends in \\");
        assert_eq!(encode_string("a\nb\tc").unwrap(), b"a\\nb\tc");
        assert_eq!(encode_string("\\\n").unwrap(), br"\\n");
        assert_eq!(decode_string(b"carriage\r"), "carriage\r");
    }

    #[test]
    fn generated_names_start_with_a_dollar() {
        assert_eq!(decode_name(b"\xFFINSTANCE_HELP"), "$INSTANCE_HELP");
        assert_eq!(encode_name("$10000").unwrap(), b"\xFF10000");
        assert_eq!(decode_name(b"C_NPC.NAME"), "C_NPC.NAME");
    }

    #[test]
    fn symbols_round_trip() {
        let mut member = Symbol::new(
            "C_NPC.ATTRIBUTE",
            SymbolKind::Member { data_type: DataType::Int, count: 8, offset: 0x190 },
        );
        member.parent = Some(3);
        member.source = SourceLocation {
            file_index: 2,
            line: 40,
            line_count: 1,
            char_start: 1200,
            char_count: 25,
        };
        let mut text = Symbol::new("TXT", SymbolKind::String(vec!["Hi\n".into(), "x\r".into()]));
        text.flags = SymbolFlags::CONST;
        let mut function = Symbol::new(
            "B_GIVEXP",
            SymbolKind::Function { params: 1, returns: DataType::Int, address: 4096 },
        );
        function.flags = SymbolFlags::CONST | SymbolFlags::RETURN;

        for symbol in [member, text, function] {
            let mut w = Writer::new();
            symbol.write(&mut w).unwrap();
            let bytes = w.into_inner();
            let mut r = Reader::new(&bytes);
            let read = Symbol::read(&mut r).unwrap();
            assert!(r.is_eof());
            assert_eq!(read, symbol);
        }
    }

    #[test]
    fn writes_the_bit_every_symbol_has() {
        let mut w = Writer::new();
        Symbol::new("X", SymbolKind::Int(vec![1])).write(&mut w).unwrap();
        let bytes = w.into_inner();
        let properties = u32::from_le_bytes(bytes[10..14].try_into().unwrap());
        assert_eq!(properties, 1 | 2 << 12 | 1 << 22);
    }

    #[test]
    fn a_member_flag_follows_the_kind() {
        let mut odd = Symbol::new("X", SymbolKind::Int(vec![1]));
        odd.flags = SymbolFlags::MEMBER;
        let mut w = Writer::new();
        odd.write(&mut w).unwrap();
        let read = Symbol::read(&mut Reader::new(w.as_bytes())).unwrap();
        assert_eq!(read.kind, SymbolKind::Int(vec![1]));
        assert!(!read.flags.contains(SymbolFlags::MEMBER));
    }
}
