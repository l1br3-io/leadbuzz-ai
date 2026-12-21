//! The phone number as the app stores it: E.164.

/// The most digits E.164 has after the `+`.
const MAX_DIGITS: usize = 15;

/// A phone number as a person typed it, with what is not the number taken
/// out: spaces, dashes, dots, and brackets. Nothing else, so a number with no
/// country code is still without one, and whatever else is odd in it stays,
/// for [`is_e164`] to refuse.
pub fn normalize_phone(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '.' | '(' | ')' | '[' | ']'))
        .collect()
}

/// Whether `phone` is E.164: `+`, then 1 to 15 digits that do not start with 0.
pub fn is_e164(phone: &str) -> bool {
    let Some(digits) = phone.strip_prefix('+') else {
        return false;
    };

    let mut seen = 0;
    for digit in digits.chars() {
        match digit {
            '1'..='9' => seen += 1,
            '0' if seen > 0 => seen += 1,
            _ => return false,
        }
        if seen > MAX_DIGITS {
            return false;
        }
    }
    seen > 0
}
