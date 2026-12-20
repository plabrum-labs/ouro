use super::*;

impl Checker<'_> {
    pub(crate) fn builtin_call(&mut self, call: v::Expr, b: Builtin, args: &[v::Arg]) -> Type {
        let name = b.name();
        let (int, float, boolean) = (self.typed.int(), self.typed.float(), self.typed.bool());
        match b {
            Builtin::Replace => self.replace_call(call, args),
            Builtin::Date => {
                self.err(
                    Diagnostic::error(call.span(), "`Date` is a type, not a function")
                        .with_note("make a date with `Date.of(year, month, day)`"),
                );
                self.synth_args(args);
                Type::Error
            }
            Builtin::DateTime => {
                self.err(
                    Diagnostic::error(call.span(), "`DateTime` is a type, not a function")
                        .with_note("make a date-time with `DateTime.of(...)`"),
                );
                self.synth_args(args);
                Type::Error
            }
            Builtin::ParseInt => {
                let param = ParamSig {
                    name: "s".into(),
                    span: None,
                    ty: Type::Str,
                };
                self.args(call, name, None, &[param], args, &mut None);
                optional(int.clone())
            }
            Builtin::Now => {
                self.args(call, name, None, &[], args, &mut None);
                Type::DateTime
            }
            Builtin::FullMatch => {
                let params = ["s", "pattern"].map(|n| ParamSig {
                    name: n.into(),
                    span: None,
                    ty: Type::Str,
                });
                self.args(call, name, None, &params, args, &mut None);
                boolean.clone()
            }
            Builtin::HostDefinition | Builtin::Collect => self.host_call(call, b, args),
            Builtin::Exp | Builtin::Log => {
                let params = [ParamSig {
                    name: "x".into(),
                    span: None,
                    ty: float.clone(),
                }];
                self.args(call, name, None, &params, args, &mut None);
                float.clone()
            }
            Builtin::Len => {
                // Positional only, as in Python.
                let Some(arg) = self.one_arg(call, name, args) else {
                    return int.clone();
                };
                let t = self.synth(arg);
                match t.without_none() {
                    _ if t.is_error() => {}
                    Type::Str | Type::List(_) | Type::Dict(..) if t.is_optional() => {
                        self.might_be_none(arg, &t)
                    }
                    Type::Str | Type::List(_) | Type::Dict(..) => {}
                    _ => self.err(
                        Diagnostic::error(
                            arg.span(),
                            format!(
                                "`len(...)` takes a `str`, a list or a dict, not {}",
                                article(&t)
                            ),
                        )
                        .with_primary_label(format!("this is `{t}`")),
                    ),
                }
                int.clone()
            }
            Builtin::Sum => match self.list_of(call, b, args, &[int.clone(), float.clone()]) {
                Type::Error => Type::Error,
                t => t,
            },
            Builtin::Max | Builtin::Min if args.len() == 2 => self.min_max_pair(b, args),
            Builtin::Max | Builtin::Min => {
                if args.len() != 1 && !args.iter().any(|a| a.name().is_some()) {
                    self.synth_args(args);
                    let mut d = Diagnostic::error(
                        call.span(),
                        format!("`{name}(...)` takes one list or two values"),
                    );
                    if args.len() > 2 {
                        let items: Vec<String> =
                            args.iter().map(|a| self.short(a.value(), "...")).collect();
                        d = d.with_note(format!(
                            "for more than two, write a list: `{name}([{}])` (it returns `int | None`, since a list can be empty)",
                            items.join(", "),
                        ));
                    }
                    self.err(d);
                    return Type::Error;
                }
                match self.list_of(call, b, args, &[int.clone(), float.clone(), Type::Str]) {
                    Type::Error => Type::Error,
                    t => optional(t),
                }
            }
            Builtin::Range => {
                if let Some(kw) = args.iter().find_map(|a| a.name()) {
                    self.synth_args(args);
                    self.err(Diagnostic::error(
                        kw.span(),
                        "`range(...)` doesn't take keyword arguments",
                    ));
                    return Type::List(Box::new(int.clone()));
                }
                let names: &[&str] = match args.len() {
                    1 => &["stop"],
                    2 => &["start", "stop"],
                    n => {
                        self.synth_args(args);
                        let mut d = Diagnostic::error(
                            call.span(),
                            "`range(...)` takes one or two arguments: `range(stop)` or `range(start, stop)`",
                        );
                        if n == 3 {
                            d = d.with_note("a step isn't supported; build the list with a comprehension, as in `[i * 2 for i in range(n)]`");
                        }
                        self.err(d);
                        return Type::List(Box::new(int.clone()));
                    }
                };
                for (a, n) in args.iter().zip(names) {
                    let param = ParamSig {
                        name: (*n).into(),
                        span: None,
                        ty: int.clone(),
                    };
                    self.check(
                        a.value(),
                        &int,
                        &Ctx::Arg {
                            func: name,
                            param: &param,
                        },
                    );
                }
                Type::List(Box::new(int.clone()))
            }
            Builtin::Print => {
                for a in args {
                    if let Some(kw) = a.name() {
                        self.err(Diagnostic::error(
                            kw.span(),
                            "`print` doesn't take keyword arguments",
                        ));
                        self.synth(a.value());
                        continue;
                    }
                    let t = self.synth(a.value());
                    if !self.typed.is_printable(&t) {
                        let d = Diagnostic::error(
                            a.value().span(),
                            format!("{} value can't be printed", article(&t)),
                        )
                        .with_note(
                            "`print` takes `int`, `float`, `bool`, `str`, and optionals of those",
                        );
                        let d = self.with_value_note(d, a.value(), &t);
                        self.err(d);
                    }
                }
                Type::None
            }
            Builtin::Str => self.convert_call(call, name, None, args),
        }
    }
}
