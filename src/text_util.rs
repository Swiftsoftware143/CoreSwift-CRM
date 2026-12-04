//! Byte-safe text clipping.
//!
//! Rust slices a `str` by BYTE index, and `&s[..n]` panics when byte `n` falls inside a
//! multi-byte character. Several names in this app are cut to a byte budget before they are
//! stored or logged (`FS-<company>` workspace names, a lead name, an email preview), and those
//! strings are CUSTOMER text: `Café`, `Ñandú`, `München`, an emoji. A cut landing mid-character
//! used to panic the handler — measured 2026-12-04: the cross-app tag-sync door answered nothing
//! at all (connection closed, no response) for a company name whose 30th byte was the second byte
//! of `é`, so a FunnelSwift lead simply never reached CoreSwift.
//!
//! [`clip`] keeps the byte budget and the exact prefix for every input it clipped before; it only
//! moves the cut BACK to the nearest character boundary, which is the behaviour every caller
//! meant.

/// The longest prefix of `s` that is at most `max_bytes` bytes AND ends on a character boundary.
///
/// Returns `s` unchanged when it already fits. Never panics, whatever the input.
pub fn clip(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::clip;

    #[test]
    fn short_text_is_untouched() {
        assert_eq!(clip("Café Cubano", 60), "Café Cubano");
    }

    #[test]
    fn ascii_is_cut_at_the_byte_budget() {
        assert_eq!(clip(&"a".repeat(100), 30), "a".repeat(30));
    }

    #[test]
    fn cut_inside_a_multibyte_char_moves_back_one_char() {
        // 29 ASCII bytes then 'é' (2 bytes): byte 30 is the SECOND byte of 'é'.
        let s = format!("{}é{}", "A".repeat(29), "rest");
        assert_eq!(clip(&s, 30), "A".repeat(29));
        assert!(clip(&s, 30).is_char_boundary(clip(&s, 30).len()));
    }

    #[test]
    fn an_exact_boundary_is_kept() {
        // 'é' ends at byte 30, so 30 is a boundary and the whole prefix survives.
        let s = format!("{}é{}", "A".repeat(28), "rest");
        assert_eq!(clip(&s, 30), format!("{}é", "A".repeat(28)));
    }

    #[test]
    fn a_budget_smaller_than_one_char_yields_empty() {
        assert_eq!(clip("é", 1), "");
        assert_eq!(clip("😀😀", 3), "");
    }

    #[test]
    fn every_prefix_is_valid_utf8() {
        for text in ["Ñandú Café", "😀 emoji lead", "München GmbH", "東京商事"] {
            for n in 0..=text.len() {
                let out = clip(text, n);
                assert!(out.len() <= n);
                assert!(std::str::from_utf8(out.as_bytes()).is_ok());
            }
        }
    }
}
