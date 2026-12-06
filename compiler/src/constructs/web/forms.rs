//! `impl Checker` for forms: signatures, groups' `load`, settings, and the
//! rules that every input, output and error is `Json`.

use crate::driver::diag::Diagnostic;
use crate::driver::span::Span;
use crate::pipeline::ast::*;
use crate::pipeline::sema::checker::Checker;
use crate::pipeline::sema::info::{FuncSig, ParamSig};
use crate::pipeline::sema::resolve::{did_you_mean, FuncId, Res};
use crate::pipeline::sema::types::{is_subtype, optional, Type};

use super::check::is_group;
use crate::constructs::deps::is_dependency;

/// What the checker knows about a `group`.
#[derive(Clone, Debug, Default)]
pub struct GroupInfo {
    /// The id parameter's type and the object type of `load=`, if it has one.
    pub load: Option<(Type, Type)>,
    /// The dependency parameters of `load=`, in order: its parameters before
    /// the id, which is last.
    pub load_deps: Vec<Type>,
    /// Where each of `load_deps` is written (the `load` expression if the
    /// function's own parameters can't be found).
    pub load_dep_spans: Vec<Span>,
    /// The `path=` setting when it is a string literal.
    pub path: Option<String>,
}

/// What `load=` gives: the id and object types, and the dependency parameters.
type LoadParts = (Option<(Type, Type)>, Vec<(Type, Span)>);

/// "a detail", "an action".
fn with_article(word: &str) -> String {
    let a = if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    format!("{a} {word}")
}

use crate::constructs::orm::resolve::is_model;

