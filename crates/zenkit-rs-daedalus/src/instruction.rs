use std::fmt;

use zenkit_rs_core::Error;
use zenkit_rs_core::Result;
use zenkit_rs_core::io::Reader;
use zenkit_rs_core::io::Writer;

use crate::FORMAT;

/// One instruction of a script's bytecode.
///
/// The machine is a stack machine. Operators pop their operands and push the result; the first
/// operand popped is the left one, so the compiler pushes the right operand first. Variables are
/// pushed as references and only read when an instruction pops them, which is how assignments
/// know where to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Instruction {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    /// `|`
    BitOr,
    /// `&`
    BitAnd,
    Less,
    Greater,
    /// `=` on an int: pops the target reference, then the value.
    AssignInt,
    /// `||`
    Or,
    /// `&&`
    And,
    ShiftLeft,
    ShiftRight,
    LessOrEqual,
    Equal,
    NotEqual,
    GreaterOrEqual,
    /// `+=`
    AssignAdd,
    /// `-=`
    AssignSubtract,
    /// `*=`
    AssignMultiply,
    /// `/=`
    AssignDivide,
    /// Unary `+`.
    Plus,
    /// Unary `-`.
    Negate,
    /// `!`
    Not,
    /// `~`
    Complement,
    Nop,
    Return,
    /// Calls the function whose code starts at `address`.
    Call {
        address: u32,
    },
    /// Calls the engine's function for the external symbol.
    CallExternal {
        symbol: u32,
    },
    PushInt(i32),
    /// Pushes a reference to element 0 of a variable.
    PushVar {
        symbol: u32,
    },
    /// Pushes a reference to an instance symbol.
    PushInstance {
        symbol: u32,
    },
    AssignString,
    /// Assigns a string by reference. No known compiler emits it.
    AssignStringRef,
    AssignFunction,
    AssignFloat,
    AssignInstance,
    Jump {
        address: u32,
    },
    /// Pops a value and jumps if it is zero.
    JumpIfZero {
        address: u32,
    },
    /// Makes the instance a symbol refers to the one member references apply to.
    SetInstance {
        symbol: u32,
    },
    /// Pushes a reference to one element of an array variable.
    PushArrayVar {
        symbol: u32,
        index: u8,
    },
}

impl Instruction {
    /// Decodes the instruction at `address`.
    pub fn decode(code: &[u8], address: u32) -> Result<Self> {
        let mut r = Reader::new(code);
        r.seek(address as usize)?;
        let opcode = r.u8()?;
        Ok(match opcode {
            0 => Self::Add,
            1 => Self::Subtract,
            2 => Self::Multiply,
            3 => Self::Divide,
            4 => Self::Modulo,
            5 => Self::BitOr,
            6 => Self::BitAnd,
            7 => Self::Less,
            8 => Self::Greater,
            9 => Self::AssignInt,
            11 => Self::Or,
            12 => Self::And,
            13 => Self::ShiftLeft,
            14 => Self::ShiftRight,
            15 => Self::LessOrEqual,
            16 => Self::Equal,
            17 => Self::NotEqual,
            18 => Self::GreaterOrEqual,
            19 => Self::AssignAdd,
            20 => Self::AssignSubtract,
            21 => Self::AssignMultiply,
            22 => Self::AssignDivide,
            30 => Self::Plus,
            31 => Self::Negate,
            32 => Self::Not,
            33 => Self::Complement,
            45 => Self::Nop,
            60 => Self::Return,
            61 => Self::Call { address: r.u32()? },
            62 => Self::CallExternal { symbol: r.u32()? },
            64 => Self::PushInt(r.i32()?),
            65 => Self::PushVar { symbol: r.u32()? },
            67 => Self::PushInstance { symbol: r.u32()? },
            70 => Self::AssignString,
            71 => Self::AssignStringRef,
            72 => Self::AssignFunction,
            73 => Self::AssignFloat,
            74 => Self::AssignInstance,
            75 => Self::Jump { address: r.u32()? },
            76 => Self::JumpIfZero { address: r.u32()? },
            80 => Self::SetInstance { symbol: r.u32()? },
            245 => Self::PushArrayVar { symbol: r.u32()?, index: r.u8()? },
            _ => {
                return Err(Error::malformed(
                    FORMAT,
                    format!("unknown opcode {opcode} at address {address}"),
                ));
            }
        })
    }

