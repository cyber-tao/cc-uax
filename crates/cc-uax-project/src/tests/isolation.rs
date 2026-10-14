use crate::catch_decoder_panic;

#[test]
fn a_decode_that_finishes_passes_its_value_through() {
    assert_eq!(catch_decoder_panic(|| 7), Ok(7));
}

#[test]
fn a_literal_panic_message_is_reported() {
    let result = catch_decoder_panic(|| -> u32 { panic!("literal") });
    assert_eq!(result, Err("decoder panicked: literal".to_string()));
}

#[test]
fn a_formatted_panic_message_is_reported() {
    let detail = String::from("bad index 9");
    let result = catch_decoder_panic(|| -> u32 { panic!("{}", detail) });
    assert_eq!(result, Err("decoder panicked: bad index 9".to_string()));
}

#[test]
fn a_non_string_panic_payload_is_named_as_such() {
    let result = catch_decoder_panic(|| -> u32 { std::panic::panic_any(42_u32) });
    assert_eq!(
        result,
        Err("decoder panicked: non-string panic payload".to_string())
    );
}
