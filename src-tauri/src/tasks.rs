use serde::{Deserialize, Serialize};

/// A task is a goal broken into small steps, revealed one at a time. The state machine is pure:
/// it only tracks steps. Help with a step goes through the companion, with its own permissions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskStep {
    pub id: u64,
    pub text: String,
    pub done: bool,
    /// When it was finished (unix seconds), for the evening's "here's what you finished".
    #[serde(default)]
    pub done_at: Option<i64>,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or_default()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskState {
    pub id: u64,
    pub goal: String,
    pub steps: Vec<TaskStep>,
    /// Index of the one step Nova reveals: the first step not done; steps.len() when finished.
    pub cursor: usize,
    /// Brief, warm feedback after an action. No timers, no streak counters.
    pub note: Option<String>,
    /// Completed step ids, newest last, so Undo takes back exactly the last Done.
    pub history: Vec<u64>,
}

pub const NOTE_DONE_ONE: &str = "Done. That counts.";
pub const NOTE_DONE_ALL: &str = "That was the whole thing. Nice.";
pub const NOTE_SPLIT: &str = "Smaller now. Just the next bit.";
pub const NOTE_START: &str = "One step at a time. Start here.";
pub const NOTE_EMPTY: &str = "That's all of them. Nothing else needed.";
pub const NOTE_SKIP: &str = "Parked for later. It'll come back round.";
pub const NOTE_UNDO: &str = "Back on the list.";

const MAX_STEP_TEXT: usize = 300;
const MAX_STEPS: usize = 40;
pub const MAX_TASKS: usize = 30;

fn clean(text: &str) -> Option<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then(|| text.chars().take(MAX_STEP_TEXT).collect())
}

impl TaskState {
    pub fn from_texts(goal: &str, texts: Vec<String>) -> Self {
        let steps = texts
            .iter()
            .filter_map(|t| clean(t))
            .take(MAX_STEPS)
            .enumerate()
            .map(|(i, text)| TaskStep { id: i as u64 + 1, text, done: false, done_at: None })
            .collect::<Vec<_>>();
        let note = if steps.is_empty() { NOTE_EMPTY } else { NOTE_START };
        Self {
            goal: clean(goal).unwrap_or_default(),
            steps,
            cursor: 0,
            note: Some(note.to_string()),
            ..Self::default()
        }
    }

    fn next_id(&self) -> u64 {
        self.steps.iter().map(|s| s.id).max().unwrap_or(0) + 1
    }

    /// The cursor always sits on the first step not done.
    fn settle(&mut self) {
        self.cursor = self.steps.iter().position(|s| !s.done).unwrap_or(self.steps.len());
    }

    /// The only step revealed to the user; None once everything is done.
    pub fn current(&self) -> Option<&TaskStep> {
        self.steps.get(self.cursor).filter(|s| !s.done)
    }

    pub fn is_finished(&self) -> bool {
        self.current().is_none()
    }

    pub fn done_count(&self) -> usize {
        self.steps.iter().filter(|s| s.done).count()
    }

    /// Mark the revealed step done and reveal only the next one.
    pub fn complete_current(&mut self) -> Option<TaskStep> {
        let step = self.current()?.clone();
        self.steps[self.cursor].done = true;
        self.steps[self.cursor].done_at = Some(now());
        self.history.push(step.id);
        self.settle();
        self.note = Some(if self.is_finished() { NOTE_DONE_ALL } else { NOTE_DONE_ONE }.to_string());
        Some(step)
    }

    /// "Not now": the revealed step moves to the end of the list, and the next one shows.
    pub fn skip_current(&mut self) -> bool {
        let remaining = self.steps.iter().filter(|s| !s.done).count();
        if self.current().is_none() || remaining < 2 {
            return false;
        }
        let step = self.steps.remove(self.cursor);
        self.steps.push(step);
        self.settle();
        self.note = Some(NOTE_SKIP.to_string());
        true
    }

    /// Takes back the most recent Done.
    pub fn undo(&mut self) -> bool {
        while let Some(id) = self.history.pop() {
            if let Some(step) = self.steps.iter_mut().find(|s| s.id == id && s.done) {
                step.done = false;
                step.done_at = None;
                self.settle();
                self.note = Some(NOTE_UNDO.to_string());
                return true;
            }
        }
        false
    }

