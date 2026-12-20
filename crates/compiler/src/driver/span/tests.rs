use super::*;

#[test]
fn line_col_counts_chars() {
    let mut map = SourceMap::new();
    let f = map.add("a.ouro", "ab\né x\n\nlast");
    let file = map.file(f);
    assert_eq!(file.line_col(0), (1, 1));
    assert_eq!(file.line_col(2), (1, 3));
    assert_eq!(file.line_col(3), (2, 1));
    // 'é' is two bytes; the space after it is column 2.
    assert_eq!(file.line_col(5), (2, 2));
    assert_eq!(file.line_col(8), (3, 1));
    assert_eq!(file.line_col(9), (4, 1));
    assert_eq!(file.line_text(1), "é x");
    assert_eq!(file.line_text(2), "");
    assert_eq!(file.line_text(3), "last");
}
