//! Small rules of `codex.js`; whole requests and answers are compared with the original in
//! rust/testkit/media-diff.mjs.

use super::*;

#[test]
fn the_addresses_come_from_the_registry() {
    assert!(responses_url().ends_with("/codex/responses"));
    assert!(generations_url().ends_with("/codex/images/generations"));
    assert!(edits_url().ends_with("/codex/images/edits"));
    assert!(!cli_version().is_empty());
}

#[test]
fn a_stream_error_is_the_first_message_of_the_chain() {
    let cases = [
        (json!(null), None),
        (json!("flat"), Some("flat")),
        (
            json!({"error": {"message": "a"}, "message": "z"}),
            Some("a"),
        ),
        (json!({"response": {"error": {"message": "b"}}}), Some("b")),
        (json!({"item": {"error": {"message": "c"}}}), Some("c")),
        (
            json!({"response": {"status_details": {"error": {"message": "d"}}}}),
            Some("d"),
        ),
        (json!({"error": "e"}), Some("e")),
        (json!({"message": "f"}), Some("f")),
        (json!({}), None),
        (json!(5), None),
    ];
    for (data, expected) in cases {
        assert_eq!(extract_stream_error(&data).as_deref(), expected, "{data}");
    }
}

#[test]
fn the_other_main_model_is_tried_for_one_refusal_only() {
    let request = json!({"model": "gpt-6-sol", "tools": [{"model": "gpt-image-2.5"}], "k": 1});
    let text = "MODEL IS NOT SUPPORTED when using codex with a ChatGPT account.";
    let expected = json!({"model": "gpt-5.6-terra", "tools": [{"model": "gpt-image-2.5"}], "k": 1});
    assert_eq!(build_fallback_body(&request, 400, text), Some(expected));
    assert_eq!(build_fallback_body(&request, 422, text), None);
    assert_eq!(build_fallback_body(&request, 400, "bad size"), None);
    let by_name = json!({"model": "gpt-6-sol", "tools": [{}]});
    assert_eq!(build_fallback_body(&by_name, 400, text), None);
}
