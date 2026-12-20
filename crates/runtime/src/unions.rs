use crate::Nullable;

/// `A | B` of two to eight records or enums: one variant per member, in the
/// order the checker sorts them.
macro_rules! unions {
    ($($name:ident { $($v:ident($t:ident)),+ })+) => {
        $(
            #[derive(Clone, PartialEq, Debug)]
            pub enum $name<$($t),+> {
                $($v($t)),+
            }

            impl<$($t),+> Nullable for $name<$($t),+> {}
        )+
    };
}

unions! {
    U2 { M0(A), M1(B) }
    U3 { M0(A), M1(B), M2(C) }
    U4 { M0(A), M1(B), M2(C), M3(D) }
    U5 { M0(A), M1(B), M2(C), M3(D), M4(E) }
    U6 { M0(A), M1(B), M2(C), M3(D), M4(E), M5(F) }
    U7 { M0(A), M1(B), M2(C), M3(D), M4(E), M5(F), M6(G) }
    U8 { M0(A), M1(B), M2(C), M3(D), M4(E), M5(F), M6(G), M7(H) }
}
