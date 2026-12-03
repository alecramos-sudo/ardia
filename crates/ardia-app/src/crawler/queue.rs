use std::collections::HashMap;
use std::sync::Arc;

use ardia_state::ProfileId;

pub const STALE: &str = "stale: a newer crawler step replaced it";
pub const SUPERSEDED: &str = "superseded: a newer configure replaced it";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub token: u64,
    pub request: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Run,
    Stale,
    Superseded,
}

impl Verdict {
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            Verdict::Run => None,
            Verdict::Stale => Some(STALE),
            Verdict::Superseded => Some(SUPERSEDED),
        }
    }
}

type Turn = Arc<futures::lock::Mutex<()>>;

#[derive(Default)]
pub struct Queues {
    next_token: u64,
    generations: HashMap<ProfileId, u64>,
    requests: HashMap<ProfileId, u64>,
    turns: HashMap<ProfileId, Turn>,
}

impl Queues {
    pub fn next_token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    pub fn begin(&mut self, profile: &ProfileId) -> u64 {
        let token = self.next_token();
        self.generations.insert(profile.clone(), token);
        token
    }

    pub fn generation(&self, profile: &ProfileId) -> Option<u64> {
        self.generations.get(profile).copied()
    }

    pub fn live(&self, profile: &ProfileId, token: u64) -> bool {
        self.generation(profile) == Some(token)
    }

    pub fn step(&self, token: u64) -> Step {
        Step {
            token,
            request: None,
        }
    }

    pub fn configure_step(&mut self, profile: &ProfileId, token: u64) -> Step {
        let request = self.requests.entry(profile.clone()).or_default();
        *request += 1;
        Step {
            token,
            request: Some(*request),
        }
    }

    pub fn verdict(&self, profile: &ProfileId, step: Step) -> Verdict {
        if !self.live(profile, step.token) {
            return Verdict::Stale;
        }
        let latest = self.requests.get(profile).copied().unwrap_or(0);
        if step.request.is_some_and(|request| request < latest) {
            Verdict::Superseded
        } else {
            Verdict::Run
        }
    }

    pub fn turn(&mut self, profile: &ProfileId) -> Turn {
        Arc::clone(self.turns.entry(profile.clone()).or_default())
    }

    pub fn busy(&self, profile: &ProfileId) -> bool {
        self.turns
            .get(profile)
            .is_some_and(|turn| turn.try_lock().is_none())
    }

    pub fn forget(&mut self, profile: &ProfileId) {
        self.generations.remove(profile);
        self.requests.remove(profile);
        self.turns.remove(profile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_made_for_an_older_lifecycle_is_stale() {
        let mut queues = Queues::default();
        let work = ProfileId::from("work");
        let first = queues.begin(&work);
        let step = queues.step(first);
        assert_eq!(queues.verdict(&work, step), Verdict::Run);
        let second = queues.begin(&work);
        assert_ne!(first, second);
        assert_eq!(queues.verdict(&work, step), Verdict::Stale);
        assert_eq!(queues.verdict(&work, queues.step(second)), Verdict::Run);
        assert_eq!(
            queues.verdict(&ProfileId::from("other"), queues.step(second)),
            Verdict::Stale
        );
    }

    #[test]
    fn a_newer_configure_supersedes_an_older_one_of_the_same_lifecycle() {
        let mut queues = Queues::default();
        let work = ProfileId::from("work");
        let token = queues.begin(&work);
        let older = queues.configure_step(&work, token);
        let plain = queues.step(token);
        let newer = queues.configure_step(&work, token);
        assert_eq!(queues.verdict(&work, older), Verdict::Superseded);
        assert_eq!(queues.verdict(&work, newer), Verdict::Run);
        assert_eq!(queues.verdict(&work, plain), Verdict::Run);
        let after = queues.begin(&work);
        assert_eq!(queues.verdict(&work, newer), Verdict::Stale);
        let fresh = queues.configure_step(&work, after);
        assert_eq!(queues.verdict(&work, fresh), Verdict::Run);
    }

    #[test]
    fn tokens_never_repeat_across_profiles() {
        let mut queues = Queues::default();
        let a = queues.begin(&ProfileId::from("a"));
        let b = queues.begin(&ProfileId::from("b"));
        assert_ne!(a, b);
        assert!(queues.live(&ProfileId::from("a"), a));
        assert!(!queues.live(&ProfileId::from("a"), b));
        queues.forget(&ProfileId::from("a"));
        assert!(!queues.live(&ProfileId::from("a"), a));
    }

    #[test]
    fn a_turn_is_held_while_a_step_runs() {
        let mut queues = Queues::default();
        let work = ProfileId::from("work");
        let turn = queues.turn(&work);
        assert!(!queues.busy(&work));
        let held = turn.try_lock().expect("free");
        assert!(queues.busy(&work));
        drop(held);
        assert!(!queues.busy(&work));
    }
}
