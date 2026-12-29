//! Finding emoji by name, or by what they mean.

use std::collections::HashMap;
use std::sync::LazyLock;

use emojis::Emoji;

use crate::search::{best, loose, score};

/// Each emoji's search tags, separated by tabs.
static TAGS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    include_str!("emoji.txt")
        .lines()
        .skip_while(|line| *line != "---")
        .filter_map(|line| line.split_once('\t'))
        .filter_map(|(emoji, tags)| Some((emojis::get(emoji)?.as_str(), tags)))
        .collect()
});

/// Up to `limit` emoji matching the lowercase `query`, best first, or the first ones if it's empty.
///
/// A typing mistake is only allowed for when nothing matches without one.
pub fn find(query: &str, limit: usize) -> Vec<&'static Emoji> {
    let all: Vec<_> = emojis::iter().collect();
    let hits = best(&all, limit, |e| rank(query, e));
    let hits = if hits.is_empty() {
        best(&all, limit, |e| {
            tags(e).filter_map(|tag| loose(query, tag)).max()
        })
    } else {
        hits
    };
    hits.into_iter().copied().collect()
}

/// Scores `emoji` for `query` on the scale of `score`, or `None` if it doesn't match.
///
/// Only a whole name beats a whole tag or word, so "lol" finds laughter before a lollipop.
fn rank(query: &str, emoji: &Emoji) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let names: Vec<_> = emoji
        .shortcodes()
        .map(|code| code.replace('_', " "))
        .chain([emoji.name().to_lowercase()])
        .collect();
    let name = names.iter().filter_map(|name| score(query, name)).max();
    let has_word = |word: &str| {
        tags(emoji)
            .flat_map(str::split_whitespace)
            .any(|tag| tag.starts_with(word))
    };
    let meaning = if tags(emoji).any(|tag| tag == query) {
        // Those with the query in their name too come first, and stay below a whole name.
        Some(900 + name.unwrap_or_default().min(800) / 10)
    } else if names.iter().flat_map(|n| n.split(' ')).any(|w| w == query) {
        Some(900)
    } else {
        query.split_whitespace().all(has_word).then_some(200)
    };
    name.max(meaning)
}

/// The search tags of `emoji`.
fn tags(emoji: &Emoji) -> impl Iterator<Item = &'static str> {
    let tags = TAGS.get(emoji.as_str()).copied().unwrap_or_default();
    tags.split('\t').filter(|tag| !tag.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The emoji found for `query`, best first.
    fn found(query: &str) -> Vec<&'static str> {
        find(query, 40).into_iter().map(Emoji::as_str).collect()
    }

    #[test]
    fn feelings_find_emoji_without_the_word_in_their_name() {
        for (query, emoji) in [
            ("happy", "😀"),
            ("smile", "😊"),
            ("sad", "😢"),
            ("happy face", "😀"),
            ("hapyp", "😀"),
        ] {
            assert!(found(query).contains(&emoji), "{query}: {:?}", found(query));
        }
        assert!(found("qqqqqq").is_empty());
    }

    #[test]
    fn whole_names_come_first_then_whole_tags() {
        for (query, emoji) in [
            ("fire", "🔥"),
            ("thumbs up", "👍"),
            ("tada", "🎉"),
            ("lol", "😆"),
        ] {
            assert_eq!(found(query).first(), Some(&emoji), "{query}");
        }
    }

    #[test]
    fn the_obvious_ones_are_near_the_top() {
        for (query, emoji) in [
            ("party", "🎉"),
            ("money", "💰"),
            ("love", "❤️"),
            ("car", "🚗"),
        ] {
            let top: Vec<_> = found(query).into_iter().take(25).collect();
            assert!(top.contains(&emoji), "{query}: {top:?}");
        }
    }

    #[test]
    fn nearly_every_emoji_has_tags() {
        let bare: Vec<_> = emojis::iter()
            .filter(|e| tags(e).next().is_none())
            .collect();
        assert!(bare.len() < 40, "{bare:?}");
    }

    /// Prints what common searches find: `cargo test emoji_searches -- --ignored --nocapture`.
    #[test]
    #[ignore = "for looking at"]
    fn emoji_searches() {
        for query in [
            "happy",
            "smile",
            "smiling",
            "sad",
            "angry",
            "laugh",
            "laughing",
            "lol",
            "love",
            "cry",
            "crying",
            "party",
            "celebrate",
            "cool",
            "tired",
            "sleepy",
            "sick",
            "scared",
            "shocked",
            "money",
            "food",
            "cat",
            "car",
            "work",
            "yes",
            "no",
            "ok",
            "thanks",
            "sorry",
            "think",
            "good luck",
            "malaysia",
            ":d",
            "+1",
            "excited",
            "bored",
            "hapy",
        ] {
            println!(
                "{query:10} {}",
                found(query)[..found(query).len().min(14)].join(" ")
            );
        }
    }
}
