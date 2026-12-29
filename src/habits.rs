//! What the user picks for what they type, so that it comes first the next time.
//!
//! Inspired by zoxide: picks made often and lately count most. Unlike there, passing over a
//! learned pick for another weakens it, so a changed habit catches up in a pick or two.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::search::{loose, score};
use crate::store;

/// Where habits are kept, in Figaro's folder.
pub const FILE: &str = "habits";
/// Where the ones for emoji are, apart, so that a search for one doesn't weaken a search for the other.
pub const EMOJI_FILE: &str = "emoji-habits";
/// The most habits kept. The weakest go first.
const MAX: usize = 1000;
/// Habits passed over until they're below this are forgotten.
const FAINT: f32 = 0.3;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// How a query relates to a learned one, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Same,
    /// A part of it, or a typing mistake away.
    Close,
    /// It says more, which may be about something else.
    Beyond,
}

/// Something picked for a query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Habit {
    /// In lowercase.
    query: String,
    /// What was picked, by `Row::id`.
    id: String,
    /// How often, less for each time it was passed over.
    count: f32,
    /// When last, in seconds since 1970.
    last: i64,
}

impl Habit {
    /// How strong it is at `now`, by zoxide's steps.
    fn strength(&self, now: i64) -> f32 {
        let recency = match now - self.last {
            ..HOUR => 4.0,
            HOUR..DAY => 2.0,
            age if age < 7 * DAY => 0.5,
            _ => 0.25,
        };
        self.count * recency
    }
}

/// Everything learned.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Habits(Vec<Habit>);

impl Habits {
    /// Reads what was learned before.
    pub fn load(file: &Path) -> Result<Self> {
        if !file.exists() {
            return Ok(Self::default());
        }
        let text = store::decrypt(&fs::read(file).context("couldn't read it")?)?;
        Ok(serde_json::from_slice(&text)?)
    }

    /// Writes what was learned, readable only by this Windows user, as it has what they searched.
    pub fn save(&self, file: &Path) -> Result<()> {
        let text = store::encrypt(&serde_json::to_vec(self)?)?;
        fs::write(file, text).context("couldn't write it")
    }

    /// Learns that `id` was picked for `query`.
    pub fn learn(&mut self, query: &str, id: &str, now: i64) {
        for habit in &mut self.0 {
            let is_alike = closeness(query, &habit.query).is_some_and(|(_, share)| share >= 0.75);
            if habit.id != id && is_alike {
                habit.count /= 2.0;
            }
        }
        self.0.retain(|habit| habit.count >= FAINT);
        let known = self.0.iter_mut().find(|h| h.id == id && h.query == query);
        match known {
            Some(habit) => (habit.count, habit.last) = (habit.count + 1.0, now),
            None => self.0.push(Habit {
                query: query.into(),
                id: id.into(),
                count: 1.0,
                last: now,
            }),
        }
        if self.0.len() > MAX {
            self.0
                .sort_by(|a, b| b.strength(now).total_cmp(&a.strength(now)));
            self.0.truncate(MAX);
        }
    }

    /// Forgets every pick of `id`.
    pub fn forget(&mut self, id: &str) {
        self.0.retain(|habit| habit.id != id);
    }

    /// What was picked with nothing typed, the likeliest first, then the latest.
    pub fn favorites(&self, now: i64) -> Vec<&str> {
        let mut habits: Vec<_> = self.0.iter().filter(|h| h.query.is_empty()).collect();
        habits.sort_by(|a, b| {
            let by_strength = b.strength(now).total_cmp(&a.strength(now));
            by_strength.then(b.last.cmp(&a.last))
        });
        habits.into_iter().map(|h| h.id.as_str()).collect()
    }

    /// Whether `id` was ever learned.
    pub fn knows(&self, id: &str) -> bool {
        self.0.iter().any(|habit| habit.id == id)
    }

