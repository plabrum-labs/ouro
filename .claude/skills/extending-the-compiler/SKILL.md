---
name: extending-the-compiler
description: How to change the Ouro compiler, runtime and shipped libraries: adding or changing a language feature, a diagnostic, codegen, a shipped .ouro library module, a macro, or the Rust escape hatch (rust.T, extern def). Use before editing anything under compiler/, runtime/, syntax/ or builtins/, and when debugging an internal compiler error or generated Rust that fails to build.
---

# Extending the compiler

Read `CLAUDE.md` (principles, tests, commands) and `crates/compiler/src/CLAUDE.md` (layout, pipeline, lowering, macros) first. To write the Ouro side, use the `writing-ouro` skill.

Principle 8 decides where code goes: a feature belongs in an Ouro library unless it can't be written in Ouro. If library code is painful to write, the fix is a better Ouro primitive, not moving the library into the compiler.

## Where things are

- A construct's code is in `crates/compiler/src/constructs/<name>/`: `parse.rs`, `check.rs`, `codegen.rs`, `fmt.rs`, `lsp.rs`, `tests.rs`. Older code that mixes constructs is in `pipeline/`. If the folder doesn't have it, `grep -rn` for the error message or the node's `Kind`.
- What the checker records for later stages is in `pipeline/sema/typed.rs`: `expr_types`, `calls` (a `CallKind` per call span: `Method`, `BoundHook`, ...), `coercions`, `loc_fns`. Names are in `typed.res.uses` (a span to a `Res`).
- Shipped Ouro modules are `library/*.ouro` at the repo root, registered in `driver/source/library.rs` `MODULES`. The `ouro_testlib*` modules are test-only.
- The runtime crate (`ouro_rt`) is `crates/runtime/src/`. The `orm` feature (handles, sessions, the `Backend` trait) is switched on when the generated Rust mentions `ouro_rt::orm::`/`sql::`, and `sqlite` (rusqlite, `library/sqlite.ouro`) or `postgres` (the `postgres` crate, `library/postgres.ouro`) when it mentions `ouro_rt::sqlite::`/`postgres::` (`driver/build/mod.rs` `runtime_features`). A driver module registers a `Backend` with `orm::try_register`.

## A feature is done when

1. its node kinds and their parts are in the schema (`crates/syntax/src/schema.rs`, then `just syntax` and `just builtins`), the parser builds them (`parse.rs`), and holes work inside `quote:` where it makes sense. Every stage reads nodes through the schema's views (`v::Expr::of(n)`, `v::DeclParts(n)`); `pipeline/tree.rs` has what is derived from a node's text;
2. the checker types it, with diagnostics that say what to write instead (`check.rs`);
3. codegen lowers it (`codegen.rs`; the lowering table is in `crates/compiler/src/CLAUDE.md`);
4. the formatter prints it (`fmt.rs`; cases in `pipeline/fmt/cases/`, `just snapshots` then review the diff);
5. the tree-sitter grammar parses it (`editors/tree-sitter-ouro/grammar.js`, then `just grammar` and commit the generated `src/`);
6. the language server hovers and navigates it (`lsp.rs`).

Then update the tables in `.claude/skills/writing-ouro/SKILL.md`.

## Dicts

