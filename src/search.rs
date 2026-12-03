/// Lowercases and folds Arabic letter variants so "احمد" matches "أحمد", "مدرسه" matches
/// "مدرسة", and diacritics (tashkeel) are ignored.
pub fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{0640}'))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            'ؤ' => 'و',
            'ئ' => 'ي',
            other => other,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// Names normalized once, so each keystroke is a plain substring scan.
pub struct SearchIndex<T> {
    items: Vec<(String, T)>,
}

impl<T: Clone> SearchIndex<T> {
    pub fn new(items: Vec<T>, name: impl Fn(&T) -> &str) -> Self {
        SearchIndex {
            items: items.into_iter().map(|item| (normalize(name(&item)), item)).collect(),
        }
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<T> {
        let terms: Vec<String> = normalize(query).split_whitespace().map(str::to_owned).collect();
        if terms.is_empty() {
            return Vec::new();
        }
        self.items
            .iter()
            .filter(|(name, _)| terms.iter().all(|t| name.contains(t.as_str())))
            .take(limit)
            .map(|(_, item)| item.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_arabic_variants() {
        assert_eq!(normalize("أحمد"), normalize("احمد"));
        assert_eq!(normalize("مدرسة"), normalize("مدرسه"));
        assert_eq!(normalize("مُحَمَّد"), "محمد");
    }

    #[test]
    fn matches_all_terms_in_any_order() {
        let index = SearchIndex::new(vec!["The Dark Knight".to_string(), "Knight Rider".to_string()], |s| s);
        assert_eq!(index.search("knight dark", 10), vec!["The Dark Knight".to_string()]);
    }
}
