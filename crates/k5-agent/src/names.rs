//! The names people see. Every one comes from k2-client: the pane's own
//! name ([`PANE_BINARY_NAME`], the brand's, never the crate's) and the
//! product's name.

pub use k2_client::brand::PRODUCT_NAME;
pub use k2_client::daemon_lifecycle::PANE_BINARY_NAME;

/// The provider's name for the status line: the harness as K2 names its
/// presets, with a capital first letter (`grok` → `Grok`).
pub fn provider_label(harness: &str) -> String {
    let mut chars = harness.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pane_never_names_itself_by_its_crate() {
        assert_ne!(PANE_BINARY_NAME, env!("CARGO_PKG_NAME"));
        assert!(!PANE_BINARY_NAME.is_empty() && PANE_BINARY_NAME.len() <= 15);
    }

    #[test]
    fn provider_label_capitalises() {
        assert_eq!(provider_label("grok"), "Grok");
        assert_eq!(provider_label("agy"), "Agy");
        assert_eq!(provider_label(""), "");
    }
}
