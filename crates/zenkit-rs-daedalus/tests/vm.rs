mod common;

use std::cell::RefCell;
use std::rc::Rc;

use zenkit_rs_daedalus::vm;
use zenkit_rs_daedalus::vm::Error;
use zenkit_rs_daedalus::vm::Field;
use zenkit_rs_daedalus::vm::InstanceId;
use zenkit_rs_daedalus::vm::Vm;

fn machine() -> Vm {
    Vm::new(common::sample())
}

#[test]
fn fills_instances_in_through_their_prototype() {
    let mut vm = machine();
    let bob = vm.init_instance("BOB").unwrap();
    let name = vm.member("C_NPC.NAME").unwrap();
    let attribute = vm.member("C_NPC.ATTRIBUTE").unwrap();
    let speed = vm.member("C_NPC.SPEED").unwrap();
    let routine = vm.member("C_NPC.ROUTINE").unwrap();

    let instance = vm.instance(bob).unwrap();
    assert_eq!(instance.string(name, 0).unwrap(), "Bob");
    assert_eq!(instance.int(attribute, 0).unwrap(), 10, "set by the prototype");
    assert_eq!(instance.int(attribute, 1).unwrap(), 42);
    assert_eq!(instance.float(speed, 0).unwrap(), 1.5);
    let rtn_bob = vm.index_of("RTN_BOB").unwrap();
    assert_eq!(instance.int(routine, 0).unwrap(), rtn_bob as i32);
    assert_eq!(vm.resolve_function(rtn_bob as i32), Some(rtn_bob));
    assert_eq!(instance.symbol(), vm.index_of("BOB"));

    assert_eq!(vm.instance_of("BOB").unwrap(), Some(bob));
    assert_eq!(vm.instance_of("SELF").unwrap(), None, "SELF is put back after the code ran");
    assert_eq!(vm.current_instance(), None);
    assert!(vm.stack().is_empty());
}

#[test]
fn instances_without_a_prototype_start_empty() {
    let mut vm = machine();
    let alice = vm.init_instance("alice").unwrap();
    let instance = vm.instance(alice).unwrap();
    assert_eq!(
        instance.fields(),
        [
            Field::String("Alice".into()),
            Field::Int(0),
            Field::Int(0),
            Field::Float(0.0),
            Field::Int(0)
        ]
    );
    let attribute = vm.member("C_NPC.ATTRIBUTE").unwrap();
    assert!(matches!(instance.int(attribute, 2), Err(Error::OutOfBounds { .. })));
    assert!(vm.init_instance("ADD").is_err());
}

#[test]
fn calls_functions_with_arguments() {
    let mut vm = machine();
    assert_eq!(vm.call::<i32, _>("ADD", (3, 4)).unwrap(), 7);
    assert_eq!(vm.call::<i32, _>("TWICE", (21,)).unwrap(), 42);
    vm.call::<(), _>("ADD", (1, 2)).unwrap();
    assert!(vm.stack().is_empty(), "a dropped return value leaves nothing behind");

    let bob = vm.init_instance("BOB").unwrap();
    assert_eq!(vm.call::<String, _>("NAME_OF", (bob,)).unwrap(), "Bob");

    let err = vm.call::<i32, _>("ADD", (3,)).unwrap_err();
    assert_eq!(err.to_string(), "ADD takes 2 parameters, not 1");
    let err = vm.call::<f32, _>("ADD", (3, 4)).unwrap_err();
    assert_eq!(err.to_string(), "ADD returns int");
    let err = vm.call::<i32, _>("ADD", ("three", 4)).unwrap_err();
    assert_eq!(err.to_string(), "ADD parameter 1 (ADD.A) is int");
    assert!(matches!(vm.call::<(), _>("COUNTER", ()), Err(Error::WrongKind { .. })));
}

#[test]
fn recursion_keeps_the_callers_variables_only_when_enabled() {
    let mut vm = machine();
    assert_eq!(
        vm.call::<i32, _>("FACT", (5,)).unwrap(),
        1,
        "like the engine, every call shares FACT.N"
    );
    vm.enable_recursion("FACT").unwrap();
    assert_eq!(vm.call::<i32, _>("FACT", (5,)).unwrap(), 120);
    assert_eq!(vm.int("FACT.N", 0).unwrap(), 5, "the outermost call's value stays");
}

