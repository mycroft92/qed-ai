# Appendix A. Glossary

Plain meanings, with the chapter where each is explained.

**Abduction.** Working out what a function needs from its caller by watching what
the function does. If code dereferences a parameter, the checker records "this
must be valid" as a demand. Ch. 10.

**Abstract domain.** The kind of description an analysis keeps (a range, a set of
variables, a memory graph). Ch. 8.

**Abstract interpretation.** Running a program on descriptions of values instead of
values. Ch. 1.

**Analysis.** One run of the engine with one domain and one transfer function.

**Approximation.** A recorded place where the analysis assumed or gave up
something. Listed on the finding. Ch. 11.

**Artifact.** What a build links together (an executable or library). The unit of
analysis. Ch. 3.

**Baseline.** A checked-in record of expected benchmark results. Changes to it are
deliberate. Ch. 13.

**Bottom (⊥).** The description meaning "impossible; control never gets here". Ch. 8.

**Bounded-complete.** A soundness label: every finding is a real path, but the
search was limited, so silence proves nothing. Ch. 1, 10.

**Budget.** A count (never a time) that limits a search: paths per node, loop
unrolling. Ch. 10.

**Counted loop.** A loop whose guard compares a local with a constant and whose body
steps it by a constant. Its exit value follows by arithmetic, so the heap checker can
leave it by summary instead of cutting it. Ch. 10.

**Cache.** The on-disk copy of summaries and hashes that lets a later run skip
unchanged work. Ch. 12.

**CFG (control flow graph).** The flowchart of a procedure: nodes joined by jumps.
Ch. 4.

**Refiner.** A checker that declares `REFINES` another: it runs after it and is
handed its findings for a procedure to confirm, enrich or drop. Each finding it
keeps records the stages it passed through.

**Checker.** A domain plus a transfer function plus a rule for turning results into
findings. Ch. 9.

**Condensation.** The call graph after each cycle of mutual recursion is collapsed
into one node. Ch. 6.

**Coverage.** Procedures that had a body, over procedures asked about. Also the
report section listing what was not looked at. Ch. 11, 13.

**Disjunctive.** Keeping several alternative states apart instead of merging them.
Ch. 7.

**Domain.** See abstract domain.

**Exploration.** The second engine: follow paths one at a time, never merge, drop
what exceeds the budget. Ch. 7, 10.

**Fault.** An event recorded by the heap domain when an instruction does something
wrong (load from freed memory). Becomes a finding. Ch. 10.

**Finding.** One reported problem. Ch. 11.

**Fixpoint.** A set of answers that no longer changes when you go round the program
again. Ch. 7.

**Front end.** The part that translates a source language into the IR. Ch. 3.

**Frame rule.** Applying a function's summary to only the part of memory the
function touches, leaving the rest alone. Ch. 10.

**Hash (semantic / full).** Two fingerprints of a procedure; one ignores source
locations. Ch. 12.

**Global constant.** A global whose value is fixed for the whole program: `const`
with an integer initializer, or `static` and never written in its module. Read as
its initializer. Ch. 4, 10.

**Heuristic.** A soundness label: a pattern that is usually right. Ch. 1, 11.

**Ident.** A temporary in the IR, assigned once, with no address (`%n0`). Ch. 4.

**Incremental analysis.** Re-analyzing only what a change could have affected.
Ch. 12.

**Interning.** Storing each distinct name once and passing around a small integer
for it. Ch. 4.

**Intrinsic.** One of a tiny fixed set of operations (`__qed_alloc`, …) that models
use to say what a function does to memory. Ch. 5, 10.

**Invariant map.** For every node of a procedure, the description that holds
before and after it, every time. Ch. 7.

**IR.** The intermediate representation: the small language every analysis reads.
Ch. 4.

**Join (⊔).** Merge two descriptions into the most precise one covering both.
Where two branches meet. Ch. 8.

**Latent / manifest.** A bug whose cause is outside the function is latent. When a
caller can't satisfy the function's demand, it becomes manifest, at that call.
The heap checker (ch. 10) and the scalar checkers `divide-by-zero` and
`array-bounds` (ch. 9) all work this way.

**Lattice.** A set of descriptions with an ordering and a join. Ch. 8.

**Leq (⊑).** "Says no more than": the ordering on descriptions. Ch. 8.

**Lowering.** Translating source into the IR. Ch. 3.

**Model.** A short description, written in the IR, of a function with no source. Ch. 5.

**Module.** The parsed form of one `.qed` file. Ch. 4.

**Narrowing.** Winning back precision after widening overshot. Ch. 7.

**Path condition.** What is known about numeric values along one path. Ch. 10.

**Procdesc.** A procedure's flowchart. Ch. 4.

**Prune.** An IR instruction asserting that a condition holds from here on. How
branches are written. Ch. 4.

**Pvar.** A program variable in the IR; it has an address (`&x`). Ch. 4.

**Ratchet.** A baseline that may improve but not get worse without a stated
reason. Ch. 13.

**Registry.** The list of all checkers the binary knows. Ch. 9.

**Replay.** Re-running a node's instructions one at a time to get the state before
a particular instruction. Ch. 7.

**SARIF.** A standard JSON format for analysis results, read by CI and IDEs.
Ch. 11.

**SCC (strongly connected component).** A group of procedures that can all reach
each other: mutual recursion. Ch. 6.

**Soundness.** The promise a checker makes about its answers. Four labels: sound,
bounded-complete, heuristic, degraded. Ch. 1, 11.

**Spec.** The JSON record of a build: units and artifacts. Ch. 3.

**Subsumption.** Dropping a state because one already explored says at least as
much. Ch. 10.

**Summary.** What one procedure's analysis leaves for its callers. Ch. 12.

**Top (⊤).** The description meaning "could be anything". Ch. 8.

**Trace.** The step-by-step story of how a finding arose. Ch. 11.

**Transfer function.** What one instruction does to a state. Ch. 7.

**Unit.** One translation unit: a source file plus the flags it was compiled with.
Ch. 3.

**Wave.** A set of procedure groups that can be analyzed at the same time because
all their callees are done. Ch. 6.

**Widening (∇).** Jumping a growing description up to something big enough to stop
the climb. Ch. 7.

**WTO (weak topological order).** An ordering of the flowchart's nodes with
brackets around loops, saying where to widen. Ch. 7.
