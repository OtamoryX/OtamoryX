//! Formatting-only helpers for inspecting historical theme records.
//!
//! No theme generation, merging, embedding, or model work belongs in this module.

use unicode_normalization::UnicodeNormalization;

/// Match historical theme names without introducing semantic aliases or new learned features.
/// Keep the original NFKC, whitespace and case normalization used by the read-only tag lookup.
pub fn normalize_theme_name(value: &str) -> String {
    value
        .nfkc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_name_lookup_preserves_format_normalization_only() {
        assert_eq!(normalize_theme_name("  Ｓｐａｃｅ\tOpera  "), "space opera");
        assert_eq!(normalize_theme_name("多  語"), "多 語");
        assert_ne!(
            normalize_theme_name("Space Opera"),
            normalize_theme_name("Space Adventure")
        );
    }
}