#[test]
fn hands_externals_to_rust() {
    let mut vm = machine();
    let printed = Rc::new(RefCell::new(Vec::new()));
    let said = Rc::new(RefCell::new(Vec::new()));
    {
        let printed = printed.clone();
        vm.register_external("print", move |_: &mut Vm, text: String| {
            printed.borrow_mut().push(text)
        })
        .unwrap();
    }
    vm.register_external("RAND", |_: &mut Vm, max: i32| max - 1).unwrap();
    {
        let said = said.clone();
        vm.register_external("NPC_SAY", move |_: &mut Vm, who: InstanceId, text: String| {
            said.borrow_mut().push((who, text));
        })
        .unwrap();
    }
    vm.register_external("NOT_IN_THIS_SCRIPT", |_: &mut Vm| {}).unwrap();

    let bob = vm.init_instance("BOB").unwrap();
    vm.set_instance_of("SELF", Some(bob)).unwrap();
    vm.call::<(), _>("MAIN", ()).unwrap();
    vm.call::<(), _>("MAIN", ()).unwrap();

    assert_eq!(*printed.borrow(), ["Hello\nthere", "Hello\nthere"]);
    assert_eq!(*said.borrow(), [(bob, "Hi".to_owned()), (bob, "Hi".to_owned())]);
    assert_eq!(vm.int("COUNTER", 0).unwrap(), 18);
    assert_eq!(vm.call::<i32, _>("RAND", (100,)).unwrap(), 99, "externals can be called too");
    assert!(vm.stack().is_empty());
}

#[test]
fn checks_externals_against_their_declaration() {
    let mut vm = machine();
    let err = vm.register_external("RAND", |_: &mut Vm, max: f32| max as i32).unwrap_err();
    assert_eq!(err.to_string(), "RAND parameter 1 (RAND.MAX) is int");
    let err = vm.register_external("RAND", |_: &mut Vm, _: i32| {}).unwrap_err();
    assert_eq!(err.to_string(), "RAND returns int");
    let err = vm.register_external("PRINT", |_: &mut Vm| {}).unwrap_err();
    assert_eq!(err.to_string(), "PRINT takes 1 parameters, not 0");
    assert!(vm.register_external("ADD", |_: &mut Vm, a: i32, b: i32| a + b).is_err());
}

#[test]
fn missing_externals_fail_unless_a_default_handles_them() {
    let mut vm = machine();
    vm.register_external("PRINT", |_: &mut Vm, _: String| {}).unwrap();
    let err = vm.call::<(), _>("MAIN", ()).unwrap_err();
    assert!(matches!(err.root(), Error::MissingExternal(name) if name == "RAND"));
    assert!(err.to_string().starts_with("in MAIN at 0x"), "{err}");
    assert!(vm.stack().is_empty(), "a failed call cleans up after itself");

    let missing = Rc::new(RefCell::new(Vec::new()));
    let seen = missing.clone();
    vm.set_default_external(move |vm, symbol| {
        seen.borrow_mut().push(vm.symbol(symbol).unwrap().name.clone());
        Ok(())
    });
    vm.call::<(), _>("MAIN", ()).unwrap();
    assert_eq!(*missing.borrow(), ["RAND", "NPC_SAY"]);
    assert_eq!(vm.int("COUNTER", 0).unwrap(), 0, "a missing external returns 0");
    assert!(vm.stack().is_empty());
}

#[test]
fn externals_can_fail_and_call_back_into_the_script() {
    let mut vm = machine();
    vm.register_external("RAND", |vm: &mut Vm, max: i32| vm.call::<i32, _>("ADD", (max, 1)))
        .unwrap();
    vm.register_external("PRINT", |_: &mut Vm, text: String| -> vm::Result<()> {
        Err(Error::external(format!("cannot print {text:?}")))
    })
    .unwrap();
    vm.set_default_external(|_, _| Ok(()));

    let err = vm.call::<(), _>("MAIN", ()).unwrap_err();
    assert_eq!(err.root().to_string(), "cannot print \"Hello\\nthere\"");

    vm.register_external("PRINT", |_: &mut Vm, _: String| {}).unwrap();
    vm.call::<(), _>("MAIN", ()).unwrap();
    assert_eq!(vm.int("COUNTER", 0).unwrap(), 11);
}

