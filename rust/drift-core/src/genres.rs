//! Merging the mood and genre catalogs of several regions.

use crate::fold::eq_ignore_case;
use crate::model::Genre;

/// Adds another region's genres to a catalog, skipping any whose title the
/// catalog already has (case-insensitively, as Qt compares). Each new genre
/// goes after the last of its section, or into a new section at the end,
/// and is marked with `region`.
///
/// ```
/// use drift_core::{Genre, merge_genres};
/// let g = |title: &str, section: &str| Genre { title: title.into(), section: section.into(), ..Genre::default() };
/// let mut catalog = vec![g("Chill", "Moods"), g("Pop", "Genres")];
/// merge_genres(&mut catalog, &[g("POP", "Genres"), g("Focus", "Moods"), g("Hip-hop", "Genres")], "US");
/// let titles: Vec<_> = catalog.iter().map(|g| g.title.as_str()).collect();
/// assert_eq!(titles, ["Chill", "Focus", "Pop", "Hip-hop"]);
/// assert_eq!(catalog[1].region, "US");
/// ```
pub fn merge_genres(catalog: &mut Vec<Genre>, genres: &[Genre], region: &str) {
    for genre in genres {
        if catalog.iter().any(|other| eq_ignore_case(&other.title, &genre.title)) {
            continue;
        }
        let at = catalog.iter().rposition(|other| other.section == genre.section).map_or(catalog.len(), |j| j + 1);
        catalog.insert(at, Genre { region: region.to_owned(), ..genre.clone() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_duplicates_within_the_added_list() {
        let g = |title: &str, section: &str| Genre { title: title.into(), section: section.into(), ..Genre::default() };
        let mut catalog = Vec::new();
        merge_genres(&mut catalog, &[g("Rock", "G"), g("ROCK", "G"), g("Jazz", "M"), g("Pop", "G")], "US");
        let titles: Vec<_> = catalog.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["Rock", "Pop", "Jazz"]);
    }
}
