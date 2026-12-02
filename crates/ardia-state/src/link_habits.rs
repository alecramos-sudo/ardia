use crate::air_traffic::{Rule, page_site};
use crate::ids::{ProfileId, RuleId};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

pub const DOCUMENT: &str = "link-habits.json";
pub const VERSION: u64 = 1;
pub const MAX_SITES: usize = 200;
pub const LEARN_AFTER: u32 = 2;
pub const MAX_UNDOS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Habit {
    pub profile_id: ProfileId,
    pub times: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LearnedRoute {
    pub rule: RuleId,
    pub site: String,
    pub profile_id: ProfileId,
    pub replaced: Vec<(usize, Rule)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkHabits {
    sites: IndexMap<String, Habit>,
    learned: Vec<LearnedRoute>,
}

impl LinkHabits {
    pub fn from_value(doc: &Value) -> LinkHabits {
        let sites: Vec<(String, Habit)> = doc
            .get("sites")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(site, habit)| Some((site.clone(), habit_of(site, habit)?)))
            .collect();
        let skip = sites.len().saturating_sub(MAX_SITES);
        LinkHabits {
            sites: sites.into_iter().skip(skip).collect(),
            learned: Vec::new(),
        }
    }

    pub fn to_value(&self) -> Value {
        let sites: Map<String, Value> = self
            .sites
            .iter()
            .map(|(site, habit)| {
                (
                    site.clone(),
                    json!({"profileId": habit.profile_id.as_str(), "times": habit.times}),
                )
            })
            .collect();
        json!({"sites": sites, "version": VERSION})
    }

    pub fn habit(&self, site: &str) -> Option<&Habit> {
        self.sites.get(site)
    }

    pub fn note_send(&mut self, site: &str, profile: &ProfileId) -> bool {
        let before = self.sites.shift_remove(site);
        let times = match before {
            Some(habit) if &habit.profile_id == profile => habit.times + 1,
            _ => 1,
        };
        if times >= LEARN_AFTER {
            return true;
        }
        while self.sites.len() >= MAX_SITES {
            self.sites.shift_remove_index(0);
        }
        self.sites.insert(
            site.to_owned(),
            Habit {
                profile_id: profile.clone(),
                times,
            },
        );
        false
    }

    pub fn forget_profile(&mut self, profile: &ProfileId) -> bool {
        let before = self.sites.len();
        self.sites.retain(|_, habit| &habit.profile_id != profile);
        before != self.sites.len()
    }

    pub fn remember(&mut self, learned: LearnedRoute) {
        self.learned.retain(|l| l.rule != learned.rule);
        self.learned.push(learned);
        let extra = self.learned.len().saturating_sub(MAX_UNDOS);
        self.learned.drain(..extra);
    }

    pub fn learned(&self, rule: &str) -> Option<&LearnedRoute> {
        self.learned.iter().find(|l| l.rule == rule)
    }

    pub fn take_learned(&mut self, rule: &str) -> Option<LearnedRoute> {
        let at = self.learned.iter().position(|l| l.rule == rule)?;
        Some(self.learned.remove(at))
    }
}

fn habit_of(site: &str, habit: &Value) -> Option<Habit> {
    if page_site(&format!("https://{site}/")).as_deref() != Some(site) {
        return None;
    }
    let fields = habit.as_object()?;
    let profile = fields
        .get("profileId")?
        .as_str()
        .filter(|p| !p.is_empty())?;
    let times = fields.get("times")?.as_u64()?;
    let times = u32::try_from(times)
        .ok()
        .filter(|t| (1..LEARN_AFTER).contains(t))?;
    Some(Habit {
        profile_id: ProfileId::new(profile),
        times,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sites_count_restarts_when_the_profile_changes_and_the_second_send_in_a_row_learns() {
        let (work, home) = (ProfileId::new("work"), ProfileId::new("home"));
        let mut habits = LinkHabits::default();
        assert!(!habits.note_send("github.com", &work));
        assert_eq!(habits.habit("github.com").map(|h| h.times), Some(1));
        assert!(!habits.note_send("github.com", &home));
        assert_eq!(
            habits.habit("github.com").map(|h| h.profile_id.clone()),
            Some(home.clone())
        );
        assert!(!habits.note_send("github.com", &work));
        assert!(habits.note_send("github.com", &work));
        assert_eq!(
            habits.habit("github.com"),
            None,
            "a learned site is forgotten"
        );
    }

    #[test]
    fn at_most_two_hundred_sites_are_kept_and_the_oldest_goes_first() {
        let work = ProfileId::new("work");
        let mut habits = LinkHabits::default();
        for i in 0..=MAX_SITES {
            habits.note_send(&format!("s{i}.example"), &work);
        }
        assert_eq!(habits.sites.len(), MAX_SITES);
        assert!(habits.habit("s0.example").is_none());
        assert_eq!(
            habits.sites.keys().last().map(String::as_str),
            Some(format!("s{MAX_SITES}.example").as_str())
        );
    }

    #[test]
    fn the_document_round_trips_and_drops_what_it_cant_use() {
        let work = ProfileId::new("work");
        let mut habits = LinkHabits::default();
        habits.note_send("github.com", &work);
        let doc = habits.to_value();
        assert_eq!(
            doc,
            json!({"sites": {"github.com": {"profileId": "work", "times": 1}}, "version": 1})
        );
        assert_eq!(
            LinkHabits::from_value(&doc).habit("github.com"),
            habits.habit("github.com")
        );
        let messy = json!({"version": 1, "sites": {
            "github.com": {"profileId": "work", "times": 1},
            "www.example.com": {"profileId": "work", "times": 1},
            "bad host": {"profileId": "work", "times": 1},
            "linear.app": {"profileId": "", "times": 1},
            "figma.com": {"profileId": "work", "times": 9},
            "notion.so": {"profileId": "work", "times": 0},
            "slack.com": "work"
        }});
        let read = LinkHabits::from_value(&messy);
        assert_eq!(read.sites.keys().collect::<Vec<_>>(), ["github.com"]);
    }

    #[test]
    fn undos_are_kept_for_the_latest_learned_routes_only() {
        let mut habits = LinkHabits::default();
        for i in 0..=MAX_UNDOS {
            habits.remember(LearnedRoute {
                rule: RuleId::new(format!("r{i}")),
                site: "github.com".into(),
                profile_id: ProfileId::new("work"),
                replaced: Vec::new(),
            });
        }
        assert!(habits.learned("r0").is_none());
        assert!(habits.learned(&format!("r{MAX_UNDOS}")).is_some());
        assert!(habits.take_learned("r1").is_some());
        assert!(habits.learned("r1").is_none());
    }
}
