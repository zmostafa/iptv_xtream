//! Turning provider values into something fit to show.
//!
//! Panels fill missing fields with placeholders ("", "0", "null", "N/A", "00:00:00", "[]"),
//! so views go through these helpers and simply hide a field that has no real value.

/// The trimmed value, or `None` when it is empty or a placeholder.
pub fn present(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    let placeholder = matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "" | "0" | "0.0" | "null" | "none" | "nil" | "n/a" | "na" | "-" | "[]" | "{}" | "00:00" | "00:00:00"
    );
    (!placeholder).then_some(trimmed)
}

/// An http(s) image URL, or `None`.
pub fn image_url(value: &str) -> Option<&str> {
    present(value).filter(|v| v.starts_with("http://") || v.starts_with("https://"))
}

/// First plausible year (1900–2099) in `release`, falling back to one in `name`
/// (titles like "خاص بالنساء ( 2023 )").
pub fn year(release: &str, name: &str) -> Option<u16> {
    fn find(text: &str) -> Option<u16> {
        let bytes = text.as_bytes();
        let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
        (0..bytes.len().saturating_sub(3)).find_map(|i| {
            let whole = (i..i + 4).all(digit) && !(i > 0 && digit(i - 1)) && !digit(i + 4);
            let year: u16 = whole.then(|| text[i..i + 4].parse().ok()).flatten()?;
            (1900..2100).contains(&year).then_some(year)
        })
    }
    find(release).or_else(|| find(name))
}

/// Rating out of 10 from the 10-point string or the 5-point number, whichever is set.
pub fn rating10(rating: &str, rating_5based: f32) -> Option<f32> {
    let from_text = present(rating)
        .and_then(|r| r.replace(',', ".").parse::<f32>().ok())
        .filter(|r| *r > 0.0 && *r <= 10.0);
    from_text
        .or_else(|| (rating_5based > 0.0 && rating_5based <= 5.0).then_some(rating_5based * 2.0))
}

/// "1h 49m" from "01:49:21", or from seconds when the text is missing.
pub fn duration(text: &str, seconds: u64) -> Option<String> {
    let seconds = present(text)
        .and_then(|t| {
            let parts: Vec<u64> = t.split(':').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
            match parts[..] {
                [h, m, s] => Some(h * 3600 + m * 60 + s),
                [m, s] => Some(m * 60 + s),
                _ => None,
            }
        })
        .unwrap_or(seconds);
    let (h, m) = (seconds / 3600, (seconds / 60) % 60);
    match (h, m) {
        (0, 0) => None,
        (0, m) => Some(format!("{m}m")),
        (h, 0) => Some(format!("{h}h")),
        (h, m) => Some(format!("{h}h {m}m")),
    }
}

/// True when most letters in `text` are Arabic script.
pub fn is_arabic(text: &str) -> bool {
    let (mut arabic, mut other) = (0usize, 0usize);
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        if matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{08A0}'..='\u{08FF}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}') {
            arabic += 1;
        } else {
            other += 1;
        }
    }
    arabic > other
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_detection() {
        assert!(is_arabic("مغامرات مجموعة من الأصدقاء في New York"));
        assert!(!is_arabic("A thief who steals corporate secrets"));
        assert!(!is_arabic(""));
    }

    #[test]
    fn placeholders_are_missing() {
        for v in ["", " ", "0", "null", "N/A", "00:00:00", "[]"] {
            assert_eq!(present(v), None, "{v:?}");
        }
        assert_eq!(present(" Drama "), Some("Drama"));
    }

    #[test]
    fn years() {
        assert_eq!(year("2023-12-22", ""), Some(2023));
        assert_eq!(year("", "خاص بالنساء ( 2023 )"), Some(2023));
        assert_eq!(year("", "Blade Runner 2049"), Some(2049));
        assert_eq!(year("", "Room 12345"), None);
        assert_eq!(year("", "044-Friends"), None);
    }

    #[test]
    fn ratings() {
        assert_eq!(rating10("0", 0.0), None);
        assert_eq!(rating10("7.9", 0.0), Some(7.9));
        assert_eq!(rating10("", 4.5), Some(9.0));
        assert_eq!(rating10("85", 0.0), None);
    }

    #[test]
    fn durations() {
        assert_eq!(duration("01:49:21", 0).as_deref(), Some("1h 49m"));
        assert_eq!(duration("", 6561).as_deref(), Some("1h 49m"));
        assert_eq!(duration("00:00:00", 0), None);
        assert_eq!(duration("45:10", 0).as_deref(), Some("45m"));
    }
}
