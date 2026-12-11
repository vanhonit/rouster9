//! Proof that proxy-derived headers were stamped by the trusted local peer.

/// Returns true only for a non-empty configured token that matches exactly.
pub fn has_trusted_peer_headers(
    peer_token_env: Option<&str>,
    received_token: Option<&str>,
) -> bool {
    peer_token_env.is_some_and(|expected| !expected.is_empty() && received_token == Some(expected))
}

#[cfg(test)]
mod tests {
    use super::has_trusted_peer_headers;

    #[test]
    fn rejects_absent_wrong_and_empty_tokens() {
        assert!(!has_trusted_peer_headers(None, Some("x")));
        assert!(!has_trusted_peer_headers(Some("token"), None));
        assert!(!has_trusted_peer_headers(Some("token"), Some("wrong")));
        assert!(!has_trusted_peer_headers(Some(""), Some("")));
        assert!(has_trusted_peer_headers(Some("token"), Some("token")));
    }
}
