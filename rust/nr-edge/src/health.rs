/// `src/app/api/health/route.js`: CORS headers in object insertion order.
pub const CORS_HEADERS: [(&str, &str); 3] = [
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, OPTIONS"),
    ("Access-Control-Allow-Headers", "*"),
];

/// `src/app/api/health/route.js`: JSON body returned by GET.
pub const GET_BODY: &str = "{\"ok\":true}";

/// `src/app/api/health/route.js`: status returned by OPTIONS.
pub const OPTIONS_STATUS: u16 = 204;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_constants_match_route() {
        assert_eq!(CORS_HEADERS[0], ("Access-Control-Allow-Origin", "*"));
        assert_eq!(
            CORS_HEADERS[1],
            ("Access-Control-Allow-Methods", "GET, OPTIONS")
        );
        assert_eq!(CORS_HEADERS[2], ("Access-Control-Allow-Headers", "*"));
        assert_eq!(GET_BODY, "{\"ok\":true}");
        assert_eq!(OPTIONS_STATUS, 204);
    }
}
