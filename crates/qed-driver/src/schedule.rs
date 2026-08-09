//! Turning the condensation into work that can run at the same time.
//!
//! The condensation is already in a correct sequential order. What it does not
//! say is which components are *independent* — and that is the whole of the
//! parallelism.
//!
//! A **wave** is a set of components whose dependencies all lie in earlier
//! waves. Everything in one wave can run at once; waves run in sequence. This
//! is the standard level scheduling of a DAG, and it is the right granularity
//! here because a component's analysis reads its callees' summaries and
//! nothing else.
//!
//! ```text
//!   wave 0:  leaf  leaf  leaf        <- no callees, all parallel
//!   wave 1:  mid   mid               <- callees all in wave 0
//!   wave 2:  main                    <- callees in waves 0 and 1
//! ```
//!
//! Wave scheduling wastes some parallelism: a component in wave 2 whose only
//! dependency finished early still waits for the whole of wave 1. A work-
//! stealing scheduler with per-component dependency counts would not. That is
//! a deliberate trade — waves are simple enough to be obviously correct, and
//! the profile that would justify the alternative does not exist yet.

use crate::scc::Condensation;
use tracing::debug;

/// Components grouped into levels that may run concurrently.
#[derive(Debug, Default)]
pub struct Schedule {
    waves: Vec<Vec<usize>>,
}

impl Schedule {
    /// Level-schedule the condensation.
    pub fn of(condensation: &Condensation) -> Schedule {
        let mut level = vec![0usize; condensation.len()];

        // Components are already in reverse topological order, so every
        // dependency of `at` has an index below `at` and its level is final by
        // the time it is read. One pass suffices.
        for at in 0..condensation.len() {
            let deepest = condensation
                .depends_on(at)
                .map(|dep| level[dep] + 1)
                .max()
                .unwrap_or(0);
            level[at] = deepest;
        }

        let count = level.iter().copied().max().map(|m| m + 1).unwrap_or(0);
        let mut waves = vec![Vec::new(); count];
        for (at, wave) in level.iter().enumerate() {
            waves[*wave].push(at);
        }

        debug!(
            waves = waves.len(),
            widest = waves.iter().map(Vec::len).max().unwrap_or(0),
            "schedule built"
        );
        Schedule { waves }
    }

    /// The waves, in the order they must run.
    pub fn waves(&self) -> &[Vec<usize>] {
        &self.waves
    }

    pub fn len(&self) -> usize {
        self.waves.len()
    }

    pub fn is_empty(&self) -> bool {
        self.waves.is_empty()
    }

    /// The most components that could run at once. An upper bound on useful
    /// thread count, and a useful thing to log when a run is slower than
    /// expected.
    pub fn max_parallelism(&self) -> usize {
        self.waves.iter().map(Vec::len).max().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callgraph::CallGraph;

    fn schedule(source: &str) -> (CallGraph, Condensation, Schedule) {
        let module = qed_textual::parse_module(source).expect("test IR should parse");
        let graph = CallGraph::build([&module]);
        let condensation = Condensation::of(&graph);
        let schedule = Schedule::of(&condensation);
        (graph, condensation, schedule)
    }

    fn program(edges: &[(&str, &[&str])]) -> String {
        let mut out = String::from(".language = c\n");
        for (from, tos) in edges {
            out.push_str(&format!("define {from}() : void !1:1 {{\n  #entry [start]:\n"));
            for to in *tos {
                out.push_str(&format!("    call {to}() : void !2:5\n"));
            }
            out.push_str("    ret\n}\n");
        }
        out
    }

    #[test]
    fn independent_leaves_share_a_wave() {
        let (_g, _c, schedule) = schedule(&program(&[
            ("main", &["a", "b", "c"]),
            ("a", &[]),
            ("b", &[]),
            ("c", &[]),
        ]));

        assert_eq!(schedule.len(), 2);
        assert_eq!(schedule.waves()[0].len(), 3, "a, b, c are independent");
        assert_eq!(schedule.waves()[1].len(), 1, "main depends on all three");
        assert_eq!(schedule.max_parallelism(), 3);
    }

    #[test]
    fn a_chain_gives_one_component_per_wave() {
        let (_g, _c, schedule) = schedule(&program(&[
            ("a", &["b"]),
            ("b", &["c"]),
            ("c", &[]),
        ]));
        assert_eq!(schedule.len(), 3);
        assert_eq!(schedule.max_parallelism(), 1, "a chain has no parallelism");
    }

    #[test]
    fn a_dependency_is_never_in_the_same_wave_or_later() {
        let (_g, condensation, schedule) = schedule(&program(&[
            ("a", &["b", "c"]),
            ("b", &["d"]),
            ("c", &["d"]),
            ("d", &[]),
        ]));

        let mut wave_of = vec![usize::MAX; condensation.len()];
        for (index, wave) in schedule.waves().iter().enumerate() {
            for component in wave {
                wave_of[*component] = index;
            }
        }
        for at in 0..condensation.len() {
            for dep in condensation.depends_on(at) {
                assert!(
                    wave_of[dep] < wave_of[at],
                    "component {at} runs no later than its dependency {dep}"
                );
            }
        }
    }

    #[test]
    fn a_diamond_puts_the_middle_pair_together() {
        let (_g, _c, schedule) = schedule(&program(&[
            ("top", &["left", "right"]),
            ("left", &["bottom"]),
            ("right", &["bottom"]),
            ("bottom", &[]),
        ]));
        assert_eq!(schedule.len(), 3);
        assert_eq!(schedule.waves()[1].len(), 2, "left and right are independent");
    }
}
