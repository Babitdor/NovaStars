//! Planner → executors → assessor, for background agents. A planner turns the task into stages;
//! stages run in order and the steps inside a stage run at the same time (up to `MAX_PARALLEL`).
//! Each step runs in the ordinary agent loop (own tools, budgets, pause/stop); a step sharing a
//! stage can't use the screen, mouse, browser window or shell. An assessor checks the results
//! against the task, and if something is missing the planner gets one more pass for just that.
//! Plan and verdict are single model calls with no tools.

use serde_json::{json, Value};

use crate::agent::Hooks;
use crate::audit::Trace;
use crate::companion::{self, Action, RequestMode};
use crate::llm::{self, Settings};

const MAX_REPLANS: usize = 1;
const MAX_PARALLEL: usize = 3;
const MAX_STEPS: usize = 8;
const RESULT_CHARS: usize = 1500;

const PLANNER: &str = "You plan work for an agent with tools: web search and page reading, the user's notes, \
commands, and screen and computer use. Reply with JSON only: {\"stages\":[[\"step\",...],[...]]}. Stages run in \
order; steps inside one stage run at the same time, so put steps together only when they do not depend on each \
other and need only web search, page reading and notes (never the screen, mouse, browser window or shell). Each \
step says what to do and what it should produce. The last stage is a single step that writes the final report. \
A simple task is one stage with one step.";

const ASSESSOR: &str = "You check finished work. Given a task and the result of each step, list every requirement \
of the task and whether the results support it: satisfied (the results show it), unmet (the results show it was not \
done) or unknown (the results don't show either way). For each one, cite in steps the numbers of the results \
([1], [2], ...) that show it; a satisfied requirement must cite at least one result that did not fail. Reply with JSON \
only: {\"requirements\":[{\"requirement\":\"...\",\"status\":\"satisfied|unmet|unknown\",\"steps\":[1],\
\"evidence\":\"what those results show, or what is missing\"}]}.";

/// How many times the assessor is asked to fix its citations before uncited claims count as unknown.
const MAX_CITATION_FIXES: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Satisfied,
    Unmet,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Requirement {
    pub requirement: String,
    pub status: Status,
    pub evidence: String,
    /// The results (1-based, as the assessor saw them) cited for this requirement.
    pub steps: Vec<usize>,
}

/// What a run has finished, and the steps that were running when it last saved. Saved after every
/// stage, so a run cut off by a restart can continue from here instead of starting over.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Progress {
    pub done: Vec<(String, String)>,
    pub cut_off: Vec<String>,
}

fn failed(out: &str) -> bool {
    out.starts_with("(this step failed")
}

/// NOCA's evidence check: every satisfied requirement must cite a result that exists and didn't
/// fail. The model proposes the assessment; this decides whether its citations hold.
pub fn citation_errors(verdict: &Verdict, done: &[(String, String)]) -> Vec<String> {
    verdict
        .0
        .iter()
        .filter(|r| r.status == Status::Satisfied)
        .filter_map(|r| {
            let valid = r.steps.iter().any(|&n| n >= 1 && done.get(n - 1).is_some_and(|(_, out)| !failed(out)));
            (!valid).then(|| format!("\"{}\" is marked satisfied but cites no result that exists and succeeded (cited: {:?})", r.requirement, r.steps))
        })
        .collect()
}

/// The assessor's typed result. The task is done only when every requirement is satisfied:
/// an unknown counts as not done, and so does a verdict that lists nothing.
pub struct Verdict(pub Vec<Requirement>);

