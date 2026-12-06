# spock 🖖

**A modern, statically typed, natively compiled model checking and proof language.**

Find the bugs in a design before they are in the code. spock tries every way your system
can run, proves invariants for all sizes, and checks real runs against the spec. Beyond
"nothing bad ever happens", it answers the questions outages are made of: can this still
recover, must it, how many steps until it does, did the review really happen first, and
will random retries get through? You write the spec in a language that reads like a little
Rust. Live long and prosper.

- **Specs read like Rust.** The state is a struct, an action is a function that returns the
  next state, and a property is a function that returns `Bool`.
- **The shortest path to the bug.** When an invariant fails, spock prints the fewest steps
  that reach it, and shows only what each step changed.
- **Checks what TLA+ checks:** invariants, deadlocks, properties of steps, temporal properties
  under weak and strong fairness, refinement between specs, and symmetry. On 180 models from
  the TLA+ examples, spock gives the same answers as TLC, or as the TLC-compatible
  [everystate](https://github.com/mattzcarey/everystate) where TLC takes hours.
- **Asks about time the way you think about it.** Whether recovery is *possible* from every
  state or *inevitable* on every path, deadlines counted in steps, whether something
  happened earlier on the *same* run, and whether random retries succeed with probability
  one. See [Ask questions about time](#ask-questions-about-time).
- **Numbers that behave like the code's.** `u8` to `u64` and `i8` to `i64`, with wrapping,
  saturating and checked arithmetic, so a sequence number wraps where the real one does.
- **Fast — on CPU and GPU.** Specs compile to machine code via Cranelift and use every core.
  In [our benchmarks](docs/rfds/RFD0004-compiled-engine.md), spock is about 10 times faster
  than TLC on the same cores, checking 59 million states in 36 seconds on a 12-core laptop.
- **Exact-state GPU model checking (`--gpu`).** `spock check --gpu` JIT-compiles bit-packed
  exact-state kernels directly to Apple Silicon Metal 3.2 (macOS) and NVIDIA CUDA/PTX
  (Linux, zero-SDK dynamic `libcuda` with PTX disk cache), scaling from inline hash tables
  to flat-to-partitioned exact `SLAB` with **zero lossy fingerprints** and automatic CPU
  fallback for ineligible models (or violation replay for shortest traces). Verified exact
  runs: EWD998 N=4 (248M exact states in 0.70 s BFS on RTX 2080 Ti CUDA / 1.33 s on Apple
  M4 Pro Metal), LamportMutex N=4 (561.7M exact states in 13.17 s on M4 Pro), and
  PaxosCommit `two_rms` (1.32M exact 6-word states in 22.4 ms CUDA / 45 ms Metal).
- **Never checks the same thing twice.** If nothing changed, the answer comes from the cache.
- **Proves invariants for all sizes.** `spock prove` verifies inductive invariants across
  unbounded types (`type RM;`) and constants (`const N: Int;`), using a built-in EPR prover
  and Z3/cvc5, decodes failures into concrete two-state counterexamples, and automatically
  triages whether each CTI pre-state is reachable (real bug) or unreachable (strengthen
  `inductive`). `spock check --symbolic --depth N` runs bounded symbolic checking via SMT.
- **Checks your code against the spec.** `spock trace` reads a log of a real run (from a
  file or stdin `-`), checks conformance and invariants, and enforces action/field/stutter
  coverage gates (`--require-all-actions`, `--require-all-fields`, `--max-stutters`).
- **Runs in the browser and Workers.** Try spock directly at
  [spock.leostera.dev/try](https://spock.leostera.dev/try) — `spock_wasm` runs model
  checking and trace validation locally in WebAssembly across browsers, Node, and
  Cloudflare Workers (`workerd`).
- **Ready for CI.** Running `spock` (or `spock test specs/`) checks every model in parallel
  against its `expect` setting (including bug models that must fail), exit codes say what
  was found, and `--json` gives the full report.

## Install

From Cargo (Rust 1.90 or newer):

```console
$ cargo install --locked spock-cli
```

Or from npm / Bun (prebuilt binaries for macOS, Linux and Windows):

```console
$ bun add -D spock-cli && bun run spock
```

## Examples

Start with [a two-place museum](examples/museum_capacity.spock): what happens if someone skips the ticket check?
The [example catalogue](examples/README.md) pairs each design with a model that is *supposed* to fail. It also
covers recovery routes, deadlines measured in state changes, review history, random retries and wrapping packet
numbers. Run the full catalogue with Spock 0.13.0 from the [v0.13.0 checkout](https://github.com/leostera/spock/tree/v0.13.0):

```sh
spock test --workers 1 examples/
```

## Your first spec

Two processes each add one to a shared counter. Each one reads the counter into a register,
then writes the register plus one. Save this as `counter.spock`:

```rust
type Proc;

type Pc = | Read | Write | Done

struct State {
    x: Int,
    pc: Map<Proc, Pc>,
    reg: Map<Proc, Int>,
}

impl State {
    action init() -> State {
        State {
            x: 0,
            pc: { p -> Read for p: Proc },
            reg: { p -> 0 for p: Proc },
        }
    }

    action read(self, p: Proc) -> State {
        require self.pc[p] == Read;
        Self { ..self, reg: self.reg.update(p, self.x), pc: self.pc.update(p, Write) }
    }

    action write(self, p: Proc) -> State {
        require self.pc[p] == Write;
        Self { ..self, x: self.reg[p] + 1, pc: self.pc.update(p, Done) }
    }

    action next(self) -> State {
        any p: Proc {
            any { self.read(p), self.write(p) }
        }
    }

    fn no_lost_update(self) -> Bool {
        all p: Proc { self.pc[p] == Done } ==> self.x == self.pc.len()
    }
}

model two_procs {
    type Proc = {a, b};
    init = State::init;
    next = State::next;
    invariants = [State::no_lost_update];
    deadlock = false;
}
```

An action takes the current state and returns the next one. `require` says when it can run,
and `any` lets spock pick any process. A model says which values to check with and what must
hold. Check it:

```console
$ spock check counter.spock
error: invariant State::no_lost_update is violated
  --> counter.spock:36:8
   |
36 |     fn no_lost_update(self) -> Bool {
   |        ^^^^^^^^^^^^^^
a shortest behavior to a state that violates it, 5 states:
  1  State::init
       x = 0
       pc = {a -> Read, b -> Read}
       reg = {a -> 0, b -> 0}
  2  State::read(a)
       pc[a] = Write
  3  State::read(b)
       pc[b] = Write
  4  State::write(a)
       x = 1
       pc[a] = Done
  5  State::write(b)
       pc[b] = Done
two_procs: 12 distinct states, depth 5 (13 generated in 0.00 s)
🖖 "Once you have eliminated the impossible, whatever remains, however improbable, must be the truth." — Spock
```

Both processes read 0 before either writes, so one update is lost and the counter ends at 1.

## Ask questions about time

An invariant says no single state is bad. Many real failures only show up across states: a
request that is never answered, a recovery that could happen but never has to, a deadline
missed by one step, a release that shipped without a review, retries that keep losing.
Each of these is one property in spock, a `fn` that returns `Temporal`, listed in a model's
`properties`. spock checks it against every state the model can reach, and when the answer
is no, it shows you the run that proves it.

| You want to know | Write | Try |
|---|---|---|
| Does it always finish, if steps keep happening? | `eventually(P)`, with `fairness` | [Tide ferry](examples/tide_ferry.spock) |
| From every state we can reach, is there still a way back? | `always(possibly(P))` | [Recovery routes](examples/recovery_routes.spock) |
| Does every path get back? | `inevitably(P)` | [Recovery routes](examples/recovery_routes.spock) |
| Can some path stay in P forever? | `potentially_always(P)` | [Recovery routes](examples/recovery_routes.spock) |
| Is every request answered within two steps? | `within(2) { leads_to(A, B) }` | [Lease deadline](examples/lease_deadline.spock) |
| Was this release reviewed before it shipped? | `always(B ==> once(A))` | [Signed release](examples/signed_release.spock) |
| Do random retries get through with probability one? | `almost_surely(eventually(P))` | [Retry delivery](examples/retry_delivery.spock) |

Each example also has a model that is supposed to fail, so you can see the answer change.
`spock test examples/` runs them all.

### Something eventually happens

`eventually(P)` asks about every run. By default nothing forces a system to take another
step, so for the counter above spock shows a run that never starts. Say which steps must
keep happening:

```rust
fn finishes() -> Temporal { eventually(|s: State| all p: Proc { s.pc[p] == Done }) }

// in the model
fairness = [weakly_fair(State::next)];
```

`weakly_fair(a)` means an action that stays enabled eventually runs, and `strongly_fair(a)`
means one that is enabled again and again eventually runs. In the
[tide ferry](examples/tide_ferry.spock) the tide keeps closing the channel: under weak
fairness the ferry can wait forever, and under strong fairness it sails.
`leads_to(A, B)` says every `A` is followed by a `B`.

### Possible versus inevitable

"After an outage, can we still get back to serving?" and "will we?" are different
questions. Confusing them is how a runbook gets written for a recovery that never has to
happen. spock answers both, on the full graph of reachable states:

```rust
// From every reachable state, some path gets back to serving.
fn routes_exist() -> Temporal { always(possibly(State::serving)) }
// Every path gets back.
fn must_recover() -> Temporal { inevitably(State::serving) }
// Some path never does.
fn can_wait() -> Temporal { potentially_always(State::offline) }
```

In [Recovery routes](examples/recovery_routes.spock) the operators can switch between two
recovery plans forever. A way back always exists, so the first property holds. Recovery is
not inevitable, and spock prints the loop that avoids it. `possibly_next(P)` asks whether a
single step that changes the state reaches `P`. The paths these questions follow keep
making progress: they may pause, but they don't stop while a step that changes the state
is available. A deadlock outside `P` still counts against `inevitably(P)`.

### Deadlines in steps, not seconds

```rust
fn respond_in_time() -> Temporal {
    within(2) { leads_to(State::requested, State::released) }
}
```

Every request to release the lease completes within two changes of state. spock counts
changes, not wall-clock time and not repeats of the same state, so waiting in place doesn't
spend the budget and the answer doesn't depend on how fast a machine is. In
[Lease deadline](examples/lease_deadline.spock) draining takes one change and releasing
another: two is enough, one is not, and spock shows the path to the request that can miss
it. `within(k)` also bounds `possibly`, `inevitably` and `always` inside it, and `k` is a
literal.

### What happened before

```rust
fn review_precedes_release() -> Temporal {
    always(State::published ==> once(State::reviewed))
}
```

A flag in the state can only tell you that a review happened somewhere. `once` asks whether
it happened on *this* release's own history. In [Signed release](examples/signed_release.spock)
a fast track reaches the same queued state without a review, and spock prints the shortest
history that published unreviewed. You can also ask whether `P` held at every point so far,
`historically(P)`; ever since `Q`, `since(P, Q)`; one step ago, `previously(P)`; or in the
last different state, `prev_distinct(P)`.

### When outcomes are random

```rust
// in `next`: either outcome can happen
random ack in {false, true} { State { delivered: ack } }

fn delivery_guaranteed() -> Temporal { almost_surely(eventually(State::arrived)) }
```

Some choices belong to the world, such as whether a packet is lost, and some to whoever
runs the system, such as whether to retry. `random` marks the first kind; `any` still means
the second. `almost_surely(eventually(P))` asks whether every way of making the second kind
of choice reaches `P` with probability one. You don't give weights: any positive chance
gets through if you keep trying, and spock decides it exactly, without sampling. In
[Retry delivery](examples/retry_delivery.spock) a sender that always retries delivers
almost surely. Once it may refuse to retry, it can refuse forever, and the property fails.
`positively_all(eventually(P))` and `positively_exists(eventually(P))` ask for a positive
chance under every way of choosing, or under some.

### What these checks don't do yet

- Questions about what is possible or inevitable, deadlines, history and probability run on
  the CPU over the complete graph. They can't yet be combined with `symmetry`, views,
  constraints or a model's `fairness`. `--gpu` falls back to the CPU, and `spock prove` and
  `--symbolic` don't check them.
- A `possibly` that holds reports the answer, not a path to the goal. A failed probability
  check names an initial state that can't be guaranteed, not one unlucky run.
- `spock trace` refuses models with `random`.

## Check a run of your code

Once the spec is right, check that the code follows it. Have the code log each step as a
line of JSON: the action, its arguments, and what it can see of the state after it. It may
leave out any part of the state. Here `b` read after `a` wrote, but still wrote 1:

```json
{"state":{"x":0}}
{"action":"read","args":["a"]}
{"action":"write","args":["a"],"state":{"x":1}}
{"action":"read","args":["b"]}
{"action":"write","args":["b"],"state":{"x":1}}
```

```console
$ spock trace counter.spock run.jsonl --model two_procs
error: no behavior of two_procs matches line 5 of run.jsonl
 --> run.jsonl:5:1
  |
5 | {"action":"write","args":["b"],"state":{"x":1}}
  | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
the spec's State::write(b) gives x = 2, and the line says x = 1
a behavior that matches lines 1 to 4, 4 states:
  1  State::init  // line 1
       x = 0
       pc = {a -> Read, b -> Read}
       reg = {a -> 0, b -> 0}
  2  State::read(a)  // line 2
       pc[a] = Write
  3  State::write(a)  // line 3
       x = 1
       pc[a] = Done
  4  State::read(b)  // line 4
       pc[b] = Write
       reg[b] = 1
two_procs: a behavior matches 4 of 5 states of run.jsonl (at most 1 candidate state, 7 generated in 0.00 s)
🖖 "Highly illogical. The trace departs from the specification." — Spock
```

A line without an action is any step, or none. A behavior `spock check` prints is a trace
too. When the code takes steps it can't log, such as a lost message, list their actions in
the model, `hidden = [State::lose];`, and any number of them may come between two lines.
In Rust tests, the `spock_trace` crate records traces directly (`Trace::init`/`step`) or
captures them from `tracing` (`features = ["tracing"]`) and `log` (`features = ["log"]`)
events, checking them in-process or writing `<test>.jsonl` files via `SPOCK_TRACE_DIR` for
`spock trace`.

## Coming from TLA+

| TLA+ | spock |
|---|---|
| `VARIABLES x, pc` | `struct State { x: Int, pc: Map<Proc, Pc> }` |
| `CONSTANT Proc`, and `Proc <- {a, b}` in the `.cfg` | `type Proc;`, and `type Proc = {a, b};` in a model |
| `Init`, `Next` | `action init() -> State`, `action next(self) -> State` |
| `\E p \in Proc : A(p)` | `any p: Proc { self.a(p) }` |
| `\A p \in Proc : pc[p] = "done"` | `all p: Proc { self.pc[p] == Done }` |
| an enabling condition | `require cond;` |
| `x' = x + 1 /\ pc' = [pc EXCEPT ![p] = "done"] /\ UNCHANGED y` | `Self { ..self, x: self.x + 1, pc: self.pc.update(p, Done) }` |
| `[]P`, `<>P`, `P ~> Q` | `always(..)`, `eventually(..)`, `leads_to(..)` |
| no TLA+ equivalent | `possibly(..)`, `inevitably(..)`, `within(k) { .. }`, `once(..)`, `since(..)`, `almost_surely(..)` |
| `WF_vars(Next)`, `SF_vars(A)` | `weakly_fair(State::next)`, `strongly_fair(State::a)` |
| `INVARIANT`, `PROPERTY`, `SYMMETRY` in the `.cfg` | `invariants = [..]`, `properties = [..]`, `symmetry = [..]` in a model |

## Learn more

- [`specs/`](specs/) has 125 specs ported from the TLA+ examples, among them Paxos, two-phase
  commit, the bakery algorithm, dining philosophers and Dijkstra's termination detection.
- [The language guide](docs/rfds/RFD0001-spock-language.md#guide-level-explanation) covers
  types, functions, actions, properties, fairness and models.
- `spock --help`, `spock check --help`, `spock prove --help`, `spock test --help` and
  `spock trace --help` list the options: `--model`, `--gpu`, `--symbolic`, `--depth`,
  `--filter`, `--workers`, `--json`, `--no-cache` and more. Running bare `spock` defaults to
  `spock test`.
- The exit code is 0 when everything holds, 10 for a false assumption, 11 for a deadlock, 12
  for an invariant, 13 for a property, 15 when an SMT solver returns unknown, and 150 for an
  error in the spec. `spock trace` exits 0 when a behavior matches, 12 or 13 when it
  violates an invariant or step property, 14 when none matches, and 16 when a coverage gate
  fails. `spock test` exits 0 when every model matches its `expect`, and 1 otherwise.
- [Branching paths and bounds](docs/rfds/RFD0012-branching-and-bounded-properties.md)
  defines possible and inevitable, deadlines, history and probability questions precisely,
  and [`formal/TypedTLA/`](formal/TypedTLA/) gives their meaning in Lean 4.
  [Liveness](docs/rfds/RFD0006-liveness.md) covers `eventually`, `leads_to` and fairness.
- [Trace validation](docs/rfds/RFD0008-trace-validation.md) says how `spock trace` matches
  a run against the spec, [proofs & symbolic checking](docs/rfds/RFD0009-contracts-and-proofs.md)
  covers `spock prove` and `spock check --symbolic`,
  [GPU model checking](docs/rfds/RFD0010-gpu-model-checking.md) covers `spock check --gpu`,
  and [WebAssembly & Workers](docs/rfds/RFD0011-wasm-and-workers.md) covers `spock_wasm`
  and the browser playground.
- The [feature benchmarks](bench/README.md#five-language-features-three-other-checkers) compare finite
  questions with NuSMV, PRISM and Quint → TLC. The [Node and Bun examples](examples/README.md#check-an-implementation-from-typescript)
  show how to check an observed run today. Draft designs cover a [shared test assertion](docs/rfds/RFD0013-test-runner-integrations.md),
  [live telemetry input](docs/rfds/RFD0014-live-telemetry.md), and an [always-on trace monitor](docs/rfds/RFD0015-continuous-trace-monitor.md).
- `spock skill` prints a skill that teaches coding agents to write, check and trace specs.
  Install it with `mkdir -p ~/.agents/skills/spock && spock skill > ~/.agents/skills/spock/SKILL.md`.

## Papers & citation

Two companion papers document the language, formal semantics, and implementation:

- **Spock (systems & tutorial):**
  [*Spock: Statically Typed Temporal Logic of Actions with Native Compilation, Automatic Proofs, and Trace Conformance*](https://spock.leostera.dev/paper.pdf)
  ([source](paper/spock.tex))
- **Typed TLA (formal foundations):**
  [*Typed Temporal Logic of Actions*](https://spock.leostera.dev/typed-tla.pdf)
  ([source](paper/typed-tla.tex), mechanized in pure Lean 4 under
  [`formal/TypedTLA/`](formal/TypedTLA/))

If you use Spock, Typed TLA, or the Lean 4 mechanization in research, talks, benchmarks, or
derivative tools, please cite the relevant paper (also available via GitHub's **Cite this
repository** button in [`CITATION.cff`](CITATION.cff)):

```bibtex
@misc{ostera2026spock,
  author       = {Leandro Ostera},
  title        = {Spock: Statically Typed Temporal Logic of Actions with Native Compilation, Automatic Proofs, and Trace Conformance},
  howpublished = {Technical Report, \url{https://spock.leostera.dev/paper.pdf}},
  year         = {2026}
}

@misc{ostera2026typedtla,
  author       = {Leandro Ostera},
  title        = {Typed Temporal Logic of Actions},
  howpublished = {Technical Report, \url{https://spock.leostera.dev/typed-tla.pdf}},
  year         = {2026}
}
```

## License

MIT, in [`LICENSE`](LICENSE). The specs in [`specs/`](specs/) are ports of
[tlaplus/Examples](https://github.com/tlaplus/Examples), MIT-licensed by the TLA+ project and
its contributors.