    /// What was picked for queries like this one, the likeliest first, and how alike they were.
    pub fn picks(&self, query: &str, now: i64) -> Vec<(&str, Fit)> {
        let mut picks: Vec<(&str, f32, Fit)> = Vec::new();
        for habit in &self.0 {
            let Some((fit, share)) = closeness(query, &habit.query) else {
                continue;
            };
            let strength = share * habit.strength(now);
            match picks.iter_mut().find(|(id, ..)| *id == habit.id) {
                Some(pick) => (pick.1, pick.2) = (pick.1 + strength, pick.2.min(fit)),
                None => picks.push((&habit.id, strength, fit)),
            }
        }
        picks.sort_by(|a, b| b.1.total_cmp(&a.1));
        picks.into_iter().map(|(id, _, fit)| (id, fit)).collect()
    }
}

/// How alike two queries are, as a share of 1, if at all.
fn closeness(query: &str, learned: &str) -> Option<(Fit, f32)> {
    // Picking with nothing typed passes over nothing.
    if query.is_empty() || learned.is_empty() {
        return None;
    }
    if query == learned {
        return Some((Fit::Same, 1.0));
    }
    if learned.starts_with(query) {
        return Some((Fit::Close, 0.75));
    }
    if query.starts_with(learned) {
        return Some((Fit::Beyond, 0.75));
    }
    // Less than this inside another word means nothing.
    if query.chars().count().min(learned.chars().count()) < 3 {
        return None;
    }
    if loose(query, learned).is_some() {
        return Some((Fit::Close, 0.5));
    }
    score(learned, query).map(|_| (Fit::Beyond, 0.5))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The likeliest pick for `query`.
    fn top<'a>(habits: &'a Habits, query: &str, now: i64) -> Option<&'a str> {
        habits.picks(query, now).first().map(|(id, _)| *id)
    }

    #[test]
    fn one_pick_is_enough_for_similar_queries() {
        let mut habits = Habits::default();
        habits.learn("roblox", "player", 0);
        for query in ["roblox", "rob", "r", "robolx", "roblox p", "play roblox"] {
            assert_eq!(top(&habits, query, 60), Some("player"), "{query}");
        }
        for query in ["steam", "ox", "x"] {
            assert_eq!(top(&habits, query, 60), None, "{query}");
        }
    }

    #[test]
    fn a_new_habit_soon_beats_an_old_one() {
        let mut habits = Habits::default();
        for _ in 0..20 {
            habits.learn("roblox", "studio", 0);
        }
        let later = 30 * DAY;
        assert_eq!(top(&habits, "roblox", later), Some("studio"));
        habits.learn("roblox", "player", later);
        habits.learn("roblox", "player", later);
        assert_eq!(top(&habits, "roblox", later), Some("player"));

        // One slip doesn't undo a fresh habit.
        for _ in 0..6 {
            habits.learn("roblox", "player", later);
        }
        habits.learn("roblox", "studio", later);
        assert_eq!(top(&habits, "roblox", later), Some("player"));
    }

    #[test]
    fn favorites_are_the_often_and_lately_picked() {
        let mut habits = Habits::default();
        for (id, now) in [("a", 0), ("a", 0), ("a", 0), ("b", 0), ("c", 1)] {
            habits.learn("", id, now);
        }
        habits.learn("typed", "e", 0);
        assert_eq!(habits.favorites(1), ["a", "c", "b"]);
        habits.learn("", "d", 30 * DAY);
        assert_eq!(habits.favorites(30 * DAY)[..2], ["d", "a"]);
    }

    #[test]
    fn habits_are_kept_privately_and_forgotten_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("habits");
        assert_eq!(Habits::load(&file).unwrap(), Habits::default());
        let mut habits = Habits::default();
        habits.learn("secret", "a", 5);
        habits.save(&file).unwrap();
        let bytes = fs::read(&file).unwrap();
        assert!(!bytes.windows(6).any(|w| w == b"secret"));
        assert_eq!(Habits::load(&file).unwrap(), habits);
        habits.forget("a");
        assert!(!habits.knows("a") && habits.picks("secret", 5).is_empty());
    }

    #[test]
    fn the_weakest_make_room() {
        let mut habits = Habits::default();
        for i in 0..=MAX {
            habits.learn(&format!("{i:04}"), &i.to_string(), i as i64 * DAY);
        }
        assert_eq!(habits.0.len(), MAX);
        assert!(habits.knows(&MAX.to_string()));
    }
}