impl Verdict {
    pub fn met(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|r| r.status == Status::Satisfied)
    }

    /// What is unmet or unknown, for the replan.
    pub fn missing(&self) -> String {
        self.0
            .iter()
            .filter(|r| r.status != Status::Satisfied)
            .map(|r| {
                let kind = if r.status == Status::Unmet { "unmet" } else { "unknown" };
                if r.evidence.is_empty() { format!("{} ({kind})", r.requirement) } else { format!("{} ({kind}: {})", r.requirement, r.evidence) }
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// One line per requirement, appended to the report so the user sees what was checked.
    pub fn checklist(&self) -> String {
        self.0
            .iter()
            .map(|r| {
                let mark = match r.status { Status::Satisfied => "[x]", Status::Unmet => "[ ] unmet:", Status::Unknown => "[?] unknown:" };
                format!("- {mark} {}", r.requirement)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub type Stages = Vec<Vec<String>>;

/// `{"stages":[[..],[..]]}`, with the plain `{"steps":[..]}` shape (one step per stage) as a
/// fallback. Wide stages are cut into chunks of `MAX_PARALLEL`, and the plan into `MAX_STEPS`.
pub fn parse_stages(raw: &str) -> Result<Stages, String> {
    let json = raw.find('{').zip(raw.rfind('}')).filter(|(s, e)| e > s).map(|(s, e)| &raw[s..=e]);
    let stages: Option<Stages> = json
        .and_then(|j| serde_json::from_str::<Value>(j).ok())
        .and_then(|v| {
            v["stages"].as_array().map(|stages| {
                stages
                    .iter()
                    .map(|stage| stage.as_array().into_iter().flatten().filter_map(|s| s.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
                    .filter(|stage| !stage.is_empty())
                    .collect()
            })
        })
        .filter(|stages: &Stages| !stages.is_empty());
    let stages = match stages {
        Some(stages) => stages,
        None => llm::parse_steps(raw)?.into_iter().map(|step| vec![step]).collect(),
    };
    let mut left = MAX_STEPS;
    let mut out = Stages::new();
    for stage in stages {
        for chunk in stage.chunks(MAX_PARALLEL) {
            let chunk: Vec<String> = chunk.iter().take(left).cloned().collect();
            left -= chunk.len();
            if !chunk.is_empty() {
                out.push(chunk);
            }
        }
    }
    Ok(out)
}

pub fn parse_verdict(raw: &str) -> Result<Verdict, String> {
    let (start, end) = (raw.find('{'), raw.rfind('}'));
    let json = match (start, end) {
        (Some(s), Some(e)) if e > s => &raw[s..=e],
        _ => return Err("The assessor's reply contained no JSON.".into()),
    };
    let value: Value = serde_json::from_str(json).map_err(|e| format!("The assessor's verdict didn't parse: {e}"))?;
    let list = value.get("requirements").and_then(Value::as_array).ok_or("The assessor's verdict had no requirements list.")?;
    let text = |item: &Value, key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let requirements: Vec<Requirement> = list
        .iter()
        .map(|item| {
            let status = match text(item, "status").to_ascii_lowercase().as_str() {
                "satisfied" => Status::Satisfied,
                "unmet" => Status::Unmet,
                // Anything else is not evidence of success.
                _ => Status::Unknown,
            };
            let steps = item.get("steps").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(|n| n as usize).collect();
            Requirement { requirement: text(item, "requirement"), status, evidence: text(item, "evidence"), steps }
        })
        .filter(|r| !r.requirement.is_empty())
        .collect();
    if requirements.is_empty() {
        return Err("The assessor listed no requirements.".into());
    }
    Ok(Verdict(requirements))
}

fn clip(text: &str) -> String {
    text.chars().take(RESULT_CHARS).collect()
}

fn results_block(done: &[(String, String)]) -> String {
    done.iter()
        .enumerate()
        .map(|(n, (step, out))| format!("[{}] {step}\n{}", n + 1, clip(out)))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Runs one step: (text, global index, total steps, results so far).
pub type StepFn<'a> = &'a (dyn Fn(&str, usize, usize, &[(String, String)]) -> Result<String, String> + Sync);

/// The task as the planner sees it when a run continues after a restart.
pub fn resume_prompt(task: &str, resume: &Progress) -> String {
    if resume.done.is_empty() && resume.cut_off.is_empty() {
        return task.to_string();
    }
    let mut prompt = task.to_string();
    if !resume.done.is_empty() {
        prompt.push_str(&format!("\n\nAlready done:\n{}", results_block(&resume.done)));
    }
    if !resume.cut_off.is_empty() {
        prompt.push_str(&format!(
            "\n\nCut off by a restart, so it is not known whether these took effect; check before redoing any of them:\n- {}",
            resume.cut_off.join("\n- ")
        ));
    }
    prompt
}

/// Asks the assessor, then holds its citations to the results; wrong citations go back to it up
/// to `MAX_CITATION_FIXES` times, after which an uncited "satisfied" counts as unknown.
fn assess_checked(assess: &dyn Fn(&[(String, String)], &str) -> Result<Verdict, String>, done: &[(String, String)], trace: &Trace) -> Result<Verdict, String> {
    let mut verdict = assess(done, "")?;
    for _ in 0..MAX_CITATION_FIXES {
        let errors = citation_errors(&verdict, done);
        if errors.is_empty() {
            return Ok(verdict);
        }
        trace.event("citations", json!({ "errors": errors }));
        let note = format!("Your last assessment's citations were wrong:\n- {}\nFix the steps you cite, or change the status.", errors.join("\n- "));
        verdict = assess(done, &note)?;
    }
    for r in &mut verdict.0 {
        let valid = r.steps.iter().any(|&n| n >= 1 && done.get(n - 1).is_some_and(|(_, out)| !failed(out)));
        if r.status == Status::Satisfied && !valid {
            r.status = Status::Unknown;
            r.evidence = "no successful result was cited for it".into();
        }
    }
    Ok(verdict)
}

/// The orchestration, with the model calls passed in so the control flow is testable on its own.
/// `enter` runs first on every worker thread of a parallel stage. `resume` is saved progress to
/// continue from (empty for a new run), and `save` is called before and after every stage.
#[allow(clippy::too_many_arguments)]
pub fn drive(
    task: &str,
    resume: Progress,
    plan: &dyn Fn(&str) -> Result<Stages, String>,
    step: StepFn<'_>,
    enter: &(dyn Fn() + Sync),
    assess: &dyn Fn(&[(String, String)], &str) -> Result<Verdict, String>,
    save: &dyn Fn(&Progress),
    trace: &Trace,
) -> Result<String, String> {
    // A planner that fails or returns junk must not lose the task: run it as one step.
    let first = resume_prompt(task, &resume);
    let mut stages = plan(&first).unwrap_or_else(|_| vec![vec![first.clone()]]);
    let mut done: Vec<(String, String)> = resume.done;
    let mut replans = 0;
    loop {
        trace.event("plan", json!({ "stages": stages }));
        // Steps of this pass that failed. Each is a requirement of its own: the task can't count as
        // done while a step it planned failed, even if the assessor is satisfied. A replan's steps
        // start a new pass, so work that covered an earlier failure clears it.
        let mut failed: Vec<Requirement> = Vec::new();
        let total = done.len() + stages.iter().map(Vec::len).sum::<usize>();
        for stage in &stages {
            save(&Progress { done: done.clone(), cut_off: stage.clone() });
            let base = done.len();
            let outs: Vec<Result<String, String>> = if let [only] = stage.as_slice() {
                vec![step(only, base, total, &done)]
            } else {
                let before = &done[..];
                std::thread::scope(|scope| {
                    let workers: Vec<_> = stage
                        .iter()
                        .enumerate()
                        .map(|(i, text)| {
                            scope.spawn(move || {
                                enter();
                                step(text, base + i, total, before)
                            })
                        })
                        .collect();
                    workers.into_iter().map(|w| w.join().unwrap_or_else(|_| Err("A step crashed.".into()))).collect()
                })
            };
            // Every branch has finished by now. A stop ends the run; any other failure becomes the
            // step's result, so the assessor sees it and the replan can work around it.
            for (text, out) in stage.iter().zip(outs) {
                let out = match out {
                    Err(error) if error.starts_with("Stopped") => return Err(error),
                    Err(error) => {
                        failed.push(Requirement { requirement: format!("step \"{text}\" succeeds"), status: Status::Unmet, evidence: error.clone(), steps: Vec::new() });
                        format!("(this step failed: {error})")
                    }
                    Ok(out) => out,
                };
                done.push((text.clone(), out));
            }
            save(&Progress { done: done.clone(), cut_off: Vec::new() });
        }
        let last = done.last().map(|(_, out)| out.clone()).unwrap_or_default();
        let verdict = match assess_checked(assess, &done, trace) {
            Ok(mut verdict) => {
                verdict.0.extend(failed);
                verdict
            }
            Err(error) => {
                trace.event("assess", json!({ "error": error }));
                return Ok(format!("{last}\n\n_The result was not independently checked._"));
            }
        };
        let requirements: Vec<Value> = verdict
            .0
            .iter()
            .map(|r| json!({ "requirement": r.requirement, "status": format!("{:?}", r.status).to_lowercase(), "evidence": r.evidence, "steps": r.steps }))
            .collect();
        trace.event("assess", json!({ "met": verdict.met(), "requirements": requirements }));
        if verdict.met() {
            return Ok(format!("{last}\n\n**Checked:**\n{}", verdict.checklist()));
        }
        let unmet = format!("{last}\n\n**Not fully done:**\n{}", verdict.checklist());
        if replans >= MAX_REPLANS {
            return Ok(unmet);
        }
        replans += 1;
        let again = format!("{task}\n\nAlready done:\n{}\n\nStill missing: {}", results_block(&done), verdict.missing());
        match plan(&again) {
            Ok(next) => stages = next,
            Err(_) => return Ok(unmet),
        }
    }
}

/// One step in the ordinary agent loop, with the earlier steps' results as its context.
#[allow(clippy::too_many_arguments)]
fn step_with(
    settings: &Settings,
    action: Action,
    framing: &str,
    task: &str,
    text: &str,
    index: usize,
    total: usize,
    done: &[(String, String)],
    app: &tauri::AppHandle,
    on_tool: &(dyn Fn(&str, &str) + Sync),
    confirm: &(dyn Fn(&str, &str) -> bool + Sync),
) -> Result<String, String> {
    on_tool("step", &format!("step {} of {total}: {}", index + 1, text.chars().take(80).collect::<String>()));
    let finish = if index + 1 == total { " Reply with the final Markdown report." } else { " Reply with what this step produced." };
    let prompt = format!("{framing}\n\nYou are one step of a larger task.\nTask: {task}\nDo only this step ({} of {total}): {text}.{finish}", index + 1);
    let hooks = Hooks { app: Some(app), on_tool: Some(&on_tool), confirm: Some(&confirm), background: true };
    companion::answer_with_mode(RequestMode::MainAgent, settings, action, &prompt, &results_block(done), "", None, &[], None, &hooks)
        .map(|reply| reply.text)
}

/// Runs a task end to end. `framing` leads every step's prompt (role, "nobody is watching").
/// `resume` continues saved progress; `save` keeps it current for the next restart.
#[allow(clippy::too_many_arguments)]
pub fn run(
    settings: &Settings,
    action: Action,
    framing: &str,
    task: &str,
    resume: Progress,
    app: &tauri::AppHandle,
    on_tool: &(dyn Fn(&str, &str) + Sync),
    confirm: &(dyn Fn(&str, &str) -> bool + Sync),
    save: &dyn Fn(&Progress),
) -> Result<String, String> {
    // A small local model plans badly (it lists tools as steps), so it just does the task.
    if !matches!(action, Action::Reason) {
        let trace = Trace::start(Some(app), &format!("single step: {task}"));
        let whole = resume_prompt(task, &resume);
        trace.event("plan", json!({ "stages": [[whole]] }));
        save(&Progress { done: resume.done.clone(), cut_off: vec![whole.clone()] });
        return step_with(settings, action, framing, task, &whole, 0, 1, &resume.done, app, on_tool, confirm);
    }
    let routed = companion::route(settings, action)?;
    let ask = |system: &str, user: &str| -> Result<String, String> {
        let raw = llm::send(llm::build_request(&routed, system, user))?;
        llm::extract_content(&raw)
    };
    let plan = |what: &str| parse_stages(&ask(PLANNER, &format!("Task: {what}"))?);
    let assess = |done: &[(String, String)], note: &str| {
        let fix = if note.is_empty() { String::new() } else { format!("\n\n{note}") };
        parse_verdict(&ask(ASSESSOR, &format!("Task: {task}\n\nResults:\n{}{fix}", results_block(done)))?)
    };
    let step = |text: &str, index: usize, total: usize, done: &[(String, String)]| {
        step_with(settings, action, framing, task, text, index, total, done, app, on_tool, confirm)
    };
    // Worker threads of a parallel stage start empty: give them this run's stop/pause switches,
    // the no-sub-agents rule, and the restriction that keeps them off the shared screen.
    let (control, inside) = (crate::agent::current_control(), crate::agents::inside());
    let enter = move || {
        if let Some(control) = &control {
            crate::agent::bind(control.clone());
        }
        if inside {
            crate::agents::mark_inside();
        }
        crate::agent::restrict();
    };
    let trace = Trace::start(Some(app), &format!("orchestrate: {task}"));
    drive(task, resume, &plan, &step, &enter, &assess, save, &trace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn met(m: bool, missing: &str) -> Result<Verdict, String> {
        let (status, requirement) = if m { (Status::Satisfied, "done") } else { (Status::Unmet, missing) };
        Ok(Verdict(vec![Requirement { requirement: requirement.into(), status, evidence: String::new(), steps: vec![1] }]))
    }

    fn no_trace() -> Trace {
        Trace::in_dir(&std::env::temp_dir().join("nova-orch-none"), "t", Vec::new())
    }

    #[test]
    fn verdicts_parse_from_fenced_or_chatty_replies() {
        let v = parse_verdict("Sure!\n```json\n{\"requirements\":[{\"requirement\":\" two facts \",\"status\":\"satisfied\"},\
{\"requirement\":\"the price\",\"status\":\"Unmet\",\"evidence\":\"no step found it\"}]}\n```").unwrap();
        assert!(!v.met());
        assert_eq!(v.0[0].requirement, "two facts");
        assert_eq!(v.missing(), "the price (unmet: no step found it)");
        // An unknown or unrecognised status is never success; all satisfied is.
        assert!(!parse_verdict("{\"requirements\":[{\"requirement\":\"a\",\"status\":\"probably\"}]}").unwrap().met());
        assert!(parse_verdict("{\"requirements\":[{\"requirement\":\"a\",\"status\":\"satisfied\"}]}").unwrap().met());
        assert!(parse_verdict("looks good").is_err());
        assert!(parse_verdict("{\"met\":true}").is_err(), "the old untyped shape is not accepted");
        assert!(parse_verdict("{\"requirements\":[]}").is_err(), "an empty list proves nothing");
    }

    #[test]
    fn plans_parse_as_stages_fall_back_to_steps_and_wide_stages_are_chunked() {
        let stages = parse_stages("```json\n{\"stages\":[[\"a\",\"b\"],[\"report\"]]}\n```").unwrap();
        assert_eq!(stages, [vec!["a", "b"], vec!["report"]]);
        assert_eq!(parse_stages("{\"steps\":[\"x\",\"y\"]}").unwrap(), [vec!["x"], vec!["y"]]);
        let wide = parse_stages("{\"stages\":[[\"1\",\"2\",\"3\",\"4\",\"5\"]]}").unwrap();
        assert_eq!(wide.iter().map(Vec::len).collect::<Vec<_>>(), [3, 2]);
        let long = parse_stages(&format!("{{\"stages\":[{}]}}", vec!["[\"s\"]"; 12].join(","))).unwrap();
        assert_eq!(long.iter().map(Vec::len).sum::<usize>(), MAX_STEPS);
        assert!(parse_stages("no plan here").is_err());
    }

    #[test]
    fn a_stage_runs_its_steps_on_separate_threads_in_order_and_an_unmet_task_gets_one_replan() {
        let trace = no_trace();
        let threads = Mutex::new(Vec::new());
        let entered = Mutex::new(0);
        let plans = Mutex::new(0);
        let plan = |what: &str| -> Result<Stages, String> {
            *plans.lock().unwrap() += 1;
            Ok(if what.contains("Still missing") { vec![vec!["fix it".into()]] } else { vec![vec!["a".into(), "b".into()], vec!["report".into()]] })
        };
        let step = |text: &str, index: usize, total: usize, done: &[(String, String)]| {
            threads.lock().unwrap().push((text.to_string(), std::thread::current().id()));
            std::thread::sleep(std::time::Duration::from_millis(50));
            Ok(format!("{text}#{index}/{total}/{}", done.len()))
        };
        let enter = || *entered.lock().unwrap() += 1;
        let out = drive("task", Progress::default(), &plan, &step, &enter, &|_, _| met(false, "price"), &|_| {}, &trace).unwrap();
        let threads = threads.lock().unwrap();
        assert_ne!(threads[0].1, threads[1].1, "a and b are parallel");
        assert_eq!(*entered.lock().unwrap(), 2, "only the parallel stage uses workers");
        assert_eq!(*plans.lock().unwrap(), 2, "one replan, not a loop");
        // Replan: total counts what is already done; report saw both parallel results.
        assert!(out.starts_with("fix it#3/4/3") && out.contains("Not fully done:**\n- [ ] unmet: price"), "{out}");
    }

    /// Plans, runs and assesses a task with the saved local model; read the output with --nocapture.
    #[test]
    #[ignore = "uses the saved settings.json and the local Ollama model"]
    fn live_orchestration_with_the_local_model() {
        let path = std::env::var("APPDATA").unwrap() + "/com.novacode.novastars/settings.json";
        let saved: Settings = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let saved = Settings { allow_actions: false, lite_mode: false, ..saved.sanitized() };
        let routed = companion::route(&saved, if std::env::var("NOVA_LIVE_CLOUD").is_ok() { Action::Reason } else { Action::Ask }).unwrap();
        let ask = |system: &str, user: &str| llm::extract_content(&llm::send(llm::build_request(&routed, system, user))?);
        let task = std::env::var("NOVA_LIVE_TASK").unwrap_or_else(|_| "Write two short facts, one about the Rust language and one about the Go language, then one line comparing them.".into());
        let task = task.as_str();
        let log = Mutex::new(Vec::<String>::new());
        let plan = |what: &str| {
            let raw = ask(PLANNER, &format!("Task: {what}"))?;
            println!("PLANNER SAID: {raw}");
            parse_stages(&raw)
        };
        let step = |text: &str, index: usize, total: usize, done: &[(String, String)]| {
            let started = std::time::Instant::now();
            let system = "You are one step of a larger task. Be brief.";
            let user = format!("Task: {task}\nDo only this step ({} of {total}): {text}\n\nResults so far:\n{}", index + 1, results_block(done));
            let out = crate::agent::run(&routed, crate::agent::TurnRequest { system, user: &user, history: &[], image: None }, None, &Hooks::none(), &|_| {});
            log.lock().unwrap().push(format!("step {} on {:?} took {:?}", index + 1, std::thread::current().id(), started.elapsed()));
            out
        };
        let assess = |done: &[(String, String)], _: &str| {
            let raw = ask(ASSESSOR, &format!("Task: {task}\n\nResults:\n{}", results_block(done)))?;
            println!("ASSESSOR SAID: {raw}");
            parse_verdict(&raw)
        };
        let out = drive(task, Progress::default(), &plan, &step, &|| crate::agent::restrict(), &assess, &|_| {}, &no_trace()).unwrap();
        println!("--- timings ---\n{}\n--- final ---\n{out}", log.lock().unwrap().join("\n"));
        assert!(!out.trim().is_empty());
    }

    #[test]
    fn a_failed_planner_runs_one_step_and_a_stop_in_any_branch_ends_the_run() {
        let trace = no_trace();
        let broken = |_: &str| -> Result<Stages, String> { Err("junk".into()) };
        let ok = |text: &str, _: usize, _: usize, _: &[(String, String)]| Ok(text.to_string());
        assert_eq!(drive("whole task", Progress::default(), &broken, &ok, &|| {}, &|_, _| met(true, ""), &|_| {}, &trace).unwrap(), "whole task\n\n**Checked:**\n- [x] done");
        let two = |_: &str| -> Result<Stages, String> { Ok(vec![vec!["a".into(), "b".into()]]) };
        let stopping = |text: &str, _: usize, _: usize, _: &[(String, String)]| if text == "b" { Err("Stopped by you.".to_string()) } else { Ok("fine".to_string()) };
        assert_eq!(drive("t", Progress::default(), &two, &stopping, &|| {}, &|_, _| met(true, ""), &|_| {}, &trace).unwrap_err(), "Stopped by you.");
        // Any other failure is a result, not the end: the other branch's work survives.
        let failing = |text: &str, _: usize, _: usize, _: &[(String, String)]| if text == "b" { Err("ran out of rounds".to_string()) } else { Ok("fine".to_string()) };
        let seen = Mutex::new(String::new());
        let assess = |done: &[(String, String)], _: &str| { *seen.lock().unwrap() = results_block(done); met(true, "") };
        let out = drive("t", Progress::default(), &two, &failing, &|| {}, &assess, &|_| {}, &trace).unwrap();
        let seen = seen.lock().unwrap();
        assert!(seen.contains("fine") && seen.contains("(this step failed: ran out of rounds)"), "{seen}");
        // A satisfied assessor doesn't make up for a failed step: the run reports it unfinished.
        assert!(out.contains("Not fully done:**") && out.contains("- [ ] unmet: step \"b\" succeeds"), "{out}");
        // A replan whose steps all succeed clears the earlier failure.
        let fixed = |what: &str| -> Result<Stages, String> { Ok(if what.contains("Still missing") { vec![vec!["c".into()]] } else { vec![vec!["a".into(), "b".into()]] }) };
        let out = drive("t", Progress::default(), &fixed, &failing, &|| {}, &|_, _| met(true, ""), &|_| {}, &trace).unwrap();
        assert!(out.contains("**Checked:**") && !out.contains("unmet"), "{out}");
    }

    #[test]
    fn citations_must_name_a_successful_result_or_the_claim_counts_as_unknown() {
        let done = vec![("a".to_string(), "found it".to_string()), ("b".to_string(), "(this step failed: timeout)".to_string())];
        let claim = |steps: Vec<usize>| Verdict(vec![Requirement { requirement: "x".into(), status: Status::Satisfied, evidence: String::new(), steps }]);
        assert!(citation_errors(&claim(vec![1]), &done).is_empty());
        for bad in [vec![], vec![2], vec![0], vec![9]] {
            assert_eq!(citation_errors(&claim(bad.clone()), &done).len(), 1, "{bad:?}");
        }
        // Unmet and unknown claims need no citation.
        let unmet = Verdict(vec![Requirement { requirement: "y".into(), status: Status::Unmet, evidence: String::new(), steps: vec![] }]);
        assert!(citation_errors(&unmet, &done).is_empty());
        // The assessor gets the errors back and can fix them...
        let notes = Mutex::new(Vec::new());
        let fixes = |_: &[(String, String)], note: &str| {
            notes.lock().unwrap().push(note.to_string());
            Ok(claim(if note.is_empty() { vec![2] } else { vec![1] }))
        };
        assert!(assess_checked(&fixes, &done, &no_trace()).unwrap().met());
        assert!(notes.lock().unwrap()[1].contains("cites no result"), "{:?}", notes.lock().unwrap());
        // ...but a claim it never backs up is downgraded after the allowed fixes.
        let calls = Mutex::new(0);
        let stubborn = |_: &[(String, String)], _: &str| {
            *calls.lock().unwrap() += 1;
            Ok(claim(vec![2]))
        };
        let verdict = assess_checked(&stubborn, &done, &no_trace()).unwrap();
        assert_eq!(*calls.lock().unwrap(), 1 + MAX_CITATION_FIXES);
        assert_eq!(verdict.0[0].status, Status::Unknown);
    }

    #[test]
    fn progress_is_saved_around_every_stage_and_a_resume_continues_from_it() {
        let trace = no_trace();
        let saves = Mutex::new(Vec::<Progress>::new());
        let save = |p: &Progress| saves.lock().unwrap().push(p.clone());
        let plan = |_: &str| -> Result<Stages, String> { Ok(vec![vec!["a".into()], vec!["b".into()]]) };
        let ok = |text: &str, _: usize, _: usize, _: &[(String, String)]| Ok(format!("{text} ok"));
        drive("t", Progress::default(), &plan, &ok, &|| {}, &|_, _| met(true, ""), &save, &trace).unwrap();
        let saves = saves.lock().unwrap();
        assert_eq!(saves[0], Progress { done: vec![], cut_off: vec!["a".into()] }, "a is in flight");
        assert_eq!(saves[1].done.len(), 1);
        assert_eq!(saves[2].cut_off, ["b"]);
        assert_eq!(saves.last().unwrap().done.len(), 2);
        // Resuming: the planner hears what is done and what was cut off; finished work is kept.
        let resume = Progress { done: vec![("a".into(), "a ok".into())], cut_off: vec!["b".into()] };
        let asked = Mutex::new(String::new());
        let replan = |what: &str| -> Result<Stages, String> {
            *asked.lock().unwrap() = what.to_string();
            Ok(vec![vec!["check b".into()]])
        };
        let seen = Mutex::new(0);
        let step = |text: &str, index: usize, _: usize, done: &[(String, String)]| {
            *seen.lock().unwrap() = done.len();
            Ok(format!("{text}#{index}"))
        };
        let out = drive("t", resume, &replan, &step, &|| {}, &|_, _| met(true, ""), &|_| {}, &trace).unwrap();
        let asked = asked.lock().unwrap();
        assert!(asked.contains("Already done:\n[1] a\na ok") && asked.contains("Cut off by a restart") && asked.contains("- b"), "{asked}");
        assert_eq!(*seen.lock().unwrap(), 1, "the resumed step sees the saved result");
        assert!(out.starts_with("check b#1"), "{out}");
    }
}
