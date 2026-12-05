use super::*;

#[test]
fn every_builtin_has_hover_text() {
    for b in Builtin::ALL.into_iter().chain(Builtin::MATH) {
        let (sigs, doc) = builtin(b);
        assert!(!sigs.is_empty() && !doc.is_empty(), "{}", b.name());
        assert!(builtin_hover(b).contains(b.name()), "{}", b.name());
    }
    for f in ["year", "month", "day", "weekday"] {
        assert!(date_field_hover(f).is_some());
    }
}
