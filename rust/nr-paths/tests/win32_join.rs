#[path = "../src/node_path_win32.rs"]
mod node_path_win32;

use node_path_win32::{join, normalize};
use serde_json::Value;

#[test]
fn matches_node_v24_win32_fixture() {
    let text = include_str!("fixtures/win32_join.json");
    let fixtures: Vec<Value> = serde_json::from_str(text).expect("valid fixture JSON");
    assert!(fixtures.len() >= 3000);
    for (index, fixture) in fixtures.iter().enumerate() {
        let parts: Vec<&str> = fixture["parts"]
            .as_array()
            .expect("parts array")
            .iter()
            .map(|part| part.as_str().expect("part string"))
            .collect();
        let expected_join = fixture["join"].as_str().expect("join string");
        let first = parts.first().copied().unwrap_or("");
        let expected_normalize = fixture["normalize_of_first"]
            .as_str()
            .expect("normalize string");
        assert_eq!(join(&parts), expected_join, "join fixture {index}");
        assert_eq!(
            normalize(first),
            expected_normalize,
            "normalize fixture {index}"
        );
    }
}
