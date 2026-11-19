//! Matching typed text against app names. Names only: no files, no web, no
//! settings, no index. Everything is in memory and runs per keystroke.

/// How well a name matches; lower is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    Exact,
    Prefix,
    WordPrefix,
    Initials,
    Substring,
}

/// The positions in `names` that match `query`, best first. Ties keep the
/// order of `names` after preferring shorter names, so "Code" comes before
/// "Code - Insiders". An empty query matches everything in order.
pub fn rank<'a>(query: &str, names: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let query = normalise(query);
    let mut matches: Vec<(Tier, usize, usize)> = names
        .into_iter()
        .enumerate()
        .filter_map(|(index, name)| {
            if query.is_empty() {
                return Some((Tier::Exact, 0, index));
            }
            let name = normalise(name);
            tier(&query, &name).map(|tier| (tier, name.chars().count(), index))
        })
        .collect();
    if !query.is_empty() {
        matches.sort();
    }
    matches.into_iter().map(|(_, _, index)| index).collect()
}

fn tier(query: &str, name: &str) -> Option<Tier> {
    if name == query {
        return Some(Tier::Exact);
    }
    if name.starts_with(query) {
        return Some(Tier::Prefix);
    }
    let words = words(name);
    let terms: Vec<&str> = query.split(' ').collect();
    if let [term] = terms.as_slice() {
        if words.iter().any(|word| word.starts_with(term)) {
            return Some(Tier::WordPrefix);
        }
        if term.chars().count() >= 2 && initials(&words).starts_with(term) {
            return Some(Tier::Initials);
        }
        return name.contains(term).then_some(Tier::Substring);
    }
    // Several terms: each must start a word ("stu vis" finds Visual Studio),
    // or failing that appear somewhere in the name.
    if terms
        .iter()
        .all(|term| words.iter().any(|word| word.starts_with(term)))
    {
        Some(Tier::WordPrefix)
    } else if terms.iter().all(|term| name.contains(term)) {
        Some(Tier::Substring)
    } else {
        None
    }
}

/// Lower case, with runs of whitespace collapsed to one space.
fn normalise(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Words split on anything that is not a letter or digit.
fn words(name: &str) -> Vec<&str> {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect()
}

fn initials(words: &[&str]) -> String {
    words
        .iter()
        .filter_map(|word| word.chars().next())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &[
        "Calculator",
        "Code - Insiders",
        "Code",
        "Google Chrome",
        "Microsoft Edge",
        "Notepad",
        "Visual Studio Code",
        "Visual Studio 2022",
    ];

    fn search(query: &str) -> Vec<&'static str> {
        rank(query, NAMES.iter().copied())
            .into_iter()
            .map(|index| NAMES[index])
            .collect()
    }

    #[test]
    fn empty_query_keeps_everything_in_order() {
        assert_eq!(search(""), NAMES);
        assert_eq!(search("   "), NAMES);
    }

    #[test]
    fn exact_then_prefix_then_word_prefix() {
        assert_eq!(
            search("code"),
            ["Code", "Code - Insiders", "Visual Studio Code"]
        );
    }

    #[test]
    fn matching_ignores_case_and_extra_spaces() {
        assert_eq!(search("  NOTE  "), ["Notepad"]);
    }

    #[test]
    fn word_prefix_beats_substring() {
        let names = ["Shredder", "Microsoft Edge"];
        assert_eq!(rank("ed", names), [1, 0]);
    }

    #[test]
    fn initials_find_multi_word_names() {
        assert_eq!(search("vsc"), ["Visual Studio Code"]);
        assert_eq!(search("gc"), ["Google Chrome"]);
    }

    #[test]
    fn several_terms_must_all_match() {
        assert_eq!(
            search("stu vis"),
            ["Visual Studio Code", "Visual Studio 2022"]
        );
        assert_eq!(search("visual 2022"), ["Visual Studio 2022"]);
        assert!(search("visual chrome").is_empty());
    }

    #[test]
    fn no_match_is_empty() {
        assert!(search("zzz").is_empty());
    }
}
