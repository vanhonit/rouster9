/// `src/app/api/init/route.js`: response body returned by GET.
pub const BODY: &str = "Initialized";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_body_matches_route() {
        assert_eq!(BODY, "Initialized");
    }
}
