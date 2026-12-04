use crate::DataType;
use crate::vm::Error;
use crate::vm::Result;

/// A handle to an instance the machine holds. Handles are never reused, so one of a removed
/// instance stays invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(pub(crate) u32);

/// The value of one element of an instance's member.
#[derive(Debug, Clone, PartialEq)]
pub enum Field {
    /// An int, or a function member, which holds the index of a function symbol.
    Int(i32),
    Float(f32),
    String(String),
    Instance(Option<InstanceId>),
}

impl Field {
    pub(crate) fn default_for(data_type: DataType) -> Self {
        match data_type {
            DataType::Float => Self::Float(0.0),
            DataType::String => Self::String(String::new()),
            DataType::Instance => Self::Instance(None),
            _ => Self::Int(0),
        }
    }
}

/// A class member, found once by name to read and write it on any instance of its class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Member {
    pub(crate) symbol: u32,
    pub(crate) class: u32,
    /// Where the member's first element is among the instance's fields.
    pub(crate) slot: u32,
    pub(crate) count: u32,
    pub(crate) data_type: DataType,
}

impl Member {
    pub fn symbol(&self) -> u32 {
        self.symbol
    }

    pub fn class(&self) -> u32 {
        self.class
    }

    /// How many elements the member has: more than 1 for arrays.
    pub fn count(&self) -> u32 {
        self.count
    }

    pub fn data_type(&self) -> DataType {
        self.data_type
    }
}

/// An object of a script class: the values of all its members, which the script's code fills in.
///
/// Values are kept here, not in engine objects of the host's: the host reads them by [`Member`]
/// after the instance's code has run, and changes them as the game goes on.
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub(crate) symbol: Option<u32>,
    pub(crate) class: u32,
    pub(crate) fields: Vec<Field>,
}

impl Instance {
    /// The instance symbol it was made for, like `PC_HERO`, if it was made for one.
    pub fn symbol(&self) -> Option<u32> {
        self.symbol
    }

    pub fn class(&self) -> u32 {
        self.class
    }

    /// Every element of every member, in the order the class declares them.
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    pub fn field(&self, member: Member, index: u32) -> Result<&Field> {
        let slot = self.slot(member, index)?;
        Ok(&self.fields[slot])
    }

    pub fn field_mut(&mut self, member: Member, index: u32) -> Result<&mut Field> {
        let slot = self.slot(member, index)?;
        Ok(&mut self.fields[slot])
    }

    pub fn int(&self, member: Member, index: u32) -> Result<i32> {
        match self.field(member, index)? {
            Field::Int(v) => Ok(*v),
            _ => Err(mismatch(member, DataType::Int)),
        }
    }

    pub fn float(&self, member: Member, index: u32) -> Result<f32> {
        match self.field(member, index)? {
            Field::Float(v) => Ok(*v),
            _ => Err(mismatch(member, DataType::Float)),
        }
    }

    pub fn string(&self, member: Member, index: u32) -> Result<&str> {
        match self.field(member, index)? {
            Field::String(v) => Ok(v),
            _ => Err(mismatch(member, DataType::String)),
        }
    }

    pub fn set_int(&mut self, member: Member, index: u32, value: i32) -> Result<()> {
        match self.field_mut(member, index)? {
            Field::Int(v) => *v = value,
            _ => return Err(mismatch(member, DataType::Int)),
        }
        Ok(())
    }

    pub fn set_float(&mut self, member: Member, index: u32, value: f32) -> Result<()> {
        match self.field_mut(member, index)? {
            Field::Float(v) => *v = value,
            _ => return Err(mismatch(member, DataType::Float)),
        }
        Ok(())
    }

    pub fn set_string(
        &mut self,
        member: Member,
        index: u32,
        value: impl Into<String>,
    ) -> Result<()> {
        match self.field_mut(member, index)? {
            Field::String(v) => *v = value.into(),
            _ => return Err(mismatch(member, DataType::String)),
        }
        Ok(())
    }

    fn slot(&self, member: Member, index: u32) -> Result<usize> {
        if member.class != self.class {
            return Err(Error::WrongClass {
                member: format!("symbol {}", member.symbol),
                class: format!("symbol {}", self.class),
            });
        }
        if index >= member.count {
            return Err(Error::OutOfBounds {
                name: format!("symbol {}", member.symbol),
                index,
                count: member.count,
            });
        }
        Ok((member.slot + index) as usize)
    }
}

fn mismatch(member: Member, expected: DataType) -> Error {
    Error::TypeMismatch {
        name: format!("symbol {}", member.symbol),
        expected,
        found: member.data_type,
    }
}
