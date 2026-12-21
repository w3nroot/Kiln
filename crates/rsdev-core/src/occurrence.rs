//! Les occurrences d'un mot ou d'un texte, pour sélectionner « la suivante » et « toutes » comme dans les autres éditeurs.
//!
//! Tout est en octets UTF-8 : c'est ce que l'éditeur donne et attend pour ses sélections.

use std::ops::Range;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Le mot qui contient ou touche `offset`.
pub fn word_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let offset = offset.min(text.len());
    if !text.is_char_boundary(offset) {
        return None;
    }
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_word(c))
        .last()
        .map_or(offset, |(i, _)| i);
    let end = text[offset..]
        .char_indices()
        .find(|&(_, c)| !is_word(c))
        .map_or(text.len(), |(i, _)| offset + i);
    (start < end).then_some(start..end)
}

/// Les occurrences de `needle` dans `text`. Quand `needle` n'est fait que de lettres, chiffres et `_`, seuls les mots
/// entiers comptent (`id` ne trouve pas `valid`) ; sinon, n'importe quel passage.
pub fn all(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let whole = needle.chars().all(is_word);
    text.match_indices(needle)
        .filter(|&(at, _)| {
            !whole || {
                let before = text[..at].chars().next_back();
                let after = text[at + needle.len()..].chars().next();
                !before.is_some_and(is_word) && !after.is_some_and(is_word)
            }
        })
        .map(|(at, found)| at..at + found.len())
        .collect()
}

/// L'occurrence à ajouter après les sélections `selections` (la dernière posée en dernier), en repartant du début du
/// texte au besoin ; `None` s'il n'en reste aucune de libre. Sans texte sélectionné, c'est le mot sous le curseur qui
/// est choisi en premier.
pub fn next(text: &str, selections: &[Range<usize>]) -> Option<Range<usize>> {
    let last = selections.last()?;
    if last.is_empty() {
        return word_at(text, last.start);
    }
    let found = all(text, text.get(last.clone())?);
    let free = |r: &&Range<usize>| {
        !selections
            .iter()
            .any(|s| s.start < r.end && r.start < s.end)
    };
    // D'abord après la dernière sélection, puis depuis le début.
    found
        .iter()
        .filter(free)
        .find(|r| r.start >= last.end)
        .or_else(|| found.iter().find(free))
        .cloned()
}

/// Toutes les occurrences du texte sélectionné, ou du mot sous le curseur.
pub fn every(text: &str, selection: &Range<usize>) -> Vec<Range<usize>> {
    let range = if selection.is_empty() {
        word_at(text, selection.start)
    } else {
        Some(selection.clone())
    };
    range
        .and_then(|r| text.get(r).map(|needle| all(text, needle)))
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init, clippy::cloned_ref_to_slice_refs)]
mod tests {
    use super::*;

    const TEXT: &str = "let id = valid(id); // id\nlet été = id + été;";

    #[test]
    fn a_word_is_found_around_the_cursor() {
        assert_eq!(word_at(TEXT, 5), Some(4..6));
        assert_eq!(word_at(TEXT, 4), Some(4..6));
        assert_eq!(word_at(TEXT, 6), Some(4..6));
        assert_eq!(word_at(TEXT, 3), Some(0..3));
        let accents = TEXT.find("été").unwrap();
        assert_eq!(
            word_at(TEXT, accents + 2),
            Some(accents..accents + "été".len())
        );
        assert_eq!(word_at("a  b", 2), None);
        assert_eq!(word_at("", 0), None);
    }

    #[test]
    fn whole_words_only_for_a_plain_word() {
        let ids = all(TEXT, "id");
        // `valid` ne compte pas.
        assert_eq!(ids.len(), 4);
        assert!(ids.iter().all(|r| &TEXT[r.clone()] == "id"));
        // Un texte avec de la ponctuation se cherche tel quel.
        assert_eq!(all(TEXT, "(id)").len(), 1);
        assert!(all(TEXT, "").is_empty());
    }

    #[test]
    fn the_next_occurrence_follows_the_last_selection_and_wraps() {
        // Rien de sélectionné : le mot sous le curseur.
        assert_eq!(next(TEXT, &[5..5]), Some(4..6));
        // Puis les suivantes, dans l'ordre du texte.
        let first = 4..6;
        let second = next(TEXT, &[first.clone()]).unwrap();
        assert_eq!(&TEXT[second.clone()], "id");
        assert!(second.start > first.end);
        let third = next(TEXT, &[first.clone(), second.clone()]).unwrap();
        assert!(third.start > second.end);
        let fourth = next(TEXT, &[first.clone(), second.clone(), third.clone()]).unwrap();
        // Quand toutes sont prises, plus rien.
        assert_eq!(next(TEXT, &[first, second, third, fourth.clone()]), None);
        // Reprise depuis le début quand la dernière sélection est la dernière occurrence du texte.
        let last = all(TEXT, "id").pop().unwrap();
        assert_eq!(next(TEXT, &[last]), Some(4..6));
    }

    #[test]
    fn every_occurrence_of_the_selection_or_the_word_under_the_cursor() {
        assert_eq!(every(TEXT, &(5..5)).len(), 4);
        assert_eq!(every(TEXT, &(4..6)).len(), 4);
        let accents = TEXT.find("été").unwrap();
        assert_eq!(every(TEXT, &(accents..accents + 5)).len(), 2);
        assert!(every(TEXT, &(2..2)).len() == 2);
        assert!(every("", &(0..0)).is_empty());
    }
}