    pub fn opcode(self) -> u8 {
        match self {
            Self::Add => 0,
            Self::Subtract => 1,
            Self::Multiply => 2,
            Self::Divide => 3,
            Self::Modulo => 4,
            Self::BitOr => 5,
            Self::BitAnd => 6,
            Self::Less => 7,
            Self::Greater => 8,
            Self::AssignInt => 9,
            Self::Or => 11,
            Self::And => 12,
            Self::ShiftLeft => 13,
            Self::ShiftRight => 14,
            Self::LessOrEqual => 15,
            Self::Equal => 16,
            Self::NotEqual => 17,
            Self::GreaterOrEqual => 18,
            Self::AssignAdd => 19,
            Self::AssignSubtract => 20,
            Self::AssignMultiply => 21,
            Self::AssignDivide => 22,
            Self::Plus => 30,
            Self::Negate => 31,
            Self::Not => 32,
            Self::Complement => 33,
            Self::Nop => 45,
            Self::Return => 60,
            Self::Call { .. } => 61,
            Self::CallExternal { .. } => 62,
            Self::PushInt(_) => 64,
            Self::PushVar { .. } => 65,
            Self::PushInstance { .. } => 67,
            Self::AssignString => 70,
            Self::AssignStringRef => 71,
            Self::AssignFunction => 72,
            Self::AssignFloat => 73,
            Self::AssignInstance => 74,
            Self::Jump { .. } => 75,
            Self::JumpIfZero { .. } => 76,
            Self::SetInstance { .. } => 80,
            Self::PushArrayVar { .. } => 245,
        }
    }

    /// How many bytes the instruction takes: the opcode and its operands.
    pub fn size(self) -> u32 {
        match self {
            Self::PushArrayVar { .. } => 6,
            Self::Call { .. }
            | Self::CallExternal { .. }
            | Self::PushInt(_)
            | Self::PushVar { .. }
            | Self::PushInstance { .. }
            | Self::Jump { .. }
            | Self::JumpIfZero { .. }
            | Self::SetInstance { .. } => 5,
            _ => 1,
        }
    }

    pub fn write(self, w: &mut Writer) {
        w.u8(self.opcode());
        match self {
            Self::Call { address } | Self::Jump { address } | Self::JumpIfZero { address } => {
                w.u32(address)
            }
            Self::CallExternal { symbol }
            | Self::PushVar { symbol }
            | Self::PushInstance { symbol }
            | Self::SetInstance { symbol } => w.u32(symbol),
            Self::PushInt(value) => w.i32(value),
            Self::PushArrayVar { symbol, index } => {
                w.u32(symbol);
                w.u8(index);
            }
            _ => {}
        }
    }
}

