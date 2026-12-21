use super::*;

impl Checker<'_> {
    pub(crate) fn builtin_call(&mut self, call: v::Expr, b: Builtin, args: &[v::Arg]) -> Type {
        let name = b.name();
        let boolean = self.typed.bool();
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
            Builtin::Now => {
                self.args(call, name, None, &[], args, &mut None);
                Type::DateTime
            }
            Builtin::FullMatch => {
                let params = ["s", "pattern"].map(|n| ParamSig {
                    name: n.into(),
                    span: None,
                    ty: self.typed.str(),
                });
                self.args(call, name, None, &params, args, &mut None);
                boolean.clone()
            }
            Builtin::HostDefinition | Builtin::Collect => self.host_call(call, b, args),
        }
    }
}
