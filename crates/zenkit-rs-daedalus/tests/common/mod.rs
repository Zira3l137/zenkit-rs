//! Builds the scripts the tests run, since the games' own scripts cannot be shipped. The code is
//! what the compiler emits for the Daedalus shown with each piece.

#![allow(dead_code, unreachable_pub)]

use std::collections::HashMap;

use zenkit_rs_core::io::Writer;
use zenkit_rs_daedalus::DataType;
use zenkit_rs_daedalus::Instruction;
use zenkit_rs_daedalus::Script;
use zenkit_rs_daedalus::Symbol;
use zenkit_rs_daedalus::SymbolFlags;
use zenkit_rs_daedalus::SymbolKind;

#[derive(Default)]
pub struct Asm {
    pub script: Script,
    code: Writer,
    labels: HashMap<String, u32>,
    fixups: Vec<(usize, String)>,
}

impl Asm {
    pub fn add(&mut self, symbol: Symbol) -> u32 {
        self.script.symbols.push(symbol);
        self.script.symbols.len() as u32 - 1
    }

    pub fn index(&self, name: &str) -> u32 {
        self.script.index_of(name).unwrap_or_else(|| panic!("no symbol {name}"))
    }

    pub fn class(&mut self, name: &str, members: &[(&str, DataType, u32)]) -> u32 {
        let class = self.add(Symbol::new(
            name,
            SymbolKind::Class { members: members.len() as u32, size: 0, offset: 0 },
        ));
        let mut offset = 0;
        for &(member, data_type, count) in members {
            let mut symbol = Symbol::new(
                format!("{name}.{member}"),
                SymbolKind::Member { data_type, count, offset },
            );
            symbol.parent = Some(class);
            self.add(symbol);
            offset += 4 * count;
        }
        if let SymbolKind::Class { size, .. } = &mut self.script.symbols[class as usize].kind {
            *size = offset;
        }
        class
    }

    pub fn constant(&mut self, name: &str, kind: SymbolKind) -> u32 {
        let mut symbol = Symbol::new(name, kind);
        symbol.flags = SymbolFlags::CONST;
        self.add(symbol)
    }

    pub fn variable(&mut self, name: &str, kind: SymbolKind) -> u32 {
        self.add(Symbol::new(name, kind))
    }

    pub fn instance_variable(&mut self, name: &str, class: u32) -> u32 {
        let mut symbol = Symbol::new(name, SymbolKind::Instance { address: 0, count: 1 });
        symbol.parent = Some(class);
        self.add(symbol)
    }

    pub fn external(&mut self, name: &str, returns: DataType, params: &[(&str, DataType)]) -> u32 {
        let function = self.declare(name, returns, params);
        self.script.symbols[function as usize].flags |= SymbolFlags::EXTERNAL;
        function
    }

    /// Declares a function with its parameters and assembles its body.
    pub fn function(
        &mut self,
        name: &str,
        returns: DataType,
        params: &[(&str, DataType)],
        body: impl FnOnce(&mut Self),
    ) -> u32 {
        let function = self.declare(name, returns, params);
        self.define(function, name, body);
        function
    }

    pub fn prototype(&mut self, name: &str, class: u32, body: impl FnOnce(&mut Self)) -> u32 {
        let mut symbol = Symbol::new(name, SymbolKind::Prototype { address: 0 });
        symbol.flags = SymbolFlags::CONST;
        symbol.parent = Some(class);
        let prototype = self.add(symbol);
        self.define(prototype, name, body);
        prototype
    }

    /// An instance's code calls its prototype first, if it has one, then sets its own values.
    pub fn instance(&mut self, name: &str, parent: u32, body: impl FnOnce(&mut Self)) -> u32 {
        let mut symbol = Symbol::new(name, SymbolKind::Instance { address: 0, count: 0 });
        symbol.flags = SymbolFlags::CONST;
        symbol.parent = Some(parent);
        let instance = self.add(symbol);
        let prototype =
            matches!(self.script.symbols[parent as usize].kind, SymbolKind::Prototype { .. })
                .then(|| self.script.symbols[parent as usize].name.clone());
        self.define(instance, name, |a| {
            if let Some(prototype) = prototype {
                a.call(&prototype);
            }
            body(a);
        });
        instance
    }

    fn declare(&mut self, name: &str, returns: DataType, params: &[(&str, DataType)]) -> u32 {
        let mut symbol = Symbol::new(
            name,
            SymbolKind::Function { params: params.len() as u32, returns, address: 0 },
        );
        symbol.flags = SymbolFlags::CONST;
        symbol.flags.set(SymbolFlags::RETURN, returns != DataType::Void);
        let function = self.add(symbol);
        for &(param, data_type) in params {
            let kind = match data_type {
                DataType::Int => SymbolKind::Int(vec![0]),
                DataType::Float => SymbolKind::Float(vec![0.0]),
                DataType::String => SymbolKind::String(vec![String::new()]),
                DataType::Function => {
                    SymbolKind::Function { params: 0, returns: DataType::Void, address: 0 }
                }
                DataType::Instance => SymbolKind::Instance { address: 0, count: 1 },
                other => panic!("no parameters of type {other}"),
            };
            self.add(Symbol::new(format!("{name}.{param}"), kind));
        }
        function
    }

