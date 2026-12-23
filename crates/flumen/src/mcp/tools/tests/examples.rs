//! Every call the skill, its rulebooks, the one-call jobs (in the block
//! Connect writes and the MCP server's instructions), and each tool's help
//! show is one today's tools take; the one-call jobs and `SKILL.md`'s own
//! examples are run as shown, through the same handler the pipe calls.

use serde_json::Value;
use serde_json::json;

use super::super::schema::{full_tool_definitions, input_schema};
use super::{Bench, all_on};
use crate::mcp::skill::{job_templates, skill_files, template_calls};
use crate::mcp::validate::check_args;

/// A value the command form reads from a file the app writes first.
fn from_file(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.starts_with('@'))
}

/// Why `name` with `args` isn't a call today's tools take, if it isn't. A
/// value read from a file only has to name a field there is.
fn check(name: &str, args: &Value) -> Result<(), String> {
    let schema = input_schema(&all_on(), name).ok_or_else(|| format!("{name} is no tool"))?;
    let mut args = args.clone();
    let mut files = Vec::new();
    if let Some(fields) = args.as_object_mut() {
        fields.retain(|key, value| {
            if from_file(value) {
                files.push(key.clone());
                return false;
            }
            true
        });
    }
    for key in &files {
        if schema["properties"].get(key).is_none() {
            return Err(format!("{name} has no field {key}"));
        }
    }
    match check_args(name, &schema, &args) {
        Err(why)
            if files
                .iter()
                .any(|key| why == format!("missing required field \"{key}\" in {name}")) =>
        {
            Ok(())
        }
        other => other,
    }
}

#[test]
fn every_call_the_skill_the_instructions_and_help_show_fits_todays_tools() {
    let mut checked = 0;
    let jobs = job_templates()
        .into_iter()
        .map(|line| ("the one-call jobs", line));
    for (path, text) in skill_files().into_iter().chain(jobs) {
        for (name, args) in template_calls(text) {
            if let Err(why) = check(&name, &args) {
                panic!("{path}: {name} {args}: {why}");
            }
            checked += 1;
        }
    }
    eprintln!("{checked} calls in the skill and the jobs list");
    assert!(checked >= 60, "{checked}");
    for tool in full_tool_definitions(&all_on()) {
        let name = tool["name"].as_str().unwrap();
        if let Err(why) = check(name, &tool["example"]) {
            panic!("help {name}'s example: {why}");
        }
    }
}

/// A bench working in `AI/Projects/Flumen`, the shared project folder
/// moved into the AI folder as setup and Move lay it out, whose Roadmap has
/// the milestone the examples add to, and whose own plan isn't titled as
/// the example's is.
fn working() -> Bench {
    let mut bench = Bench::new();
    let now = bench.host.now;
    let flumen = bench.world.flumen;
    let lib = bench.host.library();
    let ai = lib.create_folder("AI", None, now).unwrap();
    lib.set_folder_shared(ai, true, now).unwrap();
    let projects = lib.create_folder("Projects", Some(ai), now).unwrap();
    lib.move_folder(flumen, Some(projects), now).unwrap();
    bench.work_in("Flumen");
    bench.ok(
        "edit_page",
        json!({ "note": "AI/Projects/Flumen/Roadmap", "ops": [{ "op": "append", "markdown": "## M2. Sync\n\n- [ ] Upload changes" }] }),
    );
    bench.ok(
        "organize",
        json!({ "notes": ["AI/Projects/Flumen/Plans/Sync plan"], "rename": "Old sync plan" }),
    );
    bench
}

/// Runs each call as shown, in order, and gives each reply. The timer is
/// stopped before it is started again, as a user would have it.
fn run(bench: &mut Bench, calls: Vec<(String, Value)>) -> Vec<(String, Value)> {
    let mut timer_runs = false;
    let mut replies = Vec::new();
    for (name, args) in calls {
        if args.as_object().is_some_and(|a| a.values().any(from_file)) {
            continue;
        }
        if name == "timer" {
            if timer_runs {
                bench.ok("timer", json!({ "action": "stop" }));
            }
            timer_runs = true;
        }
        let reply = bench.ok(&name, args);
        replies.push((name, reply));
    }
    replies
}

