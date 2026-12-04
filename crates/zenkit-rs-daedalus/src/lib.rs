//! Compiled Daedalus scripts (`.DAT`): the symbol table and bytecode of the games' scripts.
//!
//! Daedalus is the script language of the ZenGin. The games compile it into a handful of files
//! in `_WORK/DATA/SCRIPTS/_COMPILED`: `GOTHIC.DAT` holds the game's content (NPCs, items,
//! dialogues), `MENU.DAT` the menus, and smaller ones the camera, the particle and visual
//! effects, the music and the sound effects. Most of what the game knows about an item or an
//! NPC is only in these scripts, as code that fills an instance in.
//!
//! ```text
//! version: u8 | count: u32 | symbol indices sorted by name: u32 × count | symbols × count
//!             | code size: u32 | code
//!
//! symbol: named: u32 | name \n (if named) | offset, size or return type: u32
//!         | count (12 bits), type (4 bits), flags (6 bits): u32
//!         | file, line, line count (19 bits each), char start, char count (24 bits each): u32 × 5
//!         | value (for symbols that are not members) | parent: u32 (−1 for none)
//! ```
//!
//! A symbol's value depends on its type: a float or an int per element, a line per string
//! element, the class offset for a class (i32), and the address of the code for functions,
//! prototypes and instances.
//!
//! ```no_run
//! # fn main() -> zenkit_rs_core::Result<()> {
//! use zenkit_rs_daedalus::Script;
//!
//! let data = std::fs::read("GOTHIC.DAT").expect("the script is there");
//! let script = Script::from_bytes(&data)?;
//! let class = script.index_of("C_ITEM").expect("Gothic has items");
//! println!("{} items", script.instances_of(class).count());
//! for instruction in script.instructions().take(10) {
//!     let (address, instruction) = instruction?;
//!     println!("{address:08x}  {instruction}");
//! }
//! # Ok(()) }
//! ```

mod instruction;
mod script;
mod symbol;
pub mod vm;

pub use instruction::Instruction;
pub use script::Script;
pub use symbol::DataType;
pub use symbol::SourceLocation;
pub use symbol::Symbol;
pub use symbol::SymbolFlags;
pub use symbol::SymbolKind;

const FORMAT: &str = "script";
