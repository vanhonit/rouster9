pub fn cline_provider(provider: &str) -> bool {
    let _catalog = crate::catalog::Catalog::load();
    matches!(provider, "cline" | "clinepass")
}
