mod common;

use zenkit_rs_core::Error;
use zenkit_rs_daedalus::DataType;
use zenkit_rs_daedalus::Instruction;
use zenkit_rs_daedalus::Script;
use zenkit_rs_daedalus::SymbolKind;

#[test]
fn writes_and_reads_back_a_script() {
    let script = common::sample();
    let bytes = script.to_bytes().unwrap();
    let read = Script::from_bytes(&bytes).unwrap();
    assert_eq!(read, script);
    assert_eq!(read.to_bytes().unwrap(), bytes);
}

#[test]
fn sorts_the_name_table_with_generated_names_last() {
    let script = common::sample();
    let bytes = script.to_bytes().unwrap();
    let count = u32::from_le_bytes(bytes[1..5].try_into().unwrap()) as usize;
    let sorted: Vec<&str> = (0..count)
        .map(|i| u32::from_le_bytes(bytes[5 + i * 4..9 + i * 4].try_into().unwrap()))
        .map(|index| script.symbols[index as usize].name.as_str())
        .collect();

    assert_eq!(sorted.len(), script.symbols.len());
    assert_eq!(sorted[..3], ["ADD", "ADD.A", "ADD.B"]);
    assert!(sorted.last().unwrap().starts_with('$'));
    assert!(sorted.windows(2).all(|w| w[0] < w[1] || w[1].starts_with('$')));
}

#[test]
fn finds_symbols() {
    let script = common::sample();
    let npc = script.index_of("c_npc").unwrap();
    assert_eq!(script.symbol(npc).unwrap().name, "C_NPC");
    assert_eq!(script.find("C_NPC.NAME").unwrap().parent, Some(npc));
    assert!(script.find("NOT_THERE").is_none());

    let members: Vec<&str> =
        script.members(npc).map(|i| script.symbols[i as usize].name.as_str()).collect();
    assert_eq!(members, ["C_NPC.NAME", "C_NPC.ATTRIBUTE", "C_NPC.SPEED", "C_NPC.ROUTINE"]);
    assert_eq!(
        script.symbol(npc).unwrap().kind,
        SymbolKind::Class { members: 4, size: 20, offset: 0 }
    );

    let instances: Vec<&str> =
        script.instances_of(npc).map(|i| script.symbols[i as usize].name.as_str()).collect();
    assert_eq!(instances, ["BOB", "ALICE"], "the variables SELF and OTHER are not instances");
    let bob = script.index_of("BOB").unwrap();
    assert_eq!(script.class_of(bob), Some(npc));
    assert_eq!(
        script.index_at_address(0),
        script.index_of("NPC_DEFAULT"),
        "instance variables like SELF have no code, though their address is 0 too"
    );
}

#[test]
fn finds_functions_and_their_parameters() {
    let script = common::sample();
    let add = script.index_of("ADD").unwrap();
    let names: Vec<&str> = script.parameters(add).iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["ADD.A", "ADD.B"]);
    assert_eq!(script.locals(add), add + 1..add + 3);
    assert!(script.parameters(script.index_of("COUNTER").unwrap()).is_empty());

    let symbol = script.symbol(add).unwrap();
    assert!(symbol.has_return() && symbol.is_const() && !symbol.is_external());
    let address = symbol.kind.address().unwrap();
    assert_eq!(script.index_at_address(address), Some(add));

    let print = script.find("PRINT").unwrap();
    assert!(print.is_external());
    assert_eq!(print.kind.data_type(), DataType::Function);
}

#[test]
fn disassembles_the_code() {
    let script = common::sample();
    let all: Vec<(u32, Instruction)> = script.instructions().map(Result::unwrap).collect();
    let end = all.last().map(|&(address, i)| address + i.size()).unwrap();
    assert_eq!(end as usize, script.code.len());

    let fact = script.find("FACT").unwrap().kind.address().unwrap();
    let body: Vec<String> = (all.iter())
        .skip_while(|&&(address, _)| address != fact)
        .take(4)
        .map(|(_, i)| i.to_string())
        .collect();
    let n = script.index_of("FACT.N").unwrap();
    assert_eq!(body, [format!("pushv {n}"), "movi".into(), "pushi 1".into(), format!("pushv {n}")]);
}

#[test]
fn stops_disassembling_at_bad_code() {
    let script = Script { code: vec![60, 99, 60], ..Script::default() };
    let all: Vec<_> = script.instructions().collect();
    assert_eq!(all.len(), 2);
    assert!(matches!(all[0], Ok((0, Instruction::Return))));
    assert!(all[1].is_err());
}

#[test]
fn cut_off_scripts_fail() {
    let bytes = common::sample().to_bytes().unwrap();
    for len in [0, 3, 40, bytes.len() / 2, bytes.len() - 1] {
        let err = Script::from_bytes(&bytes[..len]).unwrap_err();
        assert!(matches!(err.root(), Error::UnexpectedEof { .. }), "{len}: {}", err.report());
    }
}

#[test]
fn refuses_what_cannot_be_stored() {
    let mut script = common::sample();
    script.symbols[0].name = "Ж".into();
    assert!(script.to_bytes().is_err());

    let mut script = common::sample();
    script.symbols[0].name = "TWO\nLINES".into();
    assert!(script.to_bytes().is_err());

    let mut script = common::sample();
    script.symbols.push(zenkit_rs_daedalus::Symbol::new("BIG", SymbolKind::Int(vec![0; 4096])));
    assert!(script.to_bytes().is_err());
}