#[test]
fn the_one_call_jobs_work_as_shown() {
    let mut bench = working();
    let calls: Vec<(String, Value)> = job_templates()
        .into_iter()
        .flat_map(template_calls)
        .collect();
    assert_eq!(calls.len(), 11);
    let replies = run(&mut bench, calls);
    let reply = |tool: &str| {
        replies
            .iter()
            .find(|(name, _)| name == tool)
            .map(|(_, reply)| reply.clone())
            .unwrap()
    };
    let pages: Vec<&Value> = replies
        .iter()
        .filter(|(name, _)| name == "create_page")
        .map(|(_, reply)| reply)
        .collect();
    assert!(
        reply("decide")["path"]
            .as_str()
            .unwrap()
            .contains("Use SQLite")
    );
    // A new milestone goes at the end with its steps; the tick then
    // finds the new one alone.
    assert_eq!(
        pages[0]["path"], "AI/Projects/Flumen/Roadmap",
        "{}",
        pages[0]
    );
    assert_eq!(pages[0]["added"], 2, "{}", pages[0]);
    assert_eq!(reply("tick")["logged"], true);
    assert_eq!(pages[1]["path"], "AI/Preferences/Rust");
    let roadmap = bench.ok("read", json!({ "note": "AI/Projects/Flumen/Roadmap" }));
    assert!(
        roadmap["markdown"]
            .as_str()
            .unwrap()
            .contains("## M2. Sync\n\n- [ ] Upload changes\n\n## M2\n\n- [x] Design\n- [x] Ship"),
        "{roadmap}"
    );
    assert!(
        bench.ok("read", json!({ "note": "Preferences/Rust" }))["markdown"]
            .as_str()
            .unwrap()
            .contains("- Use anyhow in binaries. (2026-11-26, Claude Code)")
    );
    let read = reply("read");
    assert_eq!(read["notes"].as_array().map(Vec::len), Some(2), "{read}");
    assert!(!read.to_string().contains("\"error\""), "{read}");
    let log = bench.ok("read", json!({ "note": "AI/Projects/Flumen/Log" }))["markdown"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        log.contains("Built the sync prototype. (Claude Code)")
            && log.contains("Use SQLite")
            && log.contains("Ticked Ship"),
        "{log}"
    );
    bench.assert_nothing_private();
}

#[test]
fn the_skill_s_examples_work_as_shown() {
    let mut bench = working();
    let replies = run(&mut bench, template_calls(skill_files()[0].1));
    let tools: Vec<&str> = replies.iter().map(|(name, _)| name.as_str()).collect();
    for job in [
        "note",
        "log",
        "decide",
        "tick",
        "create_page",
        "search",
        "browse",
        "read",
        "create_task",
        "timer",
    ] {
        assert!(tools.contains(&job), "SKILL.md runs no {job}: {tools:?}");
    }
    let plan = bench.ok(
        "read",
        json!({ "note": "AI/Projects/Flumen/Plans/Sync plan" }),
    );
    assert!(
        plan["markdown"]
            .as_str()
            .unwrap()
            .contains("- [ ] Pick a format"),
        "{plan}"
    );
    bench.assert_nothing_private();
}

/// The calls of the rulebook at `path`, as the skill's files hold it.
fn rulebook_calls(path: &str) -> Vec<(String, Value)> {
    let (_, text) = skill_files().into_iter().find(|(p, _)| *p == path).unwrap();
    template_calls(text)
}

#[test]
fn the_diagram_rulebook_s_calls_work_as_shown_by_their_keys() {
    let mut bench = working();
    let replies = run(&mut bench, rulebook_calls("rulebooks/canvas.md"));
    let tools: Vec<&str> = replies.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        tools.iter().filter(|t| **t == "edit_canvas").count(),
        6,
        "{tools:?}"
    );
    let (_, made) = &replies[0];
    assert_eq!(
        made["path"], "AI/Projects/Flumen/Diagrams/AI access",
        "{made}"
    );
    // The insert put the cache between app and store, by keys; the line
    // and the box removed by key are gone.
    let read = bench.ok(
        "read",
        json!({ "note": "AI/Projects/Flumen/Diagrams/AI access" }),
    );
    let text = read.to_string();
    assert!(
        text.contains("app -> cache") && text.contains("cache -> store"),
        "{read}"
    );
    assert!(
        !text.contains("disk: Disk") && !text.contains("pipe -> app"),
        "{read}"
    );
    assert!(text.contains("The main window"), "{read}");
    bench.assert_nothing_private();
}

#[test]
fn the_tasks_rulebook_s_calls_work_as_shown() {
    let mut bench = working();
    // A board with the columns and the label the examples name, as the
    // user makes them.
    let now = bench.host.now;
    for column in ["To do", "Doing", "Done"] {
        bench.host.library().add_column(column, now).unwrap();
    }
    bench.host.library().add_label("work", None, now).unwrap();
    bench.ok("create_task", json!({ "title": "Water the plants" }));
    // The project's Log, which an example links.
    bench.ok("log", json!({ "text": "Began the release." }));
    let replies = run(&mut bench, rulebook_calls("rulebooks/tasks.md"));
    let tools: Vec<&str> = replies.iter().map(|(name, _)| name.as_str()).collect();
    assert!(tools.contains(&"board"), "{tools:?}");
    let deleted = replies
        .iter()
        .find(|(_, reply)| reply.get("deleted").is_some())
        .map(|(_, reply)| reply.clone())
        .unwrap();
    assert_eq!(deleted["deleted"]["title"], "Water the plants");
    // The timer started for the task, then its settings changed.
    let (_, started) = replies
        .iter()
        .rev()
        .find(|(name, reply)| name == "timer" && reply["state"] == "running")
        .unwrap();
    assert_eq!(started["remaining_seconds"], 25 * 60, "{started}");
    assert!(
        started.to_string().contains("Write the release notes"),
        "{started}"
    );
    let (_, last) = replies.last().unwrap();
    assert_eq!(last["settings"]["focus"], 50, "{last}");
}