`Type::Dict(K, V)` lowers to `ouro_rt::Dict<K, V>` (`crates/runtime/src/dicts.rs`: an `Rc` of entries plus a hash index; `set`/`without`/`merge` copy). It is invariant, unlike `list`. Keys are `Eq`, checked where a dict is built or used (`require_key`), not in annotations. There is no `Hash` contract: the index hashes through `Nullable::dict_hash`, which hashes primitives, tuples, lists and options, and writes nothing for records and enums (one bucket, found by `==`). A literal is a `Dict` node of `Tuple` pairs and `{k: v for ...}` is `DictComp`; both parse in `constructs/dicts/`. `dict` is a record in `library/core.ouro` over `rust.Dict[K, V]` (`record dict[K: Eq, V]`; the bound is allowed on a record over Rust in shipped modules); `Type::Dict` stays the type and takes its members from it through `Typed::decl_of`, as `list` does. `str`, `list` and the built-in functions (`print`, `len`, `sum`, `max`, `min`, `range`, `parse_int`) are core's too; the compiler keeps `Builtin` only for `replace`, `collect`, `definition`, `full_match` and the date functions. Its methods, `d[k]`, `in`, `len` and `|` are Ouro over `extern def`s; `for k in d` goes through an `Iterable[K]` implementation outside the declaration, because the method `items` is the list of pairs. Python-habit notes are in `constructs/dicts/habits.rs`. `JsonValue.Object` holds a `dict[str, JsonValue]`, and `Json` covers `dict[str, T]`.

## Unions

`Type::Union(members)` is `A | B`: records and enums plus at most one other type (a written union is checked in `lower`; a type parameter, `Self` or an instantiation may be the other). `union_of` flattens, deduplicates, sorts by declaration and lifts `None`/optional members out, so a union never holds `None`: `T | Problems` at `T = int | None` is `Optional(Union[int, Problems])`. It lowers to `ouro_rt::U2..U8` (`crates/runtime/src/unions.rs`, variant `Mi` for member `i`). A member widens to its union in `coerce`; a pattern is `Ctor::Member(i)` around the member's pattern, and `Member as m` binds the member. Unions have no fields or methods: you match first.

- **Generic layout**: generic code lays `T | Problems` out in declared order (`U2<T, Problems>`); an instance may sort or flatten differently. `needs_conv`/`conv` (`codegen/types.rs`) convert at every generic boundary with `relayout(code, from, to)`, which moves each case of one layout into the other. `Type::collapses` rejects an instance that would hold a member twice (`T = Problems`).
- **Contracts**: a hook's trait layout puts `Self` in place (`hook_layouts`); the impl wrappers relayout between it and the record's own method.
- **Narrowed capture**: in `match_stmt`, a bare `case x:` after cases that handled some members binds `union_of(the rest)` (`TPatKind::Rest`; exhaustion treats it as a wildcard; codegen relayouts the subject).
- **Inference**: `Infer::split_union` matches the non-parameter members by shape and binds a parameter member to what is left, `None` included.

## Function values

`Type::Fn` has `keys: Keys` (parameter names and `default` flags). Only the default flags take part in equality, so a lambda fits `fn(x: int) -> int`. A parameter whose key has `default` is an `Option<T>` in the closure (`fn_dyn_keys`); the value of a named `def` is built by `Gen::func_value`, which supplies the default expression for `None`. `value_type_of` (functions/check.rs) types a `def` used as a value from the expected type (`cur_hint`): it picks the default flags and instantiates a generic `def` through `Infer`, recording the instance at the name's span. Calls through a value fill `typed.value_args` (argument per parameter slot). The type syntax is a `TParam` node inside a `TFn` (`t_param` in macros).

## Contracts and operators

`x.hook(...)` on a concrete type: `ext_hook_call` (contracts/types.rs) runs before the type's own methods fail, finds a contract whose hook has that name that `t` implements outside its declaration (or shares from its base) and records `CallKind::TypeHook`, which codegen writes as `<T as Trait<args>>::f_hook(x, ..)`, as it does for operators. orm.ouro has no `bind` helper because of it; `read[T]` stays since `T.from_sql` needs a type name.

