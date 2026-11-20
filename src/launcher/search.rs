//! Matching typed text against app names. Names only: no files, no web, no
//! settings, no system index.
//!
//! Built for typing latency. Everything that depends only on the names
//! (lower-casing, word boundaries, initials) is computed once, when the app
//! list changes, into an [`Index`]. A keystroke then costs a few byte
//! comparisons per app and no allocation per app. And because adding to a
//! query can only narrow what it matches, each keystroke usually re-checks
//! only the previous keystroke's matches (see [`Index::rank`]).

/// How well a name matches; lower is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    Exact,
    Prefix,
    WordPrefix,
    Initials,
    Substring,
}

/// One name, prepared for matching.
struct Prepared {
    /// Lower case, whitespace runs collapsed to one space.
    name: String,
    /// Byte offsets in `name` where each word starts. A word is a run of
    /// letters or digits.
    words: Vec<u32>,
    /// The first letter of each word, in order.
    initials: String,
    /// Length in characters, the tie-breaker: shorter names first.
    length: u32,
}

impl Prepared {
    fn new(name: &str) -> Self {
        let name = normalise(name);
        let mut words = Vec::new();
        let mut initials = String::new();
        let mut in_word = false;
        for (offset, c) in name.char_indices() {
            let word = c.is_alphanumeric();
            if word && !in_word {
                words.push(offset as u32);
                initials.push(c);
            }
            in_word = word;
        }
        Self {
            length: name.chars().count() as u32,
            name,
            words,
            initials,
        }
    }

    fn starts_word(&self, term: &str) -> bool {
        self.words
            .iter()
            .any(|&start| self.name[start as usize..].starts_with(term))
    }

    fn tier(&self, query: &Query) -> Option<Tier> {
        let name = self.name.as_str();
        if name == query.text {
            return Some(Tier::Exact);
        }
        if name.starts_with(query.text.as_str()) {
            return Some(Tier::Prefix);
        }
        if let [term] = query.terms.as_slice() {
            if self.starts_word(term) {
                return Some(Tier::WordPrefix);
            }
            if term.chars().nth(1).is_some() && self.initials.starts_with(term.as_str()) {
                return Some(Tier::Initials);
            }
            return name.contains(term.as_str()).then_some(Tier::Substring);
        }
        // Several terms: each must start a word ("stu vis" finds Visual
        // Studio), or failing that appear somewhere in the name.
        if query.terms.iter().all(|term| self.starts_word(term)) {
            Some(Tier::WordPrefix)
        } else if query.terms.iter().all(|term| name.contains(term.as_str())) {
            Some(Tier::Substring)
        } else {
            None
        }
    }
}

struct Query {
    text: String,
    terms: Vec<String>,
}

impl Query {
    fn new(text: &str) -> Self {
        let text = normalise(text);
        let terms = text.split(' ').map(str::to_string).collect();
        Self { text, terms }
    }
}

/// The last search: its normalised text, the candidates it was given, and
/// which of them matched, in the candidates' order.
struct LastSearch {
    query: String,
    candidates: Vec<usize>,
    matched: Vec<usize>,
}

/// The names being searched, prepared once.
#[derive(Default)]
pub struct Index {
    names: Vec<Prepared>,
    last: Option<LastSearch>,
}

impl Index {
    pub fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            names: names.into_iter().map(Prepared::new).collect(),
            last: None,
        }
    }

    /// The `candidates` (positions in the index, in display order) that
    /// match `query`, best first. Ties keep display order after preferring
    /// shorter names, so "Code" comes before "Code - Insiders". An empty
    /// query matches every candidate, in order.
    ///
    /// When `query` extends the previous query over the same candidates,
    /// only the previous matches are checked: a longer query can only match
    /// a subset of what a shorter one did.
    pub fn rank(&mut self, query: &str, candidates: &[usize]) -> Vec<usize> {
        let query = Query::new(query);
        if query.text.is_empty() {
            self.last = None;
            return candidates.to_vec();
        }
        let last = self.last.take().filter(|last| {
            last.candidates.as_slice() == candidates && query.text.starts_with(last.query.as_str())
        });
        let (candidates, pool) = match last {
            Some(last) => (last.candidates, last.matched),
            None => (candidates.to_vec(), candidates.to_vec()),
        };
        // `pool` is in display order either way, so `found` is too.
        let found: Vec<(Tier, u32, usize)> = pool
            .iter()
            .filter_map(|&index| {
                let name = self.names.get(index)?;
                name.tier(&query).map(|tier| (tier, name.length, index))
            })
            .collect();
        let matched = found.iter().map(|&(_, _, index)| index).collect();
        let mut ranked = found;
        // Stable: equal tiers and lengths stay in display order.
        ranked.sort_by_key(|&(tier, length, _)| (tier, length));
        self.last = Some(LastSearch {
            query: query.text,
            candidates,
            matched,
        });
        ranked.into_iter().map(|(_, _, index)| index).collect()
    }
}

