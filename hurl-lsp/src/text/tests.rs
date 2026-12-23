use super::*;

#[test]
fn columns_convert_between_utf16_and_bytes() {
    let line = "a é 🚀 b";
    assert_eq!(byte_col(line, 0), 0);
    assert_eq!(byte_col(line, 3), 4); // after "a é" (é is 2 bytes, 1 unit)
    assert_eq!(byte_col(line, 4), 5); // the emoji starts at unit 4, byte 5
    assert_eq!(byte_col(line, 5), 9); // inside the emoji's pair: next boundary
    assert_eq!(byte_col(line, 6), 9);
    assert_eq!(byte_col(line, 99), line.len());
    assert_eq!(utf16_col(line, 9), 6);
    assert_eq!(utf16_col(line, 6), 4); // mid-char byte: the char's start
}