impl Checker<'_> {
    /// The signature of every form but a `group`. They wait until every
    /// function has its own, because a group's `load` is one of them.
    pub(crate) fn form_signatures(&mut self) {
        for i in 0..self.typed.res.func_locs.len() {
            let f = FuncId(i as u32);
            let decl = self.typed.res.func_decl(self.module, f);
            if decl.head == DeclHead::Form && !is_group(decl) && !is_model(decl) {
                self.form_signature(f, decl);
            }
        }
    }

    /// The `group` declaration that `decl`'s name starts with, if this
    /// module declares one.
    pub(crate) fn group_of(&self, decl: &Decl) -> Option<FuncId> {
        let form = decl.form.as_ref()?;
        let name = &form.path.parts[0].name;
        let module = self.typed.res.func_module(self.func_of(decl)?);
        (0..self.typed.res.func_locs.len())
            .map(|i| FuncId(i as u32))
            .find(|&g| {
                let d = self.typed.res.func_decl(self.module, g);
                is_group(d) && d.name.name == *name && self.typed.res.func_module(g) == module
            })
    }

    /// The function that `decl` (a top-level form) is.
    fn func_of(&self, decl: &Decl) -> Option<FuncId> {
        (0..self.typed.res.func_locs.len())
            .map(|i| FuncId(i as u32))
            .find(|&f| std::ptr::eq(self.typed.res.func_decl(self.module, f), decl))
    }

    /// The facts about group `g`, found (and its mistakes reported) the first
    /// time they are needed.
    pub(crate) fn group_info(&mut self, g: FuncId) -> GroupInfo {
        if let Some(info) = self.typed.groups.get(&g) {
            return info.clone();
        }
        let decl = self.typed.res.func_decl(self.module, g);
        self.typed.groups.insert(g, GroupInfo::default());
        let saved = self.func.take();
        self.narrow.clear();
        let mut info = GroupInfo::default();
        let mut has_path = false;
        for p in decl.params.iter().flatten() {
            let Some(default) = &p.default else {
                self.err(
                    Diagnostic::error(p.name.span, "a group takes settings, not parameters")
                        .with_note(format!(
                            "write `{}=...`; the settings are `path`, `load`, `dependencies` and `guards`",
                            p.name.name
                        )),
                );
                continue;
            };
            match p.name.name.as_str() {
                "path" => {
                    has_path = true;
                    self.setting(default, &Type::Str, "path", "a `str`");
                    if let ExprKind::Str(s) = &default.kind {
                        info.path = Some(s.to_string());
                    }
                }
                "load" => {
                    let (load, deps) = self.load_info(default);
                    info.load = load;
                    info.load_deps = deps.iter().map(|d| d.0.clone()).collect();
                    info.load_dep_spans = deps.iter().map(|d| d.1).collect();
                }
                "dependencies" => {
                    if let Some(list) = self.dependency_list(default, true) {
                        self.typed.deps.groups.insert(g, list);
                    }
                }
                "guards" => {
                    if let Some(list) = self.guard_list(default, true) {
                        self.typed.deps.group_guards.insert(g, list);
                    }
                }
                _ => self.unknown_setting(p, "group", &["path", "load", "dependencies", "guards"]),
            }
        }
        if !has_path && !decl.header_error {
            self.err(
                Diagnostic::error(
                    decl.name.span,
                    format!("group `{}` has no `path`", decl.name.name),
                )
                .with_note("`path` is the URL prefix of its endpoints: `path=\"/posts\"`"),
            );
        }
        self.func = saved;
        self.typed.groups.insert(g, info.clone());
        info
    }

    /// `load=f`: a function from an id (`int`, `str` or a record wrapping
    /// one) to the group's object. Its parameters before the id are
    /// dependencies, each with where it is written.
    fn load_info(&mut self, e: &Expr) -> LoadParts {
        let t = self.synth(e);
        let failed = (Some((Type::Error, Type::Error)), Vec::new());
        match &t {
            Type::Error => failed,
            Type::Fn { params, ret, .. } if !params.is_empty() => {
                let id = params[params.len() - 1].clone();
                if !matches!(self.typed.erase(&id), Type::Int | Type::Str | Type::Error) {
                    self.err(
                        Diagnostic::error(e.span, format!("`load`'s id parameter is `{id}`"))
                            .with_primary_label("not an id")
                            .with_note(
                                "the id comes last, and is an `int`, a `str`, or a record wrapping one; the parameters before it are dependencies",
                            ),
                    );
                    return failed;
                }
                let spans = self.load_param_spans(e, params.len() - 1);
                let deps = params[..params.len() - 1]
                    .iter()
                    .cloned()
                    .zip(spans)
                    .collect();
                (Some((id, (**ret).clone())), deps)
            }
            Type::Fn { .. } => {
                self.err(
                    Diagnostic::error(e.span, "`load` takes no parameters")
                        .with_note("`load` gets the id from the path, as its last parameter; the parameters before it are dependencies"),
                );
                failed
            }
            _ => {
                self.err(
                    Diagnostic::error(e.span, format!("`load` must be a function, not `{t}`"))
                        .with_note("for example `load=dao.get_post`"),
                );
                failed
            }
        }
    }

    /// Where the first `n` parameters of the function that `load=e` names
    /// are written; `e` itself if it isn't a named function.
    fn load_param_spans(&self, e: &Expr, n: usize) -> Vec<Span> {
        let named = match self.typed.res.uses.get(&e.span).copied() {
            Some(Res::Func(f)) => Some(f),
            _ => None,
        };
        let spans: Vec<Span> = named
            .map(|f| {
                self.typed
                    .res
                    .func_decl(self.module, f)
                    .params
                    .iter()
                    .flatten()
                    .filter(|p| p.default.is_none())
                    .map(|p| p.name.span)
                    .collect()
            })
            .unwrap_or_default();
        (0..n)
            .map(|i| spans.get(i).copied().unwrap_or(e.span))
            .collect()
    }

    /// Check that the setting `e` has type `expected` (described as `what`).
    pub(crate) fn setting(&mut self, e: &Expr, expected: &Type, name: &str, what: &str) {
        let t = self.synth(e);
        if !is_subtype(&t, expected) {
            self.err(
                Diagnostic::error(
                    e.span,
                    format!("`{name}=` must be {what}, but this is `{t}`"),
                )
                .with_primary_label(format!("`{t}`")),
            );
        }
    }

    pub(crate) fn unknown_setting(&mut self, p: &Param, form: &str, allowed: &[&str]) {
        let mut d = Diagnostic::error(
            p.name.span,
            format!(
                "{} has no setting named `{}`",
                with_article(form),
                p.name.name
            ),
        );
        d = match did_you_mean(&p.name.name, allowed.iter().copied()) {
            Some(s) => d.with_note(format!("did you mean `{s}`?")),
            None if allowed.is_empty() => {
                d.with_note(format!("{} has no settings", with_article(form)))
            }
            None => d.with_note(format!("the settings are {}", allowed.join(", "))),
        };
        self.err(d);
    }

    /// The signature of a `detail`, `listing` or `action`: the object and the
    /// typed parameters (settings are not parameters of the body).
    fn form_signature(&mut self, f: FuncId, decl: &Decl) {
        let Some(form) = &decl.form else { return };
        let word = form.word.name.as_str();
        if !self.typed.res.scopes[self.typed.res.func_module(f)]
            .forms
            .contains(word)
        {
            return;
        }
        if is_dependency(decl) {
            self.dependency_signature(f, decl);
            return;
        }
        let group = self.group_of(decl);
        let info = group.map(|g| self.group_info(g)).unwrap_or_default();
        let group_name = form.path.parts[0].name.clone();
        let group_span = group.map(|g| self.typed.res.func_decl(self.module, g).name.span);
        let mut params: Vec<ParamSig> = Vec::new();
        let mut bound: Vec<&Param> = Vec::new();
        let mut object = false;
        for (j, p) in decl.params.iter().flatten().enumerate() {
            if p.default.is_some() {
                continue;
            }
            let ty = match &p.ty {
                None if j != 0 => {
                    let message = if object {
                        "a form has at most one object parameter"
                    } else {
                        "the object parameter must be first"
                    };
                    self.err(Diagnostic::error(p.name.span, message).with_note(
                        "an untyped parameter is the group's object; give the others a type",
                    ));
                    Type::Error
                }
                None if word == "listing" => {
                    self.err(
                        Diagnostic::error(p.name.span, "a listing has no object parameter")
                            .with_note("it lists many objects; give the parameter a type"),
                    );
                    Type::Error
                }
                None => {
                    object = true;
                    match (&info.load, group_span) {
                        (Some((_, object)), _) => object.clone(),
                        (None, Some(span)) => {
                            self.err(
                                Diagnostic::error(
                                    p.name.span,
                                    format!(
                                        "`{}` is loaded by `{group_name}`, which has no `load`",
                                        p.name.name
                                    ),
                                )
                                .with_label(span, "add `load=...` to this group"),
                            );
                            Type::Error
                        }
                        (None, None) => Type::Error,
                    }
                }
                Some(t) => {
                    let ty = self.lower(t, false);
                    // Any other type that isn't `Json` is a dependency: found
                    // in `resolve_dependencies`.
                    ty
                }
            };
            params.push(ParamSig {
                name: p.name.name.clone(),
                span: Some(p.name.span),
                ty,
            });
            bound.push(p);
        }
        if word == "detail" && !object && info.load.is_none() {
            if let Some(span) = group_span {
                self.err(
                    Diagnostic::error(
                        decl.name.span,
                        format!("a detail needs `{group_name}` to have a `load`"),
                    )
                    .with_label(span, "add `load=...` to this group"),
                );
            }
        }
        for (p, sig) in bound.iter().zip(&params) {
            if let Some(&id) = self.typed.res.bindings.get(&p.name.span) {
                self.typed.local_types[id.0 as usize] = sig.ty.clone();
            }
        }
        let ret = match &decl.ret {
            Some(t) => {
                let ty = self.lower(t, false);
                self.check_output(word, &ty, t.span);
                ty
            }
            None => {
                if !decl.header_error {
                    self.err(Diagnostic::error(
                        decl.name.span,
                        format!("{} needs a return type", with_article(word)),
                    ));
                }
                Type::Error
            }
        };
        let (raises, raises_spans, raises_span) = self.def_raises(f.0 as usize, decl, false);
        for (t, &span) in raises.iter().zip(&raises_spans) {
            self.check_raised(t, span);
        }
        self.typed.sigs[f.0 as usize] = Some(FuncSig {
            params,
            ret,
            lends: false,
            tparams: Vec::new(),
            raises,
            raises_spans,
            raises_span,
            raises_inherited: false,
        });
    }

    /// The output of a form must be `Json`: a detail's record, a listing's
    /// `list[T]`, an action's record or `None` (a returned error is the
    /// record in `None | E`).
    fn check_output(&mut self, word: &str, ty: &Type, span: Span) {
        let (what, subject) = match (word, ty) {
            (_, Type::Error) => return,
            ("listing", Type::List(item)) => ("list item", (**item).clone()),
            ("listing", _) => {
                self.err(
                    Diagnostic::error(span, format!("a listing returns a list, not `{ty}`"))
                        .with_note("write `-> list[Item]`; the endpoint returns one page of it"),
                );
                return;
            }
            ("action", Type::None) => return,
            ("action", Type::Optional(inner)) => ("returned error", (**inner).clone()),
            (_, t) => ("output", t.clone()),
        };
        if !self.typed.is_json(&subject) || subject == Type::None {
            self.err(
                Diagnostic::error(
                    span,
                    format!("the {what} `{subject}` doesn't implement `Json`"),
                )
                .with_primary_label("not `Json`")
                .with_note(
                    "an input, output or error of an endpoint is a record that `implements Json`",
                ),
            );
        }
    }

    /// A raised error is `Json` and says what status it is sent with.
    pub(crate) fn check_raised(&mut self, t: &Type, span: Span) {
        if t.is_error() {
            return;
        }
        if !self.typed.is_json(t) {
            self.err(
                Diagnostic::error(span, format!("the error `{t}` doesn't implement `Json`"))
                    .with_primary_label("not `Json`")
                    .with_note("an endpoint's errors are sent as JSON: `record E implements Json`"),
            );
            return;
        }
        let Type::Named(id, name, _) = t else { return };
        let status = self.typed.any_record(*id).and_then(|r| {
            r.fields
                .iter()
                .find(|f| f.name == "status")
                .map(|f| (f.ty.clone(), f.default.is_some()))
        });
        match status {
            Some((Type::Int, true)) => {}
            Some((Type::Int, false)) | None => self.err(
                Diagnostic::error(span, format!("the error `{name}` has no `status` default"))
                    .with_primary_label("no status to send it with")
                    .with_note(format!("add a field to `{name}`: `status: int = 400`")),
            ),
            Some((other, _)) => self.err(
                Diagnostic::error(span, format!("`{name}`'s `status` is `{other}`, not `int`"))
                    .with_note(format!("write `status: int = 400` in `{name}`")),
            ),
        }
    }

    /// The settings of a form, and a group's `load` and `path`.
    pub(crate) fn form_decl(&mut self, id: FuncId, decl: &Decl) {
        let Some(form) = &decl.form else { return };
        let m = self.typed.res.func_module(id);
        if !self.typed.res.scopes[m].forms.contains(&form.word.name) {
            return;
        }
        if is_group(decl) {
            self.group_info(id);
            return;
        }
        if is_dependency(decl) {
            self.dependency_settings(decl);
            return;
        }
        self.func = None;
        self.narrow.clear();
        let word = form.word.name.as_str();
        self.listing_ret = (word == "listing").then(|| super::listing::ListingRet::new(id));
        let allowed: &[&str] = match word {
            "listing" => &["filters", "sort", "search", "dependencies", "guards"],
            "action" => &["available", "disabled", "dependencies", "guards"],
            _ => &["dependencies", "guards"],
        };
        for p in decl.params.iter().flatten() {
            let Some(default) = &p.default else { continue };
            match p.name.name.as_str() {
                "available" if word == "action" => {
                    self.setting(default, &Type::Bool, "available", "a `bool`");
                }
                "disabled" if word == "action" => {
                    self.setting(default, &optional(Type::Str), "disabled", "a `str | None`");
                }
                "dependencies" => {
                    if let Some(list) = self.dependency_list(default, true) {
                        self.typed.deps.members.insert(id, list);
                    }
                }
                "guards" => {
                    if let Some(list) = self.guard_list(default, true) {
                        self.typed.deps.member_guards.insert(id, list);
                    }
                }
                // `sort=` is checked after the body, in `listing_sort`.
                "sort" if word == "listing" => {}
                // `search=` is checked after the body, in `listing_search`.
                "search" if word == "listing" => {}
                // `filters=` is checked after the body, in `listing_filters`.
                "filters" if word == "listing" => {}
                _ => self.unknown_setting(p, word, allowed),
            }
        }
    }
}