    /// "Split smaller": swap the revealed step for smaller ones in place.
    /// Returns false when there is nothing to split or no usable text.
    pub fn replace_current(&mut self, texts: Vec<String>) -> bool {
        let texts: Vec<String> = texts.iter().filter_map(|t| clean(t)).collect();
        if texts.is_empty() || self.current().is_none() {
            return false;
        }
        let mut id = self.next_id();
        let smaller: Vec<TaskStep> = texts
            .into_iter()
            .map(|text| {
                let step = TaskStep { id, text, done: false, done_at: None };
                id += 1;
                step
            })
            .collect();
        self.steps.splice(self.cursor..=self.cursor, smaller);
        self.steps.truncate(MAX_STEPS);
        self.settle();
        self.note = Some(NOTE_SPLIT.to_string());
        true
    }

    /// Tick or untick any step from the full list.
    pub fn set_done(&mut self, id: u64, done: bool) -> bool {
        let Some(step) = self.steps.iter_mut().find(|s| s.id == id) else { return false };
        if step.done == done {
            return false;
        }
        step.done = done;
        step.done_at = done.then(now);
        if done {
            self.history.push(id);
        } else {
            self.history.retain(|h| *h != id);
        }
        self.settle();
        self.note = None;
        true
    }

    pub fn rename(&mut self, id: u64, text: &str) -> bool {
        match (self.steps.iter_mut().find(|s| s.id == id), clean(text)) {
            (Some(step), Some(text)) => {
                step.text = text;
                true
            }
            _ => false,
        }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.steps.len();
        self.steps.retain(|s| s.id != id);
        self.history.retain(|h| *h != id);
        self.settle();
        before != self.steps.len()
    }

    /// A new step at the end of the list.
    pub fn add(&mut self, text: &str) -> bool {
        let Some(text) = clean(text) else { return false };
        if self.steps.len() >= MAX_STEPS {
            return false;
        }
        let id = self.next_id();
        self.steps.push(TaskStep { id, text, done: false, done_at: None });
        self.settle();
        self.note = None;
        true
    }

    /// Steps finished at or after `since` (unix seconds).
    pub fn done_since(&self, since: i64) -> usize {
        self.steps.iter().filter(|s| s.done && s.done_at.is_some_and(|at| at >= since)).count()
    }

    /// One line for the agent: goal, progress and the revealed step.
    pub fn summary(&self) -> String {
        let current = self.current().map_or("finished".to_string(), |s| format!("next step: {}", s.text));
        format!("\"{}\" — {}/{} done, {current}", self.goal, self.done_count(), self.steps.len())
    }
}

/// Every task the user keeps, and the one that is "now".
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskBoard {
    pub tasks: Vec<TaskState>,
    pub active: Option<u64>,
}

