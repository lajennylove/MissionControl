use mission_control_import::php_value::{MAX_LEN, PhpValueError, php_value_to_json};
use serde_json::{Value, json};

fn read(text: &str) -> Result<Value, PhpValueError> {
    php_value_to_json(text.as_bytes())
}

fn ok(text: &str) -> Value {
    read(text).unwrap_or_else(|e| panic!("{text:?} should read, got {e}"))
}

#[test]
fn null_and_booleans() {
    assert_eq!(ok("N;"), Value::Null);
    assert_eq!(ok("b:0;"), json!(false));
    assert_eq!(ok("b:1;"), json!(true));
    assert!(read("b:2;").is_err());
    assert!(read("b:yes;").is_err());
}

#[test]
fn integers() {
    assert_eq!(ok("i:0;"), json!(0));
    assert_eq!(ok("i:-42;"), json!(-42));
    assert_eq!(ok("i:9223372036854775807;"), json!(i64::MAX));
    assert_eq!(ok("i:-9223372036854775808;"), json!(i64::MIN));
    assert!(read("i:9223372036854775808;").is_err());
    assert!(read("i:abc;").is_err());
    assert!(read("i:;").is_err());
    assert!(read("i:1.5;").is_err());
}

#[test]
fn floats() {
    assert_eq!(ok("d:0.5;").as_f64(), Some(0.5));
    assert_eq!(ok("d:0.1;").as_f64(), Some(0.1));
    assert_eq!(ok("d:-0.25;").as_f64(), Some(-0.25));
    assert_eq!(ok("d:1.0E+25;").as_f64(), Some(1e25));
    assert_eq!(ok("d:2;").as_f64(), Some(2.0));
    assert!(read("d:INF;").is_err(), "infinity has no JSON form");
    assert!(read("d:-INF;").is_err());
    assert!(read("d:NAN;").is_err());
    assert!(read("d:1.2.3;").is_err());
}

