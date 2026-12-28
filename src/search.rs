//! Matching a query against names.

/// Scores how well `query` matches `name`, both lowercase, or `None` if it doesn't.
///
/// Best first: the whole name, its start, the start of a word, the words' initials, anywhere.
/// Shorter names win ties. Otherwise every word of the query has to appear somewhere.
pub fn score(query: &str, name: &str) -> Option<i32> {
    let words = || {
        name.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
    };
    let rank = if name == query {
        1000
    } else if name.starts_with(query) {
        800
    } else if name
        .match_indices(query)
        .any(|(i, _)| name[..i].ends_with(|c: char| !c.is_alphanumeric()))
    {
        600
    } else if query.chars().count() > 1
        && words()
            .filter_map(|w| w.chars().next())
            .collect::<String>()
            .starts_with(query)
    {
        500
    } else if name.contains(query) {
        400
    } else if query.split_whitespace().all(|word| name.contains(word)) {
        300
    } else {
        return None;
    };
    Some(rank - name.chars().count().min(99) as i32)
}

/// Like `score`, but also accepts a typing mistake, below every real match.
pub fn loose(query: &str, name: &str) -> Option<i32> {
    score(query, name).or_else(|| {
        let query: Vec<char> = query.chars().collect();
        let allowed = match query.len() {
            0..4 => return None,
            4..8 => 1,
            _ => 2,
        };
        let words = name.split(|c: char| !c.is_alphanumeric());
        let is_close = words
            .chain([name])
            .any(|word| is_near(&query, word, allowed));
        is_close.then(|| 200 - name.chars().count().min(99) as i32)
    })
}

/// Whether `word` starts with `query` after at most `allowed` letters are swapped with their
/// neighbour, changed, added or left out.
fn is_near(query: &[char], word: &str, allowed: usize) -> bool {
    let word: Vec<char> = word.chars().take(query.len() + allowed).collect();
    // Mistakes in the first letter are rare, and allowing them matches far too much.
    if word.first() != query.first() {
        return false;
    }
    // Edit distances from the query's start to each start of the word: two rows back, and one.
    let mut older = vec![0; word.len() + 1];
    let mut last: Vec<usize> = (0..=word.len()).collect();
    for i in 1..=query.len() {
        let mut row = vec![i];
        for j in 1..=word.len() {
            let changed = usize::from(query[i - 1] != word[j - 1]);
            let mut cost = (last[j - 1] + changed).min(last[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && query[i - 1] == word[j - 2] && query[i - 2] == word[j - 1] {
                cost = cost.min(older[j - 2] + 1);
            }
            row.push(cost);
        }
        older = std::mem::replace(&mut last, row);
    }
    last.iter().any(|cost| *cost <= allowed)
}

/// The kind of match behind a `score`, without the name's length: higher is better.
pub fn tier(score: i32) -> i32 {
    // The length takes off less than 100, and every kind is at least 100 apart.
    score.div_euclid(100)
}

/// The `limit` best of `items` for `query`, by `score` of each item, best first. Ties keep order.
pub fn best<T>(items: &[T], limit: usize, score: impl Fn(&T) -> Option<i32>) -> Vec<&T> {
    let mut hits: Vec<_> = items
        .iter()
        .filter_map(|item| Some((score(item)?, item)))
        .collect();
    hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    hits.into_iter().take(limit).map(|(_, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_mistakes_still_match() {
        for (query, name) in [
            ("calude", "claude"),
            ("setings", "settings"),
            ("chrme", "google chrome"),
            ("terminla", "terminal"),
            ("visaul stduio", "visual studio code"),
        ] {
            assert!(loose(query, name) < score(&name[..1], name), "{query}");
            assert!(loose(query, name).is_some(), "{query}");
        }
        for (query, name) in [("zne", "zen"), ("claude", "clock"), ("lock", "slack")] {
            assert_eq!(loose(query, name), None, "{query}");
        }
    }

    #[test]
    fn better_matches_come_first() {
        let names = ["unzen", "file zen", "zen private browsing", "zen", "notes"];
        assert_eq!(
            best(&names, 9, |n| score("zen", n)),
            [&"zen", &"zen private browsing", &"file zen", &"unzen"]
        );
    }

    #[test]
    fn initials_and_scattered_words_match() {
        assert!(score("vsc", "visual studio code").is_some());
        assert!(score("code visual", "visual studio code").is_some());
        assert!(score("vscx", "visual studio code").is_none());
        // Names outside ASCII don't break the slicing.
        assert!(score("é", "café é").is_some());
    }
}
