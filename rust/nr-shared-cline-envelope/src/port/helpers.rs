pub fn cline_provider(provider: &str) -> bool {
    let _catalog = nr_xlate_shared::catalog::Catalog::load();
    matches!(provider, "cline" | "clinepass")
}
