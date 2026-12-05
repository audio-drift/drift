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
    fn pairs(list: &[Genre]) -> Vec<(&str, &str)> {
        list.iter().map(|g| (g.title.as_str(), g.section.as_str())).collect()
    }
    let plan = merge_plan(&pairs(catalog), &pairs(genres));
    let mut old = std::mem::take(catalog).into_iter().map(Some).collect::<Vec<_>>();
    catalog.extend(plan.into_iter().map(|slot| match slot {
        MergeSlot::Catalog(i) => old[i].take().unwrap_or_default(),
        MergeSlot::Added(i) => Genre { region: region.to_owned(), ..genres[i].clone() },
    }));
}

/// Where each genre of a merged catalog comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeSlot {
    /// The catalog's own genre at this index.
    Catalog(usize),
    /// The added list's genre at this index.
    Added(usize),
}

/// The order [`merge_genres`] would leave, from `(title, section)` pairs
/// alone, so a caller that keeps its genres elsewhere (the C++ app) can
/// rebuild its list without handing over every field.
///
/// ```
/// use drift_core::genres::{MergeSlot, merge_plan};
/// let plan = merge_plan(&[("Chill", "Moods"), ("Pop", "Genres")], &[("POP", "Genres"), ("Focus", "Moods")]);
/// assert_eq!(plan, [MergeSlot::Catalog(0), MergeSlot::Added(1), MergeSlot::Catalog(1)]);
/// ```
pub fn merge_plan(catalog: &[(&str, &str)], genres: &[(&str, &str)]) -> Vec<MergeSlot> {
    let mut merged: Vec<(&str, &str, MergeSlot)> =
        catalog.iter().enumerate().map(|(i, &(title, section))| (title, section, MergeSlot::Catalog(i))).collect();
    for (i, &(title, section)) in genres.iter().enumerate() {
        if merged.iter().any(|other| eq_ignore_case(other.0, title)) {
            continue;
        }
        let at = merged.iter().rposition(|other| other.1 == section).map_or(merged.len(), |j| j + 1);
        merged.insert(at, (title, section, MergeSlot::Added(i)));
    }
    merged.into_iter().map(|(_, _, slot)| slot).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_skips_duplicates_within_the_added_list() {
        let plan = merge_plan(&[], &[("Rock", "G"), ("ROCK", "G"), ("Jazz", "M"), ("Pop", "G")]);
        assert_eq!(plan, [MergeSlot::Added(0), MergeSlot::Added(3), MergeSlot::Added(2)]);
    }
}
