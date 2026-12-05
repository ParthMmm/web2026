//! Tags: short labels the owner gives photos to group them. The library and the photo API keep
//! one tag per label, whatever its case or spacing, so both follow the rules here.

use crate::single_line;
use unicode_normalization::UnicodeNormalization;

/// The API refuses a longer label, in characters.
pub const TAG_LABEL_LIMIT: usize = 64;

/// The label the library keeps for `text`: NFC, one line, single spaces, and none when it is
/// empty or longer than [`TAG_LABEL_LIMIT`].
pub fn clean_tag(text: &str) -> Option<String> {
    let label = normalized(text);
    let length = label.chars().count();
    (length > 0 && length <= TAG_LABEL_LIMIT).then_some(label)
}

/// What two spellings of one tag share: the cleaned label, lowercased.
pub fn tag_key(label: &str) -> String {
    normalized(label).to_lowercase()
}

/// `text` in Unicode NFC on one line with single spaces, as the photo API normalizes a label.
fn normalized(text: &str) -> String {
    single_line(&text.nfc().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_one_line_with_single_spaces_and_fits_the_api_limit() {
        assert_eq!(
            clean_tag("  Street \n  Photos "),
            Some("Street Photos".into())
        );
        assert_eq!(clean_tag(" \t "), None);
        assert_eq!(
            clean_tag(&"é".repeat(TAG_LABEL_LIMIT))
                .unwrap()
                .chars()
                .count(),
            64
        );
        assert_eq!(clean_tag(&"x".repeat(TAG_LABEL_LIMIT + 1)), None);
    }

    #[test]
    fn two_spellings_of_one_label_share_a_key() {
        assert_eq!(tag_key("Street  Photos"), tag_key(" street photos "));
        assert_ne!(tag_key("Sea"), tag_key("Seas"));
    }

    #[test]
    fn a_word_final_capital_sigma_lowercases_to_final_sigma() {
        assert_eq!(tag_key("ΟΔΟΣ"), "οδος");
        assert_eq!(tag_key("ΟΔΟΣ"), tag_key("οδος"));
    }

    #[test]
    fn composed_and_decomposed_spellings_are_one_label() {
        let composed = "Caf\u{e9}";
        let decomposed = "Cafe\u{301}";
        assert_eq!(clean_tag(decomposed), Some(composed.into()));
        assert_eq!(tag_key(decomposed), tag_key(composed));
    }
}
