//! Reads a compiled script, checks that writing it back gives the same script, and fills in its
//! first items through the virtual machine, as the game does when it creates them. With a
//! function's name as well, disassembles that function.
//!
//! The games keep their compiled scripts outside the archives:
//!
//! ```text
//! cargo run --example script -- "C:\Games\Gothic II\_work\Data\Scripts\_compiled\GOTHIC.DAT"
//! cargo run --example script -- "C:\Games\Gothic II\_work\Data\Scripts\_compiled\GOTHIC.DAT" B_GIVEXP
//! ```
#![allow(clippy::print_stdout)]

mod common;

use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

use zenkit::daedalus::DataType;
use zenkit::daedalus::Instruction;
use zenkit::daedalus::Script;
use zenkit::daedalus::vm;
use zenkit::daedalus::vm::Vm;

const USAGE: &str = "script <file.DAT> [function to disassemble]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (path, function) = match args.as_slice() {
        [path] => (path, None),
        [path, function] => (path, Some(function.as_str())),
        _ => {
            eprintln!("usage: {USAGE}");
            return ExitCode::from(2);
        }
    };
    common::init_logging();
    match run(Path::new(path), function) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mut message = error.to_string();
            let mut source = error.source();
            while let Some(cause) = source {
                message += &format!(": {cause}");
                source = cause.source();
            }
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &Path, function: Option<&str>) -> Result<(), Box<dyn Error>> {
    let data = std::fs::read(path)?;
    let script = Script::from_bytes(&data)?;

    // Instances and functions with code, not variables holding them.
    let count = |data_type| {
        let of_type = script.symbols.iter().filter(|s| s.data_type() == data_type);
        of_type.filter(|s| data_type == DataType::Class || s.has_code()).count()
    };
    let externals = script.symbols.iter().filter(|s| s.is_external()).count();
    println!(
        "{} symbols: {} classes, {} prototypes, {} instances, {} functions ({externals} external); \
         {} bytes of code",
        script.symbols.len(),
        count(DataType::Class),
        count(DataType::Prototype),
        count(DataType::Instance),
        count(DataType::Function),
        script.code.len()
    );

    // The games' compilers leave some bits of each symbol uninitialised, which the writer clears.
    // When the rewritten script reads back the same, the bytes can only differ in those.
    let rewritten = script.to_bytes()?;
    if rewritten == data {
        println!("writes back the same bytes");
    } else if rewritten.len() == data.len() && Script::from_bytes(&rewritten)? == script {
        let differing = rewritten.iter().zip(&data).filter(|(a, b)| a != b).count();
        println!(
            "writes back the same script; {differing} bytes differ, all in bits nothing reads"
        );
    } else {
        let offset = rewritten.iter().zip(&data).position(|(a, b)| a != b);
        println!("writes back a different script ({offset:?} is the first differing offset)");
    }

    if let Some(function) = function {
        disassemble(&script, function)?;
    }
    fill_in_items(script)
}

fn disassemble(script: &Script, name: &str) -> Result<(), Box<dyn Error>> {
    let index = script.index_of(name).ok_or_else(|| format!("no symbol {name}"))?;
    let start = script.symbols[index as usize].kind.address().ok_or("not a function")?;
    println!("\n{name}:");
    let mut address = start;
    loop {
        let instruction = script.instruction_at(address)?;
        let note = match instruction {
            Instruction::Call { address } => script.index_at_address(address),
            Instruction::CallExternal { symbol }
            | Instruction::PushVar { symbol }
            | Instruction::PushInstance { symbol }
            | Instruction::PushArrayVar { symbol, .. }
            | Instruction::SetInstance { symbol } => Some(symbol),
            _ => None,
        }
        .and_then(|symbol| script.symbol(symbol))
        .map(|symbol| format!("  ; {}", symbol.name))
        .unwrap_or_default();
        println!("  {address:08x}  {instruction}{note}");
        // Functions end at their last return; one in the middle is followed by more code.
        address += instruction.size();
        if instruction == Instruction::Return && script.index_at_address(address).is_some() {
            break;
        }
        if address as usize >= script.code.len() {
            break;
        }
    }
    Ok(())
}

/// Runs the code of the first items, with every external doing nothing and errors passed over,
/// which is enough for the values items set themselves.
fn fill_in_items(script: Script) -> Result<(), Box<dyn Error>> {
    let Some(class) = script.index_of("C_ITEM") else { return Ok(()) };
    let items: Vec<u32> = script.instances_of(class).collect();

    let mut vm = Vm::new(script);
    vm.set_default_external(|_, _| Ok(()));
    vm.set_error_handler(vm::lenient);
    vm.options.allow_null_instance_access = true;
    let name = vm.member("C_ITEM.NAME")?;
    let visual = vm.member("C_ITEM.VISUAL")?;
    let value = vm.member("C_ITEM.VALUE")?;

    println!("\n{} items, the first ones:", items.len());
    for &symbol in items.iter().take(15) {
        let id = vm.init_instance(symbol)?;
        let item = vm.instance(id).expect("just made");
        println!(
            "  {:<24} {:<24} {:<28} {:>5} gold",
            vm.script().symbols[symbol as usize].name,
            item.string(name, 0)?,
            item.string(visual, 0)?,
            item.int(value, 0)?
        );
    }
    Ok(())
}