- A contract for types (it has a hook with `self`) may take type parameters. `Typed::type_impls` has what each record implements with its arguments, `param_contracts` what each generic parameter is bound to (`T: Model[K]`, with its arguments); `Checker::impl_args(t, c)` reads either. `finish_infer` infers `K` from `T`'s implementation. Codegen: the contract is a Rust trait `k_Model<K>`, and bounds and calls spell the arguments.
- `bool`, `int`, `float` and `str` are records in `library/core.ouro` over `rust.bool`/`rust.i64`/`rust.f64`/`rust.Str` (value types: `Typed::is_value_type`), erased to the Rust value; their arithmetic, conversions (`int(x)` through `ToInt`) and methods are Ouro over `extern def`s in `crates/runtime/src/arith.rs`. The compiler reaches them through `Known` rows (`typed.int()`, `typed.is_bool(t)`) for literals, conditions and patterns only. Eq, order and printing come from the Rust value; `Ord` is a core contract satisfied structurally by `Typed::is_ord` (`implements_contract` special-cases its `Known` row, as for `Display`), and a record or enum that declares it gets `PartialOrd` and the runtime `Key` from its `compare` (`ord_impls`); the `T: Ord` bound is `TypeParamInfo::ord`, lowered to `PartialOrd + Key` (`constructs/rust`: `is_eq`, `is_ord`, `is_printable`). `library/dates.ouro` is implicit like core (`DATES_FILE`, the `<dates>` module, extern defs in `ouro_rt::dates`): `Date` and `DateTime` are value types over `rust.Date`/`rust.DateTime`, like `int`. A `private` name of an implicit module is not visible to other modules.
- Operators on a left type that implements the `core` contract (`operator_contract` in `constructs/operators/check.rs`) are resolved there into `typed.operators`; a record that wraps a value calls its method directly (with the trap location), others go through the contract's trait (`operator_call`). A new operator contract is a contract in `library/core.ouro`, a row in `Known` (`pipeline/sema/known.rs`) and one in `operator_contract`. Indexing, slicing, `in` (on the right operand) and `len` use `Checker::record_operator(Known::X, span, t)`, keyed by the expression's span, and codegen `operator_call`. `Display` makes a record or enum printable (`Typed::is_printable`); codegen writes `impl ::ouro_rt::Show` calling `f_display` (`show_impl`), and an erased record that declares `display` is printed by calling it (`Gen::shown`). Python-habit errors and notes on `str` are in `constructs/strings/habits.rs`.
- A comprehension's `for` over a type that implements `Iterable[T]` (a record, or a parameter bound `C: Iterable[T]`) is recorded in `typed.iterables` and lowered to `<C as Iterable<T>>::items(c)`, a `rust.Iter[T]` (`crates/runtime/src/iter.rs`: restartable, built with `Iter::new` or `Iter::of_list`). A library record implements `items` over an `extern def` of its own module.
- `Record.field` is `field_ref` (`constructs/records/check.rs`): a `core` `Field[Record, T]`, built by codegen. A generic record's field can't be referenced yet.
- **Implementations outside the declaration**: `[T, V: C] Type[T, V] implements Contract[A]:` is a `Kind::Impl` declaration (an `ImplInfo` with `target`) whose hooks are functions; the type is its `value` part, the contract its `implements` part. `Typed::ext_matches(t, c)` binds the impl's parameters against `t` and `Checker::ext_impl` also checks their bounds; `implements_contract` and `impl_args` consult them. `check_coherence` is the orphan and duplicate rule. Codegen (`ext_impl_decl`): each hook a generic function `j_ext<N>_<hook>` and a Rust `impl k_C<args> for <rust type>` forwarding to it. Codegen converts each hook between the implementation's layout and the trait's (`hook_layouts`, inside the `Ok` of a raising hook), as for records. Default hooks are copied into records and enums only, so an outside implementation writes every hook (`json.ouro`'s use `encode_via`/`decode_via`). Hooks are reached through bounds and operators, not as methods of a concrete type (`x.sql_value()` on an `int` isn't resolved; call a generic helper `[T: SqlValue]`). A `record R(Base) implements C` that writes none of `C`'s hooks shares `Base`'s implementation (`Typed::delegates`); no Rust impl is emitted for it, as it would clash with the base's.
- A generic record's field defaults are written as functions of its `impl` (`r_Bag::<i64>::__default_v_items()` at the construction), since their types can name its parameters.
- A record's type parameters may be unused by its fields (the struct holds a `PhantomData`, `marker_params`); the constructor infers them from the expected type (`Infer::seed`, which also accepts a hint that is the parameter itself, for `Condition(...)` inside `Condition[T]`'s methods). Methods on generic records are allowed.

