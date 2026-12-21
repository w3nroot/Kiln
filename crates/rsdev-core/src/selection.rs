//! Élargir la sélection d'un cran, d'après les plages que donne le serveur de langage.

use std::ops::Range;

/// La plus petite plage qui contient la sélection et la dépasse. Les plages vont de l'intérieur
/// vers l'extérieur.
pub fn expand(ranges: &[Range<usize>], selection: &Range<usize>) -> Option<Range<usize>> {
    ranges
        .iter()
        .find(|r| r.start <= selection.start && r.end >= selection.end && *r != selection)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_step_takes_the_next_surrounding_range() {
        let ranges = [4..7, 4..7, 3..9, 0..20];
        assert_eq!(expand(&ranges, &(5..5)), Some(4..7));
        assert_eq!(expand(&ranges, &(4..7)), Some(3..9));
        assert_eq!(expand(&ranges, &(0..20)), None);
    }
}
