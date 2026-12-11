//! `node_path_posix` against Node v24 `path.posix` (fixture from gen-posix-join.mjs).
use nr_paths::node_path_posix::{join, normalize};
use serde_json::Value;

#[test]
fn matches_node_v24_posix_fixture() {
    let fixtures: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/posix_join.json")).expect("valid fixture JSON");
    assert!(fixtures.len() >= 3000);
    for (index, fixture) in fixtures.iter().enumerate() {
        let parts: Vec<&str> = fixture["parts"]
            .as_array()
            .expect("parts array")
            .iter()
            .map(|part| part.as_str().expect("part string"))
            .collect();
        let first = parts.first().copied().unwrap_or("");
        assert_eq!(
            join(&parts),
            fixture["join"].as_str().expect("join"),
            "join #{index}"
        );
        assert_eq!(
            normalize(first),
            fixture["normalize_of_first"].as_str().expect("normalize"),
            "normalize #{index}"
        );
    }
}