#[test]
fn overrides_replace_script_functions() {
    let mut vm = machine();
    vm.override_function("ADD", |_: &mut Vm, a: i32, b: i32| a * b).unwrap();
    assert_eq!(vm.call::<i32, _>("ADD", (3, 4)).unwrap(), 12);
    assert_eq!(vm.call::<i32, _>("TWICE", (5,)).unwrap(), 25, "calls from the script too");
    assert!(vm.override_function("PRINT", |_: &mut Vm, _: String| {}).is_err());
    assert!(vm.stack().is_empty());
}

#[test]
fn constants_can_be_protected() {
    let mut vm = machine();
    vm.options.protect_constants = true;
    let err = vm.call::<(), _>("CLOBBER", ()).unwrap_err();
    assert!(matches!(err.root(), Error::Constant(name) if name == "ATR_HITPOINTS"));
    assert_eq!(vm.int("ATR_HITPOINTS", 0).unwrap(), 0);

    vm.options.protect_constants = false;
    vm.call::<(), _>("CLOBBER", ()).unwrap();
    assert_eq!(vm.int("ATR_HITPOINTS", 0).unwrap(), 5, "the engine lets scripts change them");

    vm.set_int("ATR_HITPOINTS", 0, 7).unwrap();
    assert_eq!(vm.int("atr_hitpoints", 0).unwrap(), 7, "the host may set constants");
    assert_eq!(vm.string("GREETING", 0).unwrap(), "Hello\nthere");
    assert_eq!(vm.float("PI", 0).unwrap(), 3.25);
}

#[test]
fn errors_say_where_they_happened_and_handlers_can_go_on() {
    let mut vm = machine();
    let err = vm.call::<i32, _>("DIVIDE", (1, 0)).unwrap_err();
    assert!(matches!(err.root(), Error::DivisionByZero));
    let address = vm.script().find("DIVIDE").unwrap().kind.address().unwrap();
    assert_eq!(err.to_string(), format!("in DIVIDE at {:#x}", address + 22));
    assert_eq!(vm.call::<i32, _>("DIVIDE", (12, 4)).unwrap(), 3, "the machine still works");

    vm.set_error_handler(vm::lenient);
    assert_eq!(vm.call::<i32, _>("DIVIDE", (1, 0)).unwrap(), 0);
    assert!(vm.stack().is_empty());
}

#[test]
fn members_need_an_instance_unless_allowed() {
    let mut vm = machine();
    let err = vm.call::<String, _>("NAME_OF", (None::<InstanceId>,)).unwrap_err();
    assert!(matches!(err.root(), Error::NoInstance(name) if name == "C_NPC.NAME"));

    vm.options.allow_null_instance_access = true;
    assert_eq!(vm.call::<String, _>("NAME_OF", (None::<InstanceId>,)).unwrap(), "");
}

#[test]
fn removed_instances_are_reported() {
    let mut vm = machine();
    let bob = vm.init_instance("BOB").unwrap();
    assert!(vm.remove_instance(bob).is_some());
    assert!(vm.instance(bob).is_none());
    let err = vm.call::<String, _>("NAME_OF", (bob,)).unwrap_err();
    assert!(matches!(err.root(), Error::Removed(id) if *id == bob));

    let fresh = vm.new_instance("C_NPC").unwrap();
    assert_ne!(fresh, bob, "handles are not reused");
    assert_eq!(vm.call::<String, _>("NAME_OF", (fresh,)).unwrap(), "");
    assert_eq!(vm.instances().count(), 1);
}

#[test]
fn the_host_can_change_instances() {
    let mut vm = machine();
    let bob = vm.init_instance("BOB").unwrap();
    let name = vm.member("C_NPC.NAME").unwrap();
    vm.instance_mut(bob).unwrap().set_string(name, 0, "Robert").unwrap();
    assert_eq!(vm.call::<String, _>("NAME_OF", (bob,)).unwrap(), "Robert");
    assert!(vm.member("ADD").is_err());
}
