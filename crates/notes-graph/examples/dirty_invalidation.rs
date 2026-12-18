use std::time::{Duration, Instant};

use notes_domain::{DependencyEdge, NoteId};
use notes_graph::DependencyGraph;

fn main() {
    let notes: Vec<_> = (0..5_000).map(NoteId::from_u128).collect();
    let mut graph = DependencyGraph::default();
    let mut edges = 0;

    for group in notes.chunks_exact(500) {
        // One root and ten layers. Edges never skip or return to an earlier layer.
        let layers: Vec<_> = group[1..].chunks(50).collect();
        let mut inserted = 0;
        for &dependent in layers[0] {
            assert!(
                graph
                    .add_edge(DependencyEdge {
                        dependency: group[0],
                        dependent
                    })
                    .unwrap()
            );
            inserted += 1;
        }
        for pair in layers.windows(2) {
            for (j, &dependent) in pair[1].iter().enumerate() {
                for offset in 0..if pair[1].len() == 49 && j < 10 {
                    12
                } else {
                    11
                } {
                    let dependency = pair[0][(j + offset) % pair[0].len()];
                    assert!(
                        graph
                            .add_edge(DependencyEdge {
                                dependency,
                                dependent
                            })
                            .unwrap()
                    );
                    inserted += 1;
                }
            }
        }
        assert_eq!(inserted, 4_999);
        assert!(
            graph
                .add_edge(DependencyEdge {
                    dependency: layers[0][20],
                    dependent: layers[1][0]
                })
                .unwrap()
        );
        edges += inserted + 1;
    }

    assert_eq!(edges, 50_000);
    let mut samples = Vec::with_capacity(100);
    for _ in 0..100 {
        let start = Instant::now();
        let dirty = graph.invalidate(notes[0]);
        samples.push(start.elapsed());
        assert_eq!(dirty, 500);
        for &note in &notes[..500] {
            assert!(graph.mark_clean(note));
        }
    }

    samples.sort_unstable();
    let max = samples[99];
    println!("5,000 notes / 50,000 edges / depth 10 / 500 marked / 100 samples");
    println!(
        "min={} ns, p50={} ns, p95={} ns, max={} ns",
        samples[0].as_nanos(),
        samples[49].as_nanos(),
        samples[94].as_nanos(),
        max.as_nanos()
    );
    assert!(
        max < Duration::from_millis(10),
        "10 ms invalidation budget exceeded"
    );
}
