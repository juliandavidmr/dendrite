use std::{error::Error, fmt::Write, time::Instant};

use notes_storage::{NoteStore, SqliteNoteStore};

const NOTES: usize = 5_000;
const BUDGET_MS: f64 = 15.0;
const TOPICS: [&str; 25] = [
    "orchard irrigation",
    "kitchen renovation",
    "cellular billing",
    "lake restoration",
    "railway planning",
    "customer interviews",
    "coastal survey",
    "budget review",
    "medical inventory",
    "campus orientation",
    "hiking route",
    "quarterly forecast",
    "energy audit",
    "server maintenance",
    "garden journal",
    "software release",
    "community event",
    "vendor contracts",
    "research proposal",
    "weekly retrospective",
    "travel itinerary",
    "training schedule",
    "museum collection",
    "design critique",
    "incident timeline",
];
const PEOPLE: [&str; 7] = ["Ada", "Drew", "Lena", "Mateo", "Nina", "Raj", "Sam"];
const ACTIONS: [&str; 7] = [
    "confirm the delivery window and send the revised estimate",
    "record the outstanding questions before the next meeting",
    "update the checklist after reviewing the latest measurements",
    "summarize the alternatives and attach the supporting evidence",
    "ask the owner to review the schedule and approve the next step",
    "compare the revision with the earlier plan and flag deviations",
    "capture the follow-up tasks and share a draft with the team",
];

fn main() -> Result<(), Box<dyn Error>> {
    let mut store = SqliteNoteStore::open(":memory:")?;
    let mut bytes = 0;
    for i in 0..NOTES {
        let topic = TOPICS[i % TOPICS.len()];
        let title = format!("{topic} — field notes {i}");
        let mut markdown =
            format!("# {title}\n\nSummary: progress, observations, and open actions.\n");
        for j in 0..42 {
            let person = PEOPLE[(i + j * 3) % PEOPLE.len()];
            let action = ACTIONS[(i * 3 + j * 5) % ACTIONS.len()];
            writeln!(
                markdown,
                "\n- Week {} / item {}: {person} will {action}. Status: {}.",
                (i + j) % 52 + 1,
                (i * 31 + j * 13) % 2_000,
                ["planned", "in progress", "closed"][(i + j * 7) % 3],
            )?;
        }
        bytes += title.len() + markdown.len();
        store.create_note(&title, &markdown)?;
    }
    assert!((23_000_000..=27_000_000).contains(&bytes), "{bytes} bytes");
    let mut timings = Vec::new();
    for (i, topic) in TOPICS.iter().enumerate() {
        let first = topic.split_once(' ').unwrap().0;
        let prefix = match i {
            0 => "statu*".to_owned(),
            1 => "record*".to_owned(),
            _ => format!("{}*", &first[..first.len() - 1]),
        };
        let phrase = match i {
            0 => "\"latest measurements\"".to_owned(),
            1 => "\"open actions\"".to_owned(),
            _ => format!("\"{topic}\""),
        };
        for query in [prefix, phrase] {
            let start = Instant::now();
            let hits = store.search_notes(&query, 20)?;
            timings.push(start.elapsed().as_secs_f64() * 1_000.0);
            assert_eq!(hits.len(), 20, "{query}");
        }
    }
    timings.sort_by(f64::total_cmp);
    let percentile = |p: usize| timings[(timings.len() * p).div_ceil(100) - 1];
    let p95 = percentile(95);
    println!(
        "{NOTES} notes, {bytes} bytes, {} queries (25 prefix + 25 phrase, limit 20)",
        timings.len(),
    );
    println!(
        "min={:.3} ms p50={:.3} ms p95={p95:.3} ms max={:.3} ms (budget: p95 < {BUDGET_MS:.0} ms)",
        timings[0],
        percentile(50),
        timings[timings.len() - 1],
    );
    if p95 >= BUDGET_MS {
        return Err("Desktop FTS5 search budget exceeded".into());
    }
    Ok(())
}
