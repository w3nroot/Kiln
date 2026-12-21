//! Faire suivre à des numéros de ligne les modifications d'un texte.

/// Le nouveau numéro (à partir de 0) de la ligne `line` quand `old` devient `new`.
///
/// Les lignes communes du début restent, celles de la fin se décalent ; dans la zone modifiée, une
/// ligne garde sa place tant qu'elle y existe.
pub struct Shift {
    start: usize,
    old_end: usize,
    new_end: usize,
}

impl Shift {
    /// `None` si aucune ligne ne peut avoir bougé.
    pub fn between(old: &str, new: &str) -> Option<Self> {
        let old: Vec<&str> = old.split('\n').collect();
        let new: Vec<&str> = new.split('\n').collect();
        if old.len() == new.len() {
            return None;
        }
        let shorter = old.len().min(new.len());
        // La fin d'abord : une ligne poussée vers le bas reste la même ligne.
        let tail = (0..shorter)
            .take_while(|&i| old[old.len() - 1 - i] == new[new.len() - 1 - i])
            .count();
        let start = (0..shorter - tail)
            .take_while(|&i| old[i] == new[i])
            .count();
        Some(Self {
            start,
            old_end: old.len() - tail,
            new_end: new.len() - tail,
        })
    }

    pub fn apply(&self, line: u32) -> u32 {
        let at = line as usize;
        let moved = if at < self.start {
            at
        } else if at >= self.old_end {
            at - self.old_end + self.new_end
        } else {
            at.min(self.new_end.saturating_sub(1).max(self.start))
        };
        moved as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(old: &str, new: &str, line: u32) -> u32 {
        Shift::between(old, new).map_or(line, |s| s.apply(line))
    }

    #[test]
    fn lines_follow_insertions_and_removals() {
        assert_eq!(moved("a\nb\nc", "x\na\nb\nc", 1), 2);
        assert_eq!(moved("a\nb\nc", "a\nb\nc\n", 1), 1);
        assert_eq!(moved("a\n    b\nc", "a\n    \n    b\nc", 1), 2);
        assert_eq!(moved("a\nfoo bar\nc", "a\nfoo\nbar\nc", 1), 1);
        assert_eq!(moved("a\nb\nc\nd", "a\nd", 3), 1);
        // La ligne supprimée laisse sa marque sur celle qui prend sa place.
        assert_eq!(moved("a\nb\nc", "a\nc", 1), 1);
        assert_eq!(moved("a\nb", "a\nbz", 1), 1);
    }
}
