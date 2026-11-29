use serde::{Deserialize, Serialize};

/// Nova is advisory only: this state machine tracks which single step is
/// revealed to the user. It never inspects, simulates or automates their apps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskStep {
    pub id: u64,
    pub text: String,
    pub done: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskState {
    pub goal: String,
    pub steps: Vec<TaskStep>,
    /// Index of the one step Nova reveals; equals steps.len() when finished.
    pub cursor: usize,
    /// Brief, warm feedback after an action. No timers, no streak counters.
    pub note: Option<String>,
}

pub const NOTE_DONE_ONE: &str = "Done. That counts.";
pub const NOTE_DONE_ALL: &str = "That was the whole thing. Nice.";
pub const NOTE_SPLIT: &str = "Smaller now. Just the next bit.";
pub const NOTE_START: &str = "One step at a time. Start here.";
pub const NOTE_EMPTY: &str = "That's all of them. Nothing else needed.";

impl TaskState {
    pub fn from_texts(goal: &str, texts: Vec<String>) -> Self {
        let steps = texts
            .into_iter()
            .enumerate()
            .map(|(i, text)| TaskStep {
                id: i as u64 + 1,
                text,
                done: false,
            })
            .collect::<Vec<_>>();
        let note = if steps.is_empty() {
            NOTE_EMPTY
        } else {
            NOTE_START
        };
        Self {
            goal: goal.to_string(),
            steps,
            cursor: 0,
            note: Some(note.to_string()),
        }
    }

    fn next_id(&self) -> u64 {
        self.steps.iter().map(|s| s.id).max().unwrap_or(0) + 1
    }

    /// The only step revealed to the user; None once everything is done.
    pub fn current(&self) -> Option<&TaskStep> {
        self.steps.get(self.cursor).filter(|s| !s.done)
    }

    pub fn is_finished(&self) -> bool {
        self.current().is_none()
    }

    /// Mark the revealed step done and reveal only the next one.
    pub fn complete_current(&mut self) -> Option<TaskStep> {
        let step = self.current()?.clone();
        self.steps[self.cursor].done = true;
        self.cursor = self
            .steps
            .iter()
            .position(|s| !s.done)
            .unwrap_or(self.steps.len());
        self.note = Some(
            if self.is_finished() {
                NOTE_DONE_ALL
            } else {
                NOTE_DONE_ONE
            }
            .to_string(),
        );
        Some(step)
    }

    /// "Split smaller": swap the revealed step for smaller ones in place.
    /// Returns false when there is nothing to split or no usable text.
    pub fn replace_current(&mut self, texts: Vec<String>) -> bool {
        let texts: Vec<String> = texts
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if texts.is_empty() || self.current().is_none() {
            return false;
        }
        let mut id = self.next_id();
        let smaller: Vec<TaskStep> = texts
            .into_iter()
            .map(|text| {
                let step = TaskStep {
                    id,
                    text,
                    done: false,
                };
                id += 1;
                step
            })
            .collect();
        self.steps.splice(self.cursor..=self.cursor, smaller);
        self.note = Some(NOTE_SPLIT.to_string());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(texts: &[&str]) -> TaskState {
        TaskState::from_texts(
            "clean the kitchen",
            texts.iter().map(|t| t.to_string()).collect(),
        )
    }

    #[test]
    fn only_first_step_is_revealed() {
        let s = state(&["clear the counter", "wash three dishes", "wipe the stove"]);
        assert_eq!(s.current().unwrap().text, "clear the counter");
        assert_eq!(s.current().unwrap().id, 1);
        assert!(!s.is_finished());
        assert_eq!(s.note.as_deref(), Some(NOTE_START));
    }

    #[test]
    fn done_reveals_exactly_the_next_step() {
        let mut s = state(&["a", "b", "c"]);
        let completed = s.complete_current().unwrap();
        assert_eq!(completed.text, "a");
        assert!(s.steps[0].done);
        assert_eq!(s.current().unwrap().text, "b");
        assert_eq!(s.note.as_deref(), Some(NOTE_DONE_ONE));

        s.complete_current();
        assert_eq!(s.current().unwrap().text, "c");
        assert!(!s.is_finished());
    }

    #[test]
    fn completing_last_step_finishes_without_guilt_metrics() {
        let mut s = state(&["a", "b"]);
        s.complete_current();
        s.complete_current();
        assert!(s.is_finished());
        assert!(s.current().is_none());
        assert_eq!(s.cursor, s.steps.len());
        assert_eq!(s.note.as_deref(), Some(NOTE_DONE_ALL));
        // Extra "Done" clicks are a no-op, never an error.
        assert!(s.complete_current().is_none());
    }

    #[test]
    fn split_replaces_current_step_in_place() {
        let mut s = state(&["write the report", "send it"]);
        assert!(s.replace_current(vec![
            "open the doc".to_string(),
            "write the title".to_string(),
        ]));
        assert_eq!(s.steps.len(), 3);
        assert_eq!(s.current().unwrap().text, "open the doc");
        assert_eq!(s.note.as_deref(), Some(NOTE_SPLIT));

        s.complete_current();
        assert_eq!(s.current().unwrap().text, "write the title");
        s.complete_current();
        // The original follow-up step still comes after the split ones.
        assert_eq!(s.current().unwrap().text, "send it");
    }

    #[test]
    fn split_ids_stay_unique() {
        let mut s = state(&["a", "b"]);
        s.replace_current(vec!["a1".to_string(), "a2".to_string()]);
        let mut ids: Vec<u64> = s.steps.iter().map(|s| s.id).collect();
        let len = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), len);
    }

    #[test]
    fn split_without_text_changes_nothing() {
        let mut s = state(&["a", "b"]);
        assert!(!s.replace_current(vec!["   ".to_string(), "".to_string()]));
        assert!(!s.replace_current(vec![]));
        assert_eq!(s.steps.len(), 2);
        assert_eq!(s.current().unwrap().text, "a");
    }

    #[test]
    fn split_is_rejected_once_finished() {
        let mut s = state(&["a"]);
        s.complete_current();
        assert!(!s.replace_current(vec!["smaller".to_string()]));
    }

    #[test]
    fn state_round_trips_through_json() {
        let mut s = state(&["a", "b"]);
        s.complete_current();
        let json = serde_json::to_string(&s).unwrap();
        let back: TaskState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.cursor, s.cursor);
        assert_eq!(back.current().unwrap().text, "b");
    }
}
