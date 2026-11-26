//! Parser behaviour that the golden files cannot express — input forms that
//! are accepted but normalized away, and the structures the parser is supposed
//! to build.

use qed_ir::exp::{BinOp, Const, Exp};
use qed_ir::instr::Instr;
use qed_ir::name::PvarKind;
use qed_ir::{Language, Terminator, Ty};

fn parse(source: &str) -> qed_ir::Module {
    qed_textual::parse_module(source).unwrap_or_else(|e| panic!("{e}\n--- source ---\n{source}"))
}

/// Wrap `body` in a procedure so tests can be written as bare instructions.
fn in_proc(body: &str) -> qed_ir::Module {
    parse(&format!("define f(&a : i32) : i32 {{\n  #entry:\n{body}\n}}\n"))
}

fn first_instr(module: &qed_ir::Module) -> Instr {
    module.procedures[0].node(qed_ir::NodeId(0)).instrs[0].clone()
}

#[test]
fn hex_literals_normalize_to_decimal() {
    let module = in_proc("    store &a <- 0x1f : i32\n    ret 0");
    let printed = qed_textual::print_module(&module);
    assert!(printed.contains("store &a <- 31 : i32"), "{printed}");
}

#[test]
fn layout_is_not_significant() {
    let dense = parse("define f()   :   i32{#e:ret 1}");
    let spaced = parse("define f() : i32 {\n  #e:\n    ret 1\n}\n");
    assert_eq!(dense, spaced);
}

#[test]
fn comments_are_ignored() {
    let module = parse(
        ".language = c // trailing\n\
         // a whole line\n\
         define f() : i32 {\n  #e: // here too\n    ret 1\n}\n",
    );
    assert_eq!(module.procedures.len(), 1);
}