#[test]
fn strings_are_read_by_length_not_by_delimiters() {
    assert_eq!(ok(r#"s:5:"hello";"#), json!("hello"));
    assert_eq!(ok(r#"s:0:"";"#), json!(""));
    // The value holds `";s:1:"b`: quotes and semicolons are data when the length says so.
    assert_eq!(ok(r#"s:9:"a";s:1:"b";"#), json!(r#"a";s:1:"b"#));
    // "é" is two bytes in UTF-8.
    assert_eq!(ok(r#"s:2:"é";"#), json!("é"));
}

#[test]
fn string_length_must_match() {
    assert!(read(r#"s:3:"ab";"#).is_err());
    assert!(read(r#"s:1:"ab";"#).is_err());
    assert!(read(r#"s:5:"hello"#).is_err());
    assert!(read(r#"s:5:hello;"#).is_err());
    assert!(
        read(r#"s:99999999999999999999:"x";"#).is_err(),
        "an overflowing length is an error"
    );
}

#[test]
fn a_string_cut_inside_a_character_is_not_utf8() {
    // The first byte of "é" alone.
    let bytes = b"s:1:\"\xc3\";";
    assert!(matches!(
        php_value_to_json(bytes),
        Err(PhpValueError::InvalidUtf8 { .. })
    ));
}

#[test]
fn list_becomes_an_array() {
    assert_eq!(ok(r#"a:2:{i:0;s:1:"x";i:1;s:1:"y";}"#), json!(["x", "y"]));
    assert_eq!(ok("a:0:{}"), json!([]));
}

#[test]
fn string_keys_become_an_object() {
    assert_eq!(ok(r#"a:1:{s:4:"size";s:2:"xl";}"#), json!({"size": "xl"}));
    assert_eq!(ok(r#"a:1:{i:-1;s:1:"x";}"#), json!({"-1": "x"}));
}

#[test]
fn numeric_string_keys_count_as_integers() {
    // "0" is the integer key 0, so this is a list.
    assert_eq!(ok(r#"a:1:{s:1:"0";s:1:"x";}"#), json!(["x"]));
    // "01" and "+1" are not integer keys in PHP, so this is an object.
    assert_eq!(ok(r#"a:1:{s:2:"01";s:1:"x";}"#), json!({"01": "x"}));
}

#[test]
fn keys_out_of_order_make_an_object() {
    let v = ok(r#"a:2:{i:1;s:1:"b";i:0;s:1:"a";}"#);
    assert_eq!(v, json!({"0": "a", "1": "b"}));
}

#[test]
fn a_repeated_key_keeps_the_last_value_as_php_does() {
    assert_eq!(ok(r#"a:2:{s:1:"k";i:1;s:1:"k";i:2;}"#), json!({"k": 2}));
}

#[test]
fn nested_arrays() {
    assert_eq!(
        ok(r#"a:2:{s:4:"size";s:2:"xl";s:4:"tags";a:1:{i:0;s:3:"fun";}}"#),
        json!({"size": "xl", "tags": ["fun"]})
    );
    assert_eq!(ok("a:1:{i:0;a:2:{i:0;i:1;i:1;d:0.5;}}"), json!([[1, 0.5]]));
}

#[test]
fn the_count_must_match_the_elements() {
    assert!(read(r#"a:2:{i:0;s:1:"x";}"#).is_err(), "too few");
    assert!(
        read(r#"a:1:{i:0;s:1:"x";i:1;s:1:"y";}"#).is_err(),
        "too many"
    );
    assert!(read("a:1:{i:0;}").is_err(), "a key without a value");
}

#[test]
fn array_keys_must_be_integers_or_strings() {
    assert!(read("a:1:{d:1.5;s:1:\"x\";}").is_err());
    assert!(read("a:1:{N;s:1:\"x\";}").is_err());
}

#[test]
fn objects_and_references_are_refused() {
    for text in [
        r#"O:8:"stdClass":0:{}"#,
        r#"C:3:"Foo":0:{}"#,
        "r:1;",
        "R:1;",
        "E:3:\"Foo\";",
    ] {
        assert!(
            matches!(read(text), Err(PhpValueError::Unsupported { .. })),
            "{text:?} should be refused as unsupported"
        );
    }
}

#[test]
fn an_object_nested_in_an_array_is_refused() {
    let text = r#"a:1:{i:0;O:8:"stdClass":0:{}}"#;
    assert!(matches!(
        read(text),
        Err(PhpValueError::Unsupported { tag: 'O', .. })
    ));
}

#[test]
fn malformed_input_is_an_error() {
    for text in [
        "",
        "x:1;",
        "i:1",
        "N",
        "N:",
        "a:1:{i:0;s:1:\"x\";",
        "a:x:{}",
        "s:5:\"hello\"",
    ] {
        assert!(read(text).is_err(), "{text:?} should be an error");
    }
}

#[test]
fn trailing_bytes_after_the_value_are_an_error() {
    assert!(read("i:1;i:2;").is_err());
    assert!(read("N; ").is_err());
}

#[test]
fn every_truncation_of_a_value_is_an_error_not_a_panic() {
    let full = r#"a:2:{s:4:"size";s:2:"xl";s:4:"tags";a:2:{i:0;s:3:"fun";i:1;d:0.5;}}"#;
    assert!(read(full).is_ok());
    for cut in 0..full.len() {
        let prefix = &full.as_bytes()[..cut];
        assert!(
            php_value_to_json(prefix).is_err(),
            "the first {cut} bytes should not read"
        );
    }
}

#[test]
fn oversized_input_is_refused_before_it_is_read() {
    let big = vec![b'N'; MAX_LEN + 1];
    assert!(matches!(
        php_value_to_json(&big),
        Err(PhpValueError::TooLarge { .. })
    ));
    let at_limit = {
        let mut v = b"s:".to_vec();
        let body = MAX_LEN - 32;
        v.extend_from_slice(format!("{body}:\"").as_bytes());
        v.extend(std::iter::repeat_n(b'a', body));
        v.extend_from_slice(b"\";");
        v
    };
    assert!(at_limit.len() <= MAX_LEN);
    assert!(php_value_to_json(&at_limit).is_ok());
}

#[test]
fn deep_nesting_is_an_error_not_a_stack_overflow() {
    let depth = 500;
    let text = format!("{}N;{}", "a:1:{i:0;".repeat(depth), "}".repeat(depth));
    assert!(matches!(read(&text), Err(PhpValueError::TooDeep { .. })));
}

#[test]
fn bad_utf8_input_is_an_error_not_a_panic() {
    assert!(php_value_to_json(b"s:1:\"\xff\";").is_err());
    assert!(php_value_to_json(b"\xff\xfe").is_err());
}

#[test]
fn arbitrary_bytes_never_panic() {
    // A fixed pseudo-random sequence, so a failure can be replayed.
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let alphabet = b"aNbidsOCr:;{}\"0123456789-.E \x00\xff";
    for _ in 0..5000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let len = (state % 40) as usize;
        let mut input = Vec::with_capacity(len);
        for _ in 0..len {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            input.push(alphabet[(state % alphabet.len() as u64) as usize]);
        }
        let _ = php_value_to_json(&input);
    }
}
