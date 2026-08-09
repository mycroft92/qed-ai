//! The fixpoint engine.
//!
//! Iterates a [`TransferFunctions`] over a [`ProcCfg`] in weak topological
//! order until the loop heads stop moving, then makes a bounded descending pass
//! to recover some of what widening gave away.
//!
//! The iteration strategy is Bourdoncle's: stabilize each component before
//! moving past it, innermost first, and widen only at component heads.

use crate::cfg::{Direction, ProcCfg};
use crate::domain::{AbstractDomain, LatticeValue};
use crate::transfer::TransferFunctions;
use crate::wto::{Wto, WtoComponent};
use qed_ir::NodeId;
use std::collections::{HashMap, HashSet};
use tracing::{Level, debug, debug_span, enabled, trace, warn};

/// Knobs on the iteration strategy. The defaults are reasonable; the one worth
/// tuning per analysis is [`widening_delay`](Config::widening_delay).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Config {
    /// How many times to join at a loop head before starting to widen.
    ///
    /// Widening immediately is correct but blunt: an interval domain that
    /// widens on the first iteration jumps straight to `[0, +∞)` for a counter
    /// whose bound it would have found by looking one step further. Two to
    /// four is the usual range, and the cost is linear.
    pub widening_delay: u32,

    /// How many descending iterations to make after the ascending phase.
    ///
    /// Narrowing recovers precision widening threw away — typically the upper
    /// bound of a counter, which the loop's exit condition supplies. Bounded,
    /// because narrowing need not terminate on its own.
    pub narrowing_steps: u32,

    /// A safety valve. Hitting it means a domain's `widen` does not force
    /// termination; the result is recorded as non-convergent rather than
    /// silently trusted.
    pub max_iterations: u32,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            widening_delay: 2,
            narrowing_steps: 2,
            max_iterations: 1_000,
        }
    }
}

/// The result of an analysis: the abstract state before and after every
/// reachable node.
#[derive(Clone, PartialEq, Debug)]
pub struct InvariantMap<D> {
    pre: HashMap<NodeId, D>,
    post: HashMap<NodeId, D>,
    /// Loop heads where the ascending phase hit `max_iterations`. Non-empty
    /// means the domain's widening failed to force termination, and every
    /// value here is a guess rather than a fixpoint — a checker must not
    /// report on the strength of it.
    non_convergent: Vec<NodeId>,
}

impl<D: AbstractDomain> InvariantMap<D> {
    /// The state on entry to `node`. Absent means the node is unreachable.
    pub fn pre(&self, node: NodeId) -> Option<&D> {
        self.pre.get(&node)
    }

    /// The state on exit from `node`.
    pub fn post(&self, node: NodeId) -> Option<&D> {
        self.post.get(&node)
    }

    /// Whether the analysis reached `node` at all.
    pub fn is_reachable(&self, node: NodeId) -> bool {
        self.pre.get(&node).is_some_and(|state| !state.is_bottom())
    }

    /// Loop heads that did not converge. A non-empty result invalidates the
    /// whole analysis, not just those nodes.
    pub fn non_convergent(&self) -> &[NodeId] {
        &self.non_convergent
    }

    pub fn converged(&self) -> bool {
        self.non_convergent.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (NodeId, &D)> {
        self.pre.iter().map(|(id, state)| (*id, state))
    }
}

/// Run `transfer` over `cfg` to a fixpoint.
pub fn run<T: TransferFunctions>(
    transfer: &T,
    cfg: &T::Cfg,
    config: Config,
) -> InvariantMap<T::Domain> {
    debug_assert!(
        T::HANDLES_NODE_PARAMS
            || cfg
                .procdesc()
                .nodes()
                .iter()
                .all(|node| node.params.is_empty()),
        "this CFG has node parameters but the analysis does not bind them; \
         set HANDLES_NODE_PARAMS and override exec_edge"
    );

    let span = debug_span!(
        "fixpoint",
        procedure = %cfg.procdesc().name(),
        direction = ?cfg.direction(),
    );
    let _entered = span.enter();

    let entries = cfg.entries();
    let wto = Wto::build(&entries, |node| cfg.succs(node));

    debug!(
        nodes = cfg.procdesc().nodes().len(),
        entries = entries.len(),
        components = wto.components().len(),
        widening_delay = config.widening_delay,
        narrowing_steps = config.narrowing_steps,
        "starting"
    );
    // The WTO is the whole iteration strategy in one value: where the loops
    // are, hence where widening happens. When an analysis is slow or imprecise
    // this is the first thing to look at, so it is logged in full.
    trace!(wto = %wto, "weak topological order");

    let mut engine = Engine {
        transfer,
        cfg,
        config,
        entries: entries.iter().copied().collect(),
        pre: HashMap::new(),
        post: HashMap::new(),
        non_convergent: Vec::new(),
    };
    for component in wto.components() {
        engine.process(component);
    }

    let reachable = engine
        .pre
        .values()
        .filter(|state| !state.is_bottom())
        .count();
    if engine.non_convergent.is_empty() {
        debug!(reachable, visited = engine.pre.len(), "converged");
    } else {
        // Not a checker's problem to discover later: every value in this map is
        // a guess, and the analysis as a whole is invalid.
        warn!(
            procedure = %cfg.procdesc().name(),
            heads = ?engine.non_convergent,
            max_iterations = config.max_iterations,
            "did not converge: a domain's widen failed to force termination"
        );
    }

    InvariantMap {
        pre: engine.pre,
        post: engine.post,
        non_convergent: engine.non_convergent,
    }
}

/// Run with the default [`Config`].
pub fn analyze<T: TransferFunctions>(transfer: &T, cfg: &T::Cfg) -> InvariantMap<T::Domain> {
    run(transfer, cfg, Config::default())
}

struct Engine<'a, T: TransferFunctions> {
    transfer: &'a T,
    cfg: &'a T::Cfg,
    config: Config,
    entries: HashSet<NodeId>,
    pre: HashMap<NodeId, T::Domain>,
    post: HashMap<NodeId, T::Domain>,
    non_convergent: Vec<NodeId>,
}