    fn define(&mut self, symbol: u32, name: &str, body: impl FnOnce(&mut Self)) {
        let address = self.code.position() as u32;
        match &mut self.script.symbols[symbol as usize].kind {
            SymbolKind::Function { address: a, .. }
            | SymbolKind::Prototype { address: a }
            | SymbolKind::Instance { address: a, .. } => *a = address,
            _ => unreachable!(),
        }
        self.labels.insert(name.to_owned(), address);
        body(self);
        self.emit(Instruction::Return);
    }

    pub fn emit(&mut self, instruction: Instruction) {
        instruction.write(&mut self.code);
    }

    pub fn push_int(&mut self, value: i32) {
        self.emit(Instruction::PushInt(value));
    }

    /// Floats are pushed as the int with the same bits.
    pub fn push_float(&mut self, value: f32) {
        self.emit(Instruction::PushInt(value.to_bits() as i32));
    }

    pub fn push_var(&mut self, name: &str) {
        let symbol = self.index(name);
        self.emit(Instruction::PushVar { symbol });
    }

    pub fn push_element(&mut self, name: &str, index: u8) {
        let symbol = self.index(name);
        self.emit(Instruction::PushArrayVar { symbol, index });
    }

    pub fn push_instance(&mut self, name: &str) {
        let symbol = self.index(name);
        self.emit(Instruction::PushInstance { symbol });
    }

    /// A string literal becomes a constant the compiler names itself.
    pub fn push_string(&mut self, value: &str) {
        let name = format!("$STR{}", self.script.symbols.len());
        let symbol = self.constant(&name, SymbolKind::String(vec![value.into()]));
        self.emit(Instruction::PushVar { symbol });
    }

    pub fn set_instance(&mut self, name: &str) {
        let symbol = self.index(name);
        self.emit(Instruction::SetInstance { symbol });
    }

    pub fn call(&mut self, function: &str) {
        let at = self.code.position() + 1;
        self.fixups.push((at, function.to_owned()));
        self.emit(Instruction::Call { address: 0 });
    }

    pub fn call_external(&mut self, name: &str) {
        let symbol = self.index(name);
        self.emit(Instruction::CallExternal { symbol });
    }

    pub fn label(&mut self, name: &str) {
        self.labels.insert(name.to_owned(), self.code.position() as u32);
    }

    pub fn jump_if_zero(&mut self, label: &str) {
        let at = self.code.position() + 1;
        self.fixups.push((at, label.to_owned()));
        self.emit(Instruction::JumpIfZero { address: 0 });
    }

    pub fn jump(&mut self, label: &str) {
        let at = self.code.position() + 1;
        self.fixups.push((at, label.to_owned()));
        self.emit(Instruction::Jump { address: 0 });
    }

    pub fn finish(mut self) -> Script {
        for (at, label) in std::mem::take(&mut self.fixups) {
            let address = self.labels[&label];
            self.code.patch_u32(at, address);
        }
        self.script.version = 50;
        self.script.code = self.code.into_inner();
        self.script
    }
}