#[test]
fn a_variable_resolves_to_the_kind_it_was_declared_with() {
    let module = parse(
        "define f(&formal : i32) : i32 {\n\
         \x20 local &loc : i32;\n\
         \x20 capture &cap : i32;\n\
         \x20 #e:\n\
         \x20   %n0 = load &formal : i32\n\
         \x20   %n1 = load &loc : i32\n\
         \x20   %n2 = load &cap : i32\n\
         \x20   %n3 = load @glob : i32\n\
         \x20   ret %n0\n}\n",
    );
    let node = module.procedures[0].node(qed_ir::NodeId(0));
    let kinds: Vec<PvarKind> = node
        .instrs
        .iter()
        .filter_map(|instr| match instr {
            Instr::Load {
                exp: Exp::Lvar(pvar),
                ..
            } => Some(pvar.kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            PvarKind::Formal,
            PvarKind::Local,
            PvarKind::Captured,
            PvarKind::Global
        ]
    );
}

#[test]
fn operator_precedence_matches_c() {
    let module = in_proc("    store &a <- 1 + 2 * 3 : i32\n    ret 0");
    let Instr::Store { rhs, .. } = first_instr(&module) else {
        panic!("expected a store");
    };
    let Exp::BinOp(BinOp::Add, lhs, rhs) = rhs else {
        panic!("`+` should be the outermost operator, got {rhs:?}");
    };
    assert_eq!(*lhs, Exp::int(1));
    assert!(matches!(*rhs, Exp::BinOp(BinOp::Mul, _, _)));
}

#[test]
fn redundant_parentheses_are_dropped_by_the_printer() {
    let module = in_proc("    store &a <- ((1) + (2 * 3)) : i32\n    ret 0");
    let printed = qed_textual::print_module(&module);
    assert!(printed.contains("store &a <- 1 + 2 * 3 : i32"), "{printed}");
}

#[test]
fn a_cast_is_distinguished_from_a_parenthesized_expression() {
    let module = in_proc("    store &a <- (i64) 1 : i64\n    ret 0");
    let Instr::Store { rhs, .. } = first_instr(&module) else {
        panic!("expected a store");
    };
    assert!(matches!(rhs, Exp::Cast(ty, _) if ty == Ty::i64()));

    let module = in_proc("    store &a <- (1) : i32\n    ret 0");
    let Instr::Store { rhs, .. } = first_instr(&module) else {
        panic!("expected a store");
    };
    assert_eq!(rhs, Exp::int(1));
}

#[test]
fn a_direct_callee_is_a_procedure_constant() {
    let module = in_proc("    %n0 = call helper(1 : i32) : i32\n    ret %n0");
    let Instr::Call { callee, .. } = first_instr(&module) else {
        panic!("expected a call");
    };
    let Exp::Const(Const::Fun(name)) = callee else {
        panic!("a direct callee should be a procedure constant, got {callee:?}");
    };
    assert_eq!(name.to_string(), "helper");
}

#[test]
fn successors_come_from_the_terminator() {
    let module = parse(
        "define f() : void {\n\
         \x20 #e:\n    jmp #a, #b\n\
         \x20 #a:\n    ret\n\
         \x20 #b:\n    ret\n}\n",
    );
    let proc = &module.procedures[0];
    let entry = proc.node(proc.start());
    assert_eq!(entry.succs(), vec![qed_ir::NodeId(1), qed_ir::NodeId(2)]);
    assert!(matches!(entry.terminator, Terminator::Jump(ref t) if t.len() == 2));
    assert_eq!(proc.preds()[1], vec![qed_ir::NodeId(0)]);
    assert_eq!(proc.exits(), vec![qed_ir::NodeId(1), qed_ir::NodeId(2)]);
}

#[test]
fn exceptional_successors_are_separate_from_normal_ones() {
    let module = parse(
        "define f() : void {\n\
         \x20 #e unwind #h:\n    ret\n\
         \x20 #h:\n    catch_entry\n    ret\n}\n",
    );
    let proc = &module.procedures[0];
    let entry = proc.node(proc.start());
    assert!(entry.succs().is_empty());
    assert_eq!(entry.exn_succs, vec![qed_ir::NodeId(1)]);
    assert_eq!(proc.exn_preds()[1], vec![qed_ir::NodeId(0)]);
}

#[test]
fn a_struct_field_resolves_through_its_supertypes() {
    let module = parse(
        ".language = cpp\n\
         type Base {\n  tag : i32;\n}\n\
         type Derived : Base {\n  extra : i64;\n}\n",
    );
    let derived = qed_ir::TypeName::new("Derived");
    let tag = qed_ir::Fieldname::new("tag");
    assert_eq!(module.tenv.field_ty(derived, tag), Some(Ty::i32()));
    assert_eq!(
        module.tenv.supers_closure(derived),
        vec![derived, qed_ir::TypeName::new("Base")]
    );
}

#[test]
fn the_source_language_directive_is_read() {
    assert_eq!(parse(".language = cpp\n").language, Language::Cpp);
    assert_eq!(
        parse(".language = c\n.source = \"a/b.c\"\n")
            .source_file
            .map(|s| s.as_str()),
        Some("a/b.c")
    );
}

// ----------------------------------------------------------- global constants

fn constants(sources: &[&str]) -> Vec<(String, i128)> {
    let modules: Vec<_> = sources
        .iter()
        .map(|s| qed_textual::parse_module(s).unwrap_or_else(|e| panic!("{e}\n{s}")))
        .collect();
    let mut out: Vec<_> = qed_ir::global_constants(&modules)
        .into_iter()
        .map(|(pvar, value)| (pvar.name.as_str().to_string(), value))
        .collect();
    out.sort();
    out
}

#[test]
fn a_const_global_with_an_initializer_is_a_constant() {
    let found = constants(&["global const @a : i32 = 5\nglobal @b : i32 = 6\nglobal const @c : i32"]);
    assert_eq!(found, [("a".to_string(), 5)]);
}

#[test]
fn an_extern_const_takes_its_value_from_the_module_that_defines_it() {
    let header = "global const @flag : i32";
    let definition = "global const @flag : i32 = 1";
    assert_eq!(constants(&[header, definition]), [("flag".to_string(), 1)]);
}

#[test]
fn a_static_nothing_writes_is_a_constant() {
    let source = "\
global static @on : i32 = 1
define f() : i32 {
  #entry [start]:
    %n0 = load @on : i32
    ret %n0
}";
    assert_eq!(constants(&[source]), [("on".to_string(), 1)]);
}

#[test]
fn a_static_that_is_stored_to_is_not() {
    let source = "\
global static @on : i32 = 1
define f() : void {
  #entry [start]:
    store @on <- 0 : i32
    ret
}";
    assert!(constants(&[source]).is_empty());
}

#[test]
fn a_static_whose_address_is_passed_on_is_not() {
    let source = "\
global static @on : i32 = 1
define f() : void {
  #entry [start]:
    call set(@on : *i32) : void
    ret
}";
    assert!(constants(&[source]).is_empty());
}

#[test]
fn a_non_static_global_is_not_a_constant_however_it_is_used() {
    // Another translation unit may write it.
    let source = "\
global @on : i32 = 1
define f() : i32 {
  #entry [start]:
    %n0 = load @on : i32
    ret %n0
}";
    assert!(constants(&[source]).is_empty());
}

#[test]
fn two_units_with_their_own_static_of_one_name_leave_it_out() {
    let a = "global static const @limit : i32 = 1";
    let b = "global static const @limit : i32 = 2";
    assert!(constants(&[a, b]).is_empty());
}

#[test]
fn two_units_with_a_static_constant_of_one_value_keep_it() {
    // Two objects, one answer: whichever a procedure reads, the value is 1.
    // Juliet compiles hundreds of units that each define `STATIC_CONST_TRUE`.
    let a = "global static const @limit : i32 = 1";
    assert_eq!(constants(&[a, a]).len(), 1);
}

#[test]
fn a_static_constant_beside_a_unit_that_can_change_it_is_left_out() {
    let fixed = "global static const @limit : i32 = 1";
    let written = "\
global static @limit : i32 = 1
define f() : void {
  #entry [start]:
    store @limit <- 2 : i32
    ret
}";
    assert!(constants(&[fixed, written]).is_empty());
    // An `extern` declaration elsewhere is a different object we know nothing of.
    assert!(constants(&[fixed, "global @limit : i32"]).is_empty());
}

fn whole_program_constants(sources: &[&str]) -> Vec<(String, i128)> {
    let modules: Vec<_> = sources
        .iter()
        .map(|s| qed_textual::parse_module(s).unwrap_or_else(|e| panic!("{e}\n{s}")))
        .collect();
    let mut out: Vec<_> = qed_ir::global_constants_in(&modules, true)
        .into_iter()
        .map(|(pvar, value)| (pvar.name.as_str().to_string(), value))
        .collect();
    out.sort();
    out
}

#[test]
fn a_whole_program_reads_an_external_global_nothing_writes() {
    // Juliet's `int globalTrue = 1;`. Not a constant by itself, since another
    // unit could write it; one the program's own code never writes, under the
    // assumption that the program is all there is.
    let reader = "\
global @flag : i32 = 1
define f() : i32 {
  #entry [start]:
    %n0 = load @flag : i32
    ret %n0
}";
    assert!(constants(&[reader]).is_empty());
    assert_eq!(whole_program_constants(&[reader]), [("flag".to_string(), 1)]);
}

#[test]
fn a_write_in_another_unit_defeats_it() {
    let defines = "global @flag : i32 = 1";
    let writes = "\
global @flag : i32
define set() : void {
  #entry [start]:
    store @flag <- 0 : i32
    ret
}";
    assert!(whole_program_constants(&[defines, writes]).is_empty());
    // And an address handed to anything may be written through.
    let escapes = "\
global @flag : i32
declare poke(&p : *i32) : void
define f() : void {
  #entry [start]:
    call poke(@flag : *i32) : void
    ret
}";
    assert!(whole_program_constants(&[defines, escapes]).is_empty());
}
