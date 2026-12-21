use super::*;

impl Checker<'_> {
    pub(crate) fn builtin_call(&mut self, call: v::Expr, b: Builtin, args: &[v::Arg]) -> Type {
        match b {
            Builtin::Replace => self.replace_call(call, args),
            Builtin::HostDefinition | Builtin::HostFresh | Builtin::Collect => {
                self.host_call(call, b, args)
            }
        }
    }
}