## Tests

Unit tests only, in the `tests.rs` of the folder whose code they test. One test per rule. Assert the exact message, type or text. Before keeping a test, break the code and watch the test fail. Never build or run an Ouro program from a test. The full rules are in `CLAUDE.md`.

Useful shapes:

- **Errors of an in-memory project** (needed for imports and shipped modules): build a `ProjectSpec` with one `/proj/main.ouro`, a `read` closure over a `HashMap`, and call `crate::check_project` or `crate::analyze_project`. Copy from `constructs/models/tests.rs`.
- **Single-file errors** without the module graph: `pipeline::sema::checker::tests::diags(src)`.
- **Generated Rust**: `analyze_project`, then `crate::pipeline::codegen::generate(&a.program.tree, &a.typed, &map)`, and assert on a substring (`constructs/lending/tests.rs`).
- **Break-it check**: back up a file, change one line with `sed`, run `just test <name>`, restore it.

`just test [filter]` while working, `just ci` before committing, and after a codegen or runtime change `just run` a small program in the scratchpad that uses it. Run `just fix` if lint fails on formatting.

## Debugging

- **Internal compiler error**: `OURO_ICE_DETAILS=1 RUST_BACKTRACE=1 cargo run -q -p ouro -- run file.ouro` shows the panic location.
- **"Generated code failed to build"**: the rustc errors are in `.ouro/build/<name>_<hash>/build.log` next to the program, and the generated code is in `src/main.rs` beside it.
- To try something, write a small program in the scratchpad and `just run` it. There's no command that prints a macro's expansion. Debug a macro by returning `error(node, "DEBUG " + ...)` with what you want to see, then restore it.

## Shipped library modules and the escape hatch

