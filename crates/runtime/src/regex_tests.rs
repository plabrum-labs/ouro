use super::regex::{invalid_pattern_message, pattern_problem, try_full_match, try_match};

fn m(s: &str, p: &str) -> bool {
    try_full_match(s, p).unwrap_or_else(|e| panic!("{p:?} invalid: {e}"))
}

#[test]
fn literals_and_whole_string() {
    assert!(m("abc", "abc"));
    assert!(!m("ab", "abc"));
    assert!(!m("abcd", "abc"));
    assert!(!m("ab", "a"));
    assert!(m("", ""));
    assert!(!m("a", ""));
}

#[test]
fn dot_and_unicode() {
    assert!(m("x", "."));
    assert!(!m("", "."));
    assert!(!m("xy", "."));
    assert!(m("é", "."));
    assert!(m("日本", ".."));
    assert!(m("日本", "日."));
    assert!(m("😀", "."));
    assert!(m("é", "[à-ü]"));
}

#[test]
fn classes() {
    assert!(m("b", "[a-c]"));
    assert!(!m("d", "[a-c]"));
    assert!(m("-", "[a-]"));
    assert!(m("-", "[-a]"));
    assert!(m("x", "[^a-c]"));
    assert!(!m("b", "[^a-c]"));
    assert!(m("5", "[\\d]"));
    assert!(m("_", "[a\\w]"));
    assert!(m(" ", "[\\s]"));
    assert!(m("]", "[\\]]"));
    assert!(m("a", "[abc]"));
    assert!(!m("1", "[^\\s\\w]"));
    assert!(m("!", "[^\\s\\w]"));
}

#[test]
fn escapes() {
    assert!(m("5", "\\d"));
    assert!(!m("a", "\\d"));
    assert!(m("a_1", "\\w\\w\\w"));
    assert!(!m("-", "\\w"));
    assert!(m("\t", "\\s"));
    assert!(!m("a", "\\s"));
    assert!(m(".", "\\."));
    assert!(!m("a", "\\."));
    assert!(m("*+?", "\\*\\+\\?"));
    assert!(m("(a)", "\\(a\\)"));
    assert!(m("a|b", "a\\|b"));
    assert!(m("^$", "\\^\\$"));
    assert!(m("{}", "\\{\\}"));
    assert!(m("\\", "\\\\"));
}

#[test]
fn quantifiers() {
    assert!(m("", "a*"));
    assert!(m("aaa", "a*"));
    assert!(!m("aab", "a*"));
    assert!(!m("", "a+"));
    assert!(m("aaa", "a+"));
    assert!(m("", "a?"));
    assert!(m("a", "a?"));
    assert!(!m("aa", "a?"));
    assert!(m("abbbc", "ab*c"));
    assert!(m("ac", "ab*c"));
    assert!(m("123", "\\d+"));
    assert!(m("any thing", ".*"));
}

#[test]
fn groups_and_alternation() {
    assert!(m("cat", "cat|dog"));
    assert!(m("dog", "cat|dog"));
    assert!(!m("cow", "cat|dog"));
    assert!(m("abab", "(ab)+"));
    assert!(!m("aba", "(ab)+"));
    assert!(m("", "a|"));
    assert!(m("", "()"));
    assert!(m("gray", "gr(a|e)y"));
    assert!(m("grey", "gr(a|e)y"));
    assert!(m("ac", "a(b)?c"));
    assert!(m("x@y.com", "\\w+@\\w+\\.(com|org)"));
    assert!(m("ab", "a|b|ab"));
    assert!(!m("abc", "a|b|ab"));
}

#[test]
fn invalid_patterns() {
    for p in [
        "a{2}", "a{1,2}", "}", "a*?", "a+?", "a??", "\\1", "\\b", "\\x", "^a", "a$", "^", "$",
        "a\\", "\\", "(a", "a)", ")", "[a", "[", "[z-a]", "[]", "[^]", "*a", "+", "?", "(|*)",
        "a**", "a*+", "a+*", "(*)", "[a^]", "[\\d-z]",
    ] {
        assert!(try_full_match("a", p).is_err(), "{p:?} should be invalid");
    }
}

#[test]
fn invalid_even_when_the_string_cannot_match() {
    assert!(try_full_match("", "a{2}").is_err());
    assert!(try_full_match("zzz", "(a").is_err());
}

#[test]
fn message_builder() {
    assert_eq!(
        invalid_pattern_message("a{2}", "reason"),
        "invalid pattern \"a{2}\": reason"
    );
    let reason = try_full_match("", "[z-a]").unwrap_err();
    assert!(invalid_pattern_message("[z-a]", &reason).starts_with("invalid pattern \"[z-a]\": "));
}

#[test]
fn no_exponential_blowup() {
    let start = std::time::Instant::now();
    let s = "a".repeat(30);
    assert!(!m(&s, "(a*)*b"));
    assert!(!m(&s, "(a|a)*b"));
    assert!(m(&s, "(a*)*"));
    assert!(!m(&format!("{s}c"), "(a+)+"));
    assert!(start.elapsed().as_secs() < 2);
}

#[test]
fn an_invalid_pattern_has_no_match_and_a_problem() {
    assert_eq!(try_match("a".into(), "(a".into()), None);
    assert_eq!(try_match("a".into(), "a".into()), Some(true));
    assert_eq!(
        &*pattern_problem("(a".into()),
        "invalid pattern \"(a\": unbalanced `(`"
    );
}