impl TaskBoard {
    /// Adds a task and makes it the active one. Returns its id.
    pub fn add(&mut self, mut task: TaskState) -> Result<u64, String> {
        if task.goal.is_empty() {
            return Err("Give the task a goal.".into());
        }
        if self.tasks.len() >= MAX_TASKS {
            // Make room by letting go of the oldest finished task; never an unfinished one.
            match self.tasks.iter().position(TaskState::is_finished) {
                Some(index) => {
                    self.tasks.remove(index);
                }
                None => return Err(format!("There are already {MAX_TASKS} unfinished tasks. Finish or delete one first.")),
            }
        }
        task.id = self.tasks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let id = task.id;
        self.tasks.push(task);
        self.active = Some(id);
        Ok(id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut TaskState> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }

    pub fn active_mut(&mut self) -> Option<&mut TaskState> {
        let id = self.active?;
        self.get_mut(id)
    }

    pub fn activate(&mut self, id: u64) -> bool {
        let found = self.tasks.iter().any(|t| t.id == id);
        if found {
            self.active = Some(id);
        }
        found
    }

    pub fn delete(&mut self, id: u64) -> bool {
        let before = self.tasks.len();
        self.tasks.retain(|t| t.id != id);
        if self.active == Some(id) {
            // The next unfinished task takes over, so "now" is never empty when there's work.
            self.active = self.tasks.iter().find(|t| !t.is_finished()).or(self.tasks.last()).map(|t| t.id);
        }
        before != self.tasks.len()
    }

    /// The old single-task store becomes the first task on the board.
    pub fn migrate(&mut self, old: &TaskState) {
        if self.tasks.is_empty() && !old.goal.trim().is_empty() {
            let mut task = old.clone();
            task.settle();
            let _ = self.add(task);
        }
    }

    /// What the agent reads: the active task first, then the rest.
    pub fn text(&self) -> String {
        if self.tasks.is_empty() {
            return "No tasks yet.".into();
        }
        let mut lines = Vec::new();
        for task in &self.tasks {
            let marker = if Some(task.id) == self.active { "[active] " } else { "" };
            lines.push(format!("- {}: {marker}{}", task.id, task.summary()));
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(texts: &[&str]) -> TaskState {
        TaskState::from_texts("clean the kitchen", texts.iter().map(|t| t.to_string()).collect())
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
        assert_eq!(s.cursor, s.steps.len());
        assert_eq!(s.note.as_deref(), Some(NOTE_DONE_ALL));
        // Extra "Done" clicks are a no-op, never an error.
        assert!(s.complete_current().is_none());
    }

    #[test]
    fn split_replaces_current_step_in_place() {
        let mut s = state(&["write the report", "send it"]);
        assert!(s.replace_current(vec!["open the doc".to_string(), "write the title".to_string()]));
        assert_eq!(s.steps.len(), 3);
        assert_eq!(s.current().unwrap().text, "open the doc");
        assert_eq!(s.note.as_deref(), Some(NOTE_SPLIT));
        s.complete_current();
        assert_eq!(s.current().unwrap().text, "write the title");
        s.complete_current();
        assert_eq!(s.current().unwrap().text, "send it");
    }

    #[test]
    fn split_ids_stay_unique_and_empty_splits_change_nothing() {
        let mut s = state(&["a", "b"]);
        s.replace_current(vec!["a1".to_string(), "a2".to_string()]);
        let mut ids: Vec<u64> = s.steps.iter().map(|s| s.id).collect();
        let len = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), len);
        assert!(!s.replace_current(vec!["   ".to_string()]));
        let mut finished = state(&["a"]);
        finished.complete_current();
        assert!(!finished.replace_current(vec!["smaller".to_string()]));
    }

    #[test]
    fn skip_parks_the_step_at_the_end_and_undo_takes_back_the_last_done() {
        let mut s = state(&["call the bank", "email Sam", "book the room"]);
        assert!(s.skip_current());
        assert_eq!(s.current().unwrap().text, "email Sam");
        assert_eq!(s.steps.last().unwrap().text, "call the bank");
        s.complete_current();
        s.complete_current();
        assert_eq!(s.current().unwrap().text, "call the bank", "the parked step comes back round");
        assert!(!s.skip_current(), "the last step left can't be skipped");
        assert!(s.undo());
        assert_eq!(s.current().unwrap().text, "book the room");
        assert_eq!(s.note.as_deref(), Some(NOTE_UNDO));
    }

    #[test]
    fn the_full_list_can_be_ticked_edited_trimmed_and_extended() {
        let mut s = state(&["a", "b", "c"]);
        assert!(s.set_done(2, true));
        assert_eq!(s.current().unwrap().text, "a", "ticking a later step doesn't move past the first open one");
        assert!(s.rename(1, "  start   here "));
        assert_eq!(s.steps[0].text, "start here");
        assert!(!s.rename(1, "   "));
        assert!(s.remove(1));
        assert_eq!(s.current().unwrap().text, "c");
        assert!(s.add("d"));
        assert_eq!(s.steps.last().unwrap().id, 4);
        assert!(s.set_done(3, true) && s.set_done(4, true));
        assert!(s.is_finished());
    }

    #[test]
    fn the_board_keeps_many_tasks_and_one_active() {
        let mut board = TaskBoard::default();
        let kitchen = board.add(state(&["a"])).unwrap();
        let report = board.add(TaskState::from_texts("write the report", vec!["outline".into()])).unwrap();
        assert_eq!(board.active, Some(report));
        assert!(board.activate(kitchen));
        assert_eq!(board.active_mut().unwrap().goal, "clean the kitchen");
        assert!(board.delete(kitchen));
        assert_eq!(board.active, Some(report), "the next unfinished task becomes active");
        assert!(board.text().contains("[active] \"write the report\" — 0/1 done, next step: outline"));
        assert!(board.add(TaskState::from_texts("   ", vec![])).is_err());
    }

    #[test]
    fn the_old_single_task_moves_onto_the_board() {
        let mut old = state(&["a", "b"]);
        old.complete_current();
        let mut board = TaskBoard::default();
        board.migrate(&old);
        assert_eq!(board.tasks.len(), 1);
        assert_eq!(board.tasks[0].current().unwrap().text, "b");
        board.migrate(&old);
        assert_eq!(board.tasks.len(), 1, "migration runs once");
    }

    #[test]
    fn state_round_trips_through_json_and_old_files_still_load() {
        let mut s = state(&["a", "b"]);
        s.complete_current();
        let back: TaskState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.current().unwrap().text, "b");
        let old: TaskState = serde_json::from_str(r#"{"goal":"g","steps":[{"id":1,"text":"x","done":false}],"cursor":0,"note":null}"#).unwrap();
        assert_eq!(old.current().unwrap().text, "x");
    }
}