/// Lower case, with runs of whitespace collapsed to one space.
fn normalise(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().flat_map(char::to_lowercase));
    }
    out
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

    fn all() -> Vec<usize> {
        (0..NAMES.len()).collect()
    }

    fn search(query: &str) -> Vec<&'static str> {
        let mut index = Index::new(NAMES.iter().copied());
        index
            .rank(query, &all())
            .into_iter()
            .map(|i| NAMES[i])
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
        let mut index = Index::new(["Shredder", "Microsoft Edge"]);
        assert_eq!(index.rank("ed", &[0, 1]), [1, 0]);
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

    #[test]
    fn candidates_limit_the_search_and_keep_their_order() {
        let mut index = Index::new(NAMES.iter().copied());
        // Only the Visual Studios, given in reverse.
        assert_eq!(index.rank("", &[7, 6]), [7, 6]);
        assert_eq!(index.rank("visual", &[7, 6]), [7, 6]);
    }

    /// Typing letter by letter narrows from the last matches; the results
    /// must be exactly what a fresh search gives at every step, including
    /// after deleting letters and switching candidates.
    #[test]
    fn narrowing_gives_the_same_results_as_a_fresh_search() {
        let mut typed = Index::new(NAMES.iter().copied());
        let steps = [
            "v",
            "vi",
            "vis",
            "visu",
            "visual",
            "visual ",
            "visual s",
            "visual st",
            "visual",
            "c",
            "co",
            "cod",
            "code",
            "code ",
            "code -",
            "code - i",
            "co",
            "",
            "e",
            "ed",
            "vs",
            "vsc",
            "vs c",
        ];
        for query in steps {
            assert_eq!(
                typed.rank(query, &all()),
                Index::new(NAMES.iter().copied()).rank(query, &all()),
                "after typing {query:?}"
            );
        }
        // Different candidates must not reuse the last matches.
        assert_eq!(typed.rank("vs c", &[0, 1, 2]), Vec::<usize>::new());
        assert_eq!(typed.rank("ed", &[0, 1, 4]), [4]);
    }

    #[test]
    fn non_ascii_names_match_case_insensitively() {
        let mut index = Index::new(["Éditeur Pro", "Straße Maps"]);
        assert_eq!(index.rank("édi", &[0, 1]), [0]);
        assert_eq!(index.rank("STRAßE", &[0, 1]), [1]);
    }

    /// Run with `cargo test --release -- --ignored --nocapture search_speed`.
    #[test]
    #[ignore]
    fn search_speed() {
        let words = [
            "visual",
            "studio",
            "code",
            "adobe",
            "photoshop",
            "google",
            "chrome",
            "microsoft",
            "edge",
            "steam",
            "discord",
            "blender",
            "python",
            "terminal",
            "calculator",
            "notepad",
        ];
        let names: Vec<String> = (0..10_000)
            .map(|i| {
                format!(
                    "{} {} {} {i}",
                    words[i % 16],
                    words[(i / 16) % 16],
                    words[(i / 256) % 16]
                )
            })
            .collect();
        let started = std::time::Instant::now();
        let mut index = Index::new(names.iter().map(String::as_str));
        let built = started.elapsed();
        let all: Vec<usize> = (0..names.len()).collect();
        let query = "visual studio code";
        let mut worst = std::time::Duration::ZERO;
        let mut total = std::time::Duration::ZERO;
        for end in 1..=query.len() {
            let started = std::time::Instant::now();
            std::hint::black_box(index.rank(&query[..end], &all));
            let took = started.elapsed();
            worst = worst.max(took);
            total += took;
        }
        println!(
            "10,000 names: index built in {built:?}; typing {query:?} letter by letter: \
             worst keystroke {worst:?}, all {} keystrokes {total:?}",
            query.len()
        );
    }
}