- `rust.T` types are only allowed in shipped modules. Each one must be in `NAMES` (`constructs/rust/mod.rs`) and exported by `crates/runtime/src/rust.rs`. An opaque runtime type is an alias of `rust::Opaque<Payload>`, which gets `Nullable` from one blanket impl, so a new one needs no impl (see `crates/runtime/src/orm_glue.rs`).
- `extern def f(x: str) -> Database` (shipped modules only, no body, can't raise or lend) declares `ouro_rt::<module>::f`, where the module is the file's name (`orm.ouro` is `ouro_rt::orm`, `core` is `ouro_rt::core`). Codegen writes one Rust wrapper with the declared types, so arguments are typed (`[]` too) and a signature mismatch with the runtime function is one rustc error at the wrapper, not at each call.
- Arguments are Ouro's own representations: `str` is `Str` (`Rc<str>`), `list[T]` is `List<T>`, a `record X(base)` is its base. Write runtime glue to take `Str`/`List`, not `String`/`Vec`.
- A runtime function whose name ends in `_at` takes a trailing `&Loc`. Every Ouro function that reaches it gets a hidden `__loc` parameter (`typed.loc_fns`). Callers pass their own location, or `__loc` if they have one. That covers functions, methods, properties and lenders, but not function values or contract hooks. A generic return type is fine for a function that never returns (`-> !` in Rust).
- After editing a shipped module that has macros, run `just builtins` (it reruns until `crates/builtins/src/generated.rs` stops changing), then `just test`. A unit test fails when the file is stale.

## Writing macros (shipped or user)

What a macro gets is described in `library/macros.ouro`: `Use` (`name`, `word`, `on`, `args`, `params`, `settings`, `functions`, `fields`, `returns`, `body`, `syntax`; a field is a `FieldDef`), `definition(name)`, `collect(target, item)` and `error(node, msg)`. A `Definition` has `implements`, `arguments("Model")` (the type arguments of one implemented contract), `wraps("int")`, `static_value("table")` (the `e` of `def table(): return e`), `use` (the macro use that produced the name, as written, so one macro reads another's arguments instead of emitting companion declarations), and a `FieldDef` has `declaration()`, the `Definition` its type names (`bare(t)` is `x` of `x | None`); all read syntax in the expand stage. Build code with `quote: expr` (one line, an expression) or, for several lines, `quote name:` and a block (a statement shaped like `def`; then use `name`), using `{x}` and `{..xs}` holes. `Syntax.fresh(name)` is one hygienic local usable across several quotes; `Def.renamed`, `with_returns`, `with_body` and `Syntax.dotted("a.b")` rebuild declarations and names, so a macro never builds a node by hand. A macro doesn't check types: it generates the real code and wraps an expression in `Syntax.blame(e, at=node, note=...)` so the checker's error lands on the user's `node`. Read `orm.ouro` and `deps.ouro` for working macros, and `macros.ouro` (the `show`, `eq` and `json` derives) for the older hand-built style.

- **`Model[{x}]` in an expression quote is a type with arguments** where a type goes (`implements=[quote: Model[{id_name}]]`).
- **Holes go anywhere a declaration has something to fill**: names (`def {n}()`, `record {n}`, `property {n}(self)`, `{n}: T = v` fields, `{n} = v` constants, `f({k}=v)`), parameter lists (`def f(self, {..ps})`), types, bases, `implements {..cs}`, a lone `{..members}` line in a record body or in a quote's declarations, and arguments (`f({..args})`). A hole of the wrong kind is an error at the hole.
- **A `quote name:` block is declarations when its first line is a keyword declaration, or `{n} = v` or `{n}: T`**; a block of fields and methods without a keyword first line starts with a hole-named field. A lone `{x}` first line is a statement. In a declarations block, `name: T` lines are fields, and `name = v` a constant.
- **Builders instead of slot lists**: `Syntax.name(text)` (a name as the user's module sees it: use it for the use's own names), `Syntax.str(text)`, `Syntax.call(f, args, kwargs=[])`, `Syntax.dotted("a.b")`, `Syntax.fresh(name)` (a new local name; bind it with `{v} = ...` in one quote and read it in another), `optional(t)`, `use.as_def()` and `def.with_params(ps)`, `.renamed(name)`, `.with_returns(t)`, `.with_body(stmts)`, `use.as_record(members=..., implements=...)`. A `Param`, `Setting` or `let` line of a use spliced into a call becomes the keyword argument `name=value`. To read a part, use `part(n, CALL_FUNC)` with the position constants `just syntax` writes into `macros.ouro` from `crates/syntax/src/schema.rs`. Names are `Name` children (`name_of(d)`, `type_name(t)`), not a node's text.
- **Names**: text in a `quote:` means the macro's module; nodes taken from the use and `Syntax.name(...)` mean the user's. Names a quote declares at the top level or as members keep their names and are public (`private def` hides one); locals it binds are renamed. The outermost expression an expression macro returns reports its errors and traps at the use.
- **`definition()` wants a `Kind.Name` node**, not a type node (`Kind.TName`). It reads imported modules and the current module (expression macros in function bodies see the module's expanded declarations). A use that reads a later declaration in its own module waits until that one is expanded.
- **`collect(target, item)`**: the item is spliced into the target value's module, so it can't name the user's types. Collect plain data (strings).
- **A quote of one declaration is that node, of several a `decls` node**: `.children` of the first is the declaration's parts, so wrap a single one in a list instead.
- **Errors in macro-made code are hidden when the program has errors of its own** (`drop_derived_cascades`). Test each error case on its own.
- **Ouro has `", ".join`, `range`, `x in xs`, slices, `enumerate`/`zip` and list patterns** (`case [first, *rest]`). Check the `writing-ouro` built-ins before hand-writing a helper.

When one of these is fixed (see the primitives plan), delete it here in the same change.
