//! Declaration info: what the checker records about each type, function,
//! contract and implementation.

use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::resolve::FuncId;
use crate::pipeline::sema::types::{DefId, Type, TypeParamId};

/// A parameter in a known signature.
#[derive(Clone, Debug)]
pub struct ParamSig {
    pub name: String,
    /// The parameter's name in its declaration; `None` for built-ins.
    pub span: Option<Span>,
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub struct FuncSig {
    pub params: Vec<ParamSig>,
    pub ret: Type,
    /// `-> T lends`: the function lends its result to a `with` block.
    pub lends: bool,
    /// The generic parameters (`def f[T](...)`), empty for most functions.
    pub tparams: Vec<TypeParamInfo>,
    /// The error types the function can raise (`raises A | B`), with the
    /// span of each type in the clause and of the whole clause.
    pub raises: Vec<Type>,
    pub raises_spans: Vec<Span>,
    pub raises_span: Option<Span>,
    /// A posting hook that left its signature out: the contract's set.
    pub raises_inherited: bool,
}

impl FuncSig {
    /// Placeholder values for the `raises` fields.
    pub(crate) fn no_raises() -> FuncSig {
        FuncSig {
            params: Vec::new(),
            ret: Type::Error,
            lends: false,
            tparams: Vec::new(),
            raises: Vec::new(),
            raises_spans: Vec::new(),
            raises_span: None,
            raises_inherited: false,
        }
    }
}

/// A generic parameter of a function or type declaration.
#[derive(Clone, Debug)]
pub struct TypeParamInfo {
    pub id: TypeParamId,
    pub name: String,
    /// The declaration's name for it.
    pub span: Span,
    /// Declared `T: Eq`.
    pub eq: bool,
    /// Declared `T: Ord`.
    pub ord: bool,
}

/// A record, enum, type alias, contract or implementation.
#[derive(Clone, Debug)]
pub struct TypeInfo {
    pub name: String,
    /// The name in its declaration.
    pub span: Span,
    pub kind: TypeKind,
    /// The generic parameters (`record Page[T]`), in order.
    pub params: Vec<TypeParamInfo>,
}

impl TypeInfo {
    /// The substitution that takes this declaration's field types to those
    /// of the instance `args`.
    pub fn instance(&self, args: &[Type]) -> Vec<(TypeParamId, Type)> {
        self.params
            .iter()
            .zip(args)
            .map(|(p, a)| (p.id, a.clone()))
            .collect()
    }
}

#[derive(Clone, Debug)]
pub enum TypeKind {
    Record(RecordInfo),
    Enum(EnumInfo),
    /// `type A = target`, expanded wherever it is used.
    Alias {
        target: Type,
    },
    /// `contract C[T]:` ...
    Contract(ContractInfo),
    /// `module X implements C[A]:` or `posting X(S):`: a named, stateless
    /// implementation of a contract. Used as a value, it has the type
    /// `C[A]`.
    Impl(ImplInfo),
}

/// A contract: its required constants and its hooks.
#[derive(Clone, Debug, Default)]
pub struct ContractInfo {
    pub consts: Vec<ConstInfo>,
    pub hooks: Vec<HookInfo>,
}

/// A constant a contract requires (`id: str`).
#[derive(Clone, Debug)]
pub struct ConstInfo {
    pub name: String,
    pub span: Span,
    /// In terms of the contract's own type parameters.
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub struct HookInfo {
    pub name: String,
    pub func: FuncId,
    /// Declared without a body: every implementation must supply it.
    pub required: bool,
}

/// What an implementation (`module ... implements`, `posting`) supplies.
#[derive(Clone, Debug, Default)]
pub struct ImplInfo {
    /// The contract implemented; `None` after an error.
    pub contract: Option<DefId>,
    /// The contract's type arguments.
    pub args: Vec<Type>,
    /// A `posting` declaration.
    pub posting: bool,
    /// The hooks it defines, by name.
    pub funcs: Vec<(String, FuncId)>,
    /// The constants it defines: name, and the index of the member.
    pub consts: Vec<(String, usize)>,
    /// `Type implements C:` outside the type's declaration: the type, in terms
    /// of the declaration's own parameters.
    pub target: Option<Type>,
}

#[derive(Clone, Debug, Default)]
pub struct RecordInfo {
    pub fields: Vec<FieldInfo>,
    /// The wrapped type of `record R(Base)`: a distinct type with no
    /// fields, the same representation as `Base`, and its `Eq`, ordering
    /// and hash. `None` for a record with fields.
    pub base: Option<Type>,
    /// Declared `implements Eq`.
    pub eq: bool,
    /// Declared `implements Checked`: the `Invalid` record of the `checks`
    /// module, which constructing the record can raise. `None` otherwise.
    pub invalid: Option<DefId>,
    /// The `check` method of a checked record.
    pub checked: Option<FuncId>,
    /// Declared `implements Json`: the built-in contract.
    pub json: Option<DefId>,
    /// Methods and properties, by name.
    pub funcs: Vec<(String, FuncId)>,
}

#[derive(Clone, Debug, Default)]
pub struct EnumInfo {
    pub variants: Vec<VariantInfo>,
    pub funcs: Vec<(String, FuncId)>,
    /// Declared `implements Eq`.
    pub eq: bool,
    /// Declared `implements Json`: the built-in contract.
    pub json: Option<DefId>,
}

#[derive(Clone, Debug)]
pub struct VariantInfo {
    pub name: String,
    /// The case's name in its declaration.
    pub span: Span,
    /// The payload fields (none for a unit case).
    pub fields: Vec<FieldInfo>,
    /// The payload failed to parse; uses of the case aren't checked.
    pub broken: bool,
}

#[derive(Clone, Debug)]
pub struct FieldInfo {
    pub name: String,
    /// The field's name in its declaration.
    pub span: Span,
    pub ty: Type,
    /// The default value, if the field declares one.
    pub default: Option<Expr>,
    /// Declared `private`: usable only in the declaring file.
    pub private: bool,
}