impl fmt::Display for Instruction {
    /// A mnemonic with its operand, like `pushv 812` or `bl 0x1a0`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mnemonic = match self {
            Self::Add => "add",
            Self::Subtract => "sub",
            Self::Multiply => "mul",
            Self::Divide => "div",
            Self::Modulo => "mod",
            Self::BitOr => "or",
            Self::BitAnd => "andb",
            Self::Less => "lt",
            Self::Greater => "gt",
            Self::AssignInt => "movi",
            Self::Or => "orr",
            Self::And => "and",
            Self::ShiftLeft => "lsl",
            Self::ShiftRight => "lsr",
            Self::LessOrEqual => "lte",
            Self::Equal => "eq",
            Self::NotEqual => "neq",
            Self::GreaterOrEqual => "gte",
            Self::AssignAdd => "addmovi",
            Self::AssignSubtract => "submovi",
            Self::AssignMultiply => "mulmovi",
            Self::AssignDivide => "divmovi",
            Self::Plus => "plus",
            Self::Negate => "negate",
            Self::Not => "not",
            Self::Complement => "cmpl",
            Self::Nop => "nop",
            Self::Return => "rsr",
            Self::Call { address } => return write!(f, "bl {address:#x}"),
            Self::CallExternal { symbol } => return write!(f, "be {symbol}"),
            Self::PushInt(value) => return write!(f, "pushi {value}"),
            Self::PushVar { symbol } => return write!(f, "pushv {symbol}"),
            Self::PushInstance { symbol } => return write!(f, "pushvi {symbol}"),
            Self::AssignString => "movs",
            Self::AssignStringRef => "movss",
            Self::AssignFunction => "movvf",
            Self::AssignFloat => "movf",
            Self::AssignInstance => "movvi",
            Self::Jump { address } => return write!(f, "b {address:#x}"),
            Self::JumpIfZero { address } => return write!(f, "bz {address:#x}"),
            Self::SetInstance { symbol } => return write!(f, "gmovi {symbol}"),
            Self::PushArrayVar { symbol, index } => return write!(f, "pushvv {symbol}[{index}]"),
        };
        f.write_str(mnemonic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_opcode_decodes_back_to_itself() {
        let all = [
            Instruction::Add,
            Instruction::Subtract,
            Instruction::Multiply,
            Instruction::Divide,
            Instruction::Modulo,
            Instruction::BitOr,
            Instruction::BitAnd,
            Instruction::Less,
            Instruction::Greater,
            Instruction::AssignInt,
            Instruction::Or,
            Instruction::And,
            Instruction::ShiftLeft,
            Instruction::ShiftRight,
            Instruction::LessOrEqual,
            Instruction::Equal,
            Instruction::NotEqual,
            Instruction::GreaterOrEqual,
            Instruction::AssignAdd,
            Instruction::AssignSubtract,
            Instruction::AssignMultiply,
            Instruction::AssignDivide,
            Instruction::Plus,
            Instruction::Negate,
            Instruction::Not,
            Instruction::Complement,
            Instruction::Nop,
            Instruction::Return,
            Instruction::Call { address: 0x1234 },
            Instruction::CallExternal { symbol: 7 },
            Instruction::PushInt(-5),
            Instruction::PushVar { symbol: 812 },
            Instruction::PushInstance { symbol: 9 },
            Instruction::AssignString,
            Instruction::AssignStringRef,
            Instruction::AssignFunction,
            Instruction::AssignFloat,
            Instruction::AssignInstance,
            Instruction::Jump { address: 3 },
            Instruction::JumpIfZero { address: 40 },
            Instruction::SetInstance { symbol: 11 },
            Instruction::PushArrayVar { symbol: 12, index: 3 },
        ];
        let mut w = Writer::new();
        all.iter().for_each(|i| i.write(&mut w));
        let code = w.into_inner();

        let mut address = 0;
        for expected in all {
            let decoded = Instruction::decode(&code, address).unwrap();
            assert_eq!(decoded, expected);
            address += decoded.size();
        }
        assert_eq!(address as usize, code.len());
    }

    #[test]
    fn unknown_and_cut_off_instructions_fail() {
        let err = Instruction::decode(&[10], 0).unwrap_err();
        assert_eq!(err.to_string(), "invalid script: unknown opcode 10 at address 0");
        assert!(matches!(Instruction::decode(&[64, 1, 2], 0), Err(Error::UnexpectedEof { .. })));
        assert!(Instruction::decode(&[60], 1).is_err());
    }

    #[test]
    fn prints_mnemonics() {
        assert_eq!(Instruction::Call { address: 416 }.to_string(), "bl 0x1a0");
        assert_eq!(Instruction::PushArrayVar { symbol: 5, index: 2 }.to_string(), "pushvv 5[2]");
        assert_eq!(Instruction::AssignInt.to_string(), "movi");
    }
}