impl<T: TransferFunctions> Engine<'_, T> {
    fn process(&mut self, component: &WtoComponent) {
        match component {
            WtoComponent::Node(node) => self.update(*node),
            WtoComponent::Component { head, body } => self.stabilize(*head, body),
        }
    }

    fn state_of(&self, map: &HashMap<NodeId, T::Domain>, node: NodeId) -> T::Domain {
        map.get(&node).cloned().unwrap_or_else(T::Domain::bottom)
    }

    /// The join of everything flowing into `node`.
    fn incoming(&self, node: NodeId) -> T::Domain {
        let mut state = if self.entries.contains(&node) {
            self.transfer.initial(self.cfg, node)
        } else {
            T::Domain::bottom()
        };
        for pred in self.cfg.preds(node) {
            let post = self.state_of(&self.post, pred);
            if post.is_bottom() {
                continue;
            }
            let along_edge = self.transfer.exec_edge(post, self.cfg, pred, node);
            state = state.join(&along_edge);
        }
        state
    }

    /// Push `pre[node]` through the node's instructions to produce `post[node]`.
    fn apply(&mut self, node: NodeId) {
        let mut state = self.state_of(&self.pre, node);
        let backward = self.cfg.direction() == Direction::Backward;

        // The per-instruction dump. This is the level at which a wrong answer
        // becomes diagnosable — without it, a transfer function that drops a
        // fact is indistinguishable from a domain that joins too eagerly.
        // `tracing` skips the field entirely when the level is off, so the
        // `Debug` formatting below costs a branch on the hot path.
        let dump = enabled!(Level::TRACE);
        let span = debug_span!("node", node = %node);
        let _entered = span.enter();

        if dump {
            trace!(state = ?state, "pre");
        }
        if backward {
            state = self.transfer.exec_terminator(state, self.cfg, node);
            if dump {
                trace!(state = ?state, "after terminator (backward)");
            }
        }
        for (index, instr) in self.cfg.instrs(node).into_iter().enumerate() {
            // A bottom state means the path is refuted — usually by a `prune`.
            // Nothing after it can execute, so stop rather than pushing bottom
            // through the rest of the block.
            if state.is_bottom() {
                if dump {
                    trace!(at = index, "refuted; skipping the rest of the node");
                }
                break;
            }
            state = self.transfer.exec_instr(state, self.cfg, node, index, instr);
            if dump {
                // `Debug`, not `Display`: rendering an instruction as source
                // is `qed-textual`'s job, and pulling a printer crate into the
                // engine to prettify a log line is the wrong trade.
                trace!(at = index, instr = ?instr, state = ?state, "exec");
            }
        }
        if !backward && !state.is_bottom() {
            state = self.transfer.exec_terminator(state, self.cfg, node);
            if dump {
                trace!(state = ?state, "after terminator");
            }
        }
        if dump {
            trace!(state = ?state, "post");
        }
        self.post.insert(node, state);
    }

    fn update(&mut self, node: NodeId) {
        let incoming = self.incoming(node);
        self.pre.insert(node, incoming);
        self.apply(node);
    }

    /// Iterate a loop until its head stops growing, then descend.
    fn stabilize(&mut self, head: NodeId, body: &[WtoComponent]) {
        let span = debug_span!("component", head = %head, body = body.len());
        let _entered = span.enter();

        let mut iters = 0u32;

        // Ascending phase: join for `widening_delay` iterations, then widen.
        loop {
            iters += 1;
            let incoming = self.incoming(head);
            let previous = self.state_of(&self.pre, head);
            let candidate = previous.join(&incoming);

            let widened = iters > self.config.widening_delay;
            let next = if widened {
                T::Domain::widen(&previous, &candidate, iters)
            } else {
                candidate
            };

            // Which iteration first widened, and what it threw away, is the
            // first question asked of any imprecise loop invariant.
            if enabled!(Level::TRACE) {
                trace!(
                    iteration = iters,
                    widened,
                    previous = ?previous,
                    next = ?next,
                    "ascending"
                );
            } else {
                debug!(iteration = iters, widened, "ascending");
            }

            // Nothing new: the head is stable, and so is everything under it.
            if next.leq(&previous) {
                debug!(iterations = iters, "head stabilized");
                break;
            }
            if iters >= self.config.max_iterations {
                warn!(
                    head = %head,
                    iterations = iters,
                    "hit max_iterations without stabilizing"
                );
                self.non_convergent.push(head);
                break;
            }

            self.pre.insert(head, next);
            self.apply(head);
            for component in body {
                self.process(component);
            }
        }

        // Descending phase: the loop's exit condition often pins down a bound
        // that widening threw away. Bounded, because narrowing need not
        // terminate by itself.
        for step in 0..self.config.narrowing_steps {
            let incoming = self.incoming(head);
            let previous = self.state_of(&self.pre, head);
            let narrowed = T::Domain::narrow(&previous, &incoming);
            if previous.leq(&narrowed) {
                debug!(steps = step, "narrowing recovered nothing further");
                break; // no improvement to be had
            }
            if enabled!(Level::TRACE) {
                trace!(step, previous = ?previous, narrowed = ?narrowed, "descending");
            } else {
                debug!(step, "descending");
            }
            self.pre.insert(head, narrowed);
            self.apply(head);
            for component in body {
                self.process(component);
            }
        }
    }
}