/// A small game: a class, a prototype and an instance of it, externals, arithmetic, branches,
/// recursion and string constants.
pub fn sample() -> Script {
    use DataType::*;

    let mut a = Asm::default();
    // class C_NPC { var string name; var int attribute[2]; var float speed; var func routine; };
    let npc = a.class(
        "C_NPC",
        &[
            ("NAME", String, 1),
            ("ATTRIBUTE", Int, 2),
            ("SPEED", Float, 1),
            ("ROUTINE", Function, 1),
        ],
    );
    // const int ATR_HITPOINTS = 0;  const string GREETING = "Hello\nthere";
    a.constant("ATR_HITPOINTS", SymbolKind::Int(vec![0]));
    a.constant("GREETING", SymbolKind::String(vec!["Hello\nthere".into()]));
    a.constant("PI", SymbolKind::Float(vec![3.25]));
    // var int counter;  var C_NPC self;  var C_NPC other;
    a.variable("COUNTER", SymbolKind::Int(vec![0]));
    a.instance_variable("SELF", npc);
    a.instance_variable("OTHER", npc);
    // func void print(var string text);  func int rand(var int max);
    a.external("PRINT", Void, &[("TEXT", String)]);
    a.external("RAND", Int, &[("MAX", Int)]);
    a.external("NPC_SAY", Void, &[("WHO", Instance), ("TEXT", String)]);

    // prototype NPC_DEFAULT(C_NPC) { attribute[ATR_HITPOINTS] = 10; speed = 1.5; };
    a.prototype("NPC_DEFAULT", npc, |a| {
        a.push_int(10);
        a.push_element("C_NPC.ATTRIBUTE", 0);
        a.emit(Instruction::AssignInt);
        a.push_float(1.5);
        a.push_var("C_NPC.SPEED");
        a.emit(Instruction::AssignFloat);
    });
    // func void rtn_bob() {};
    a.function("RTN_BOB", Void, &[], |_| {});
    let prototype = a.index("NPC_DEFAULT");
    // instance BOB(NPC_DEFAULT) { name = "Bob"; attribute[1] = 6 * 7; routine = rtn_bob; };
    a.instance("BOB", prototype, |a| {
        a.push_string("Bob");
        a.push_var("C_NPC.NAME");
        a.emit(Instruction::AssignString);
        a.push_int(7);
        a.push_int(6);
        a.emit(Instruction::Multiply);
        a.push_element("C_NPC.ATTRIBUTE", 1);
        a.emit(Instruction::AssignInt);
        let routine = a.index("RTN_BOB");
        a.push_int(routine as i32);
        a.push_var("C_NPC.ROUTINE");
        a.emit(Instruction::AssignFunction);
    });
    // instance ALICE(C_NPC) { name = "Alice"; };
    a.instance("ALICE", npc, |a| {
        a.push_string("Alice");
        a.push_var("C_NPC.NAME");
        a.emit(Instruction::AssignString);
    });

    // func int add(var int a, var int b) { return a - b + 2 * b; };
    a.function("ADD", Int, &[("A", Int), ("B", Int)], |a| {
        a.push_var("ADD.B");
        a.emit(Instruction::AssignInt);
        a.push_var("ADD.A");
        a.emit(Instruction::AssignInt);
        a.push_var("ADD.B");
        a.push_int(2);
        a.emit(Instruction::Multiply);
        a.push_var("ADD.B");
        a.push_var("ADD.A");
        a.emit(Instruction::Subtract);
        a.emit(Instruction::Add);
    });
    // func int fact(var int n) { if (n <= 1) { return 1; }; return n * fact(n - 1); };
    a.function("FACT", Int, &[("N", Int)], |a| {
        a.push_var("FACT.N");
        a.emit(Instruction::AssignInt);
        a.push_int(1);
        a.push_var("FACT.N");
        a.emit(Instruction::LessOrEqual);
        a.jump_if_zero("FACT.ELSE");
        a.push_int(1);
        a.emit(Instruction::Return);
        a.label("FACT.ELSE");
        a.push_int(1);
        a.push_var("FACT.N");
        a.emit(Instruction::Subtract);
        a.call("FACT");
        a.push_var("FACT.N");
        a.emit(Instruction::Multiply);
    });
    // func int twice(var int x) { return add(x, x); };
    a.function("TWICE", Int, &[("X", Int)], |a| {
        a.push_var("TWICE.X");
        a.emit(Instruction::AssignInt);
        a.push_var("TWICE.X");
        a.push_var("TWICE.X");
        a.call("ADD");
    });
    // func string name_of(var C_NPC who) { return who.name; };
    a.function("NAME_OF", String, &[("WHO", Instance)], |a| {
        a.push_instance("NAME_OF.WHO");
        a.emit(Instruction::AssignInstance);
        a.set_instance("NAME_OF.WHO");
        a.push_var("C_NPC.NAME");
    });
    // func void main() { print(GREETING); counter += rand(10); npc_say(self, "Hi"); };
    a.function("MAIN", Void, &[], |a| {
        a.push_var("GREETING");
        a.call_external("PRINT");
        a.push_int(10);
        a.call_external("RAND");
        a.push_var("COUNTER");
        a.emit(Instruction::AssignAdd);
        a.push_instance("SELF");
        a.push_string("Hi");
        a.call_external("NPC_SAY");
    });
    // func void clobber() { ATR_HITPOINTS = 5; };
    a.function("CLOBBER", Void, &[], |a| {
        a.push_int(5);
        a.push_var("ATR_HITPOINTS");
        a.emit(Instruction::AssignInt);
    });
    // func int divide(var int a, var int b) { return a / b; };
    a.function("DIVIDE", Int, &[("A", Int), ("B", Int)], |a| {
        a.push_var("DIVIDE.B");
        a.emit(Instruction::AssignInt);
        a.push_var("DIVIDE.A");
        a.emit(Instruction::AssignInt);
        a.push_var("DIVIDE.B");
        a.push_var("DIVIDE.A");
        a.emit(Instruction::Divide);
    });
    a.finish()
}
