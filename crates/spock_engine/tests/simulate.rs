//! Deterministic seeded random-walk simulation (RFD0016): determinism, seed diversity,
//! MachineCode vs VM parity, round-trip validation with `spock_engine::validate`, action
//! weighting, constraints, deadlocks, terminals, invariants, and step properties.

mod common;

use common::load;
use spock_engine::{
    Backend, Outcome, Value, simulate,
    simulate::{ActionWeight, Options},
    simulate_on,
    trace::{Options as TraceOptions, Outcome as TraceOutcome},
    validate,
};
use spock_ir::{ActionId, Event, Program, Seen, Trace};

const PROTOCOL: &str = r#"
type Node;

struct State {
    count: 0..=8,
    owner: Option<Node>,
    resets: 0..=8,
}

impl State {
    action init() -> State {
        State { count: 0, owner: None, resets: 0 }
    }

    action claim(self, n: Node) -> State {
        require self.owner == None;
        Self { ..self, owner: Some(n) }
    }

    action bump(self) -> State {
        require self.owner != None && self.count < 8;
        Self { ..self, count: self.count + 1 }
    }

    action release(self) -> State {
        require self.owner != None;
        Self { ..self, owner: None }
    }

    action reset(self) -> State {
        require self.resets < 8;
        Self { count: 0, owner: None, resets: self.resets + 1 }
    }

    action next(self) -> State {
        any {
            any n: Node { self.claim(n) },
            self.bump(),
            self.release(),
            self.reset(),
        }
    }

    fn bounded(self) -> Bool {
        self.count <= 8 && self.resets <= 8
    }
}

model safe {
    type Node = {a, b};
    init = State::init;
    next = State::next;
    invariants = [State::bounded];
    deadlock = false;
}
"#;

fn action_id(program: &Program, name: &str) -> ActionId {
    let idx = program
        .actions
        .iter()
        .position(|a| a.name == name)
        .unwrap_or_else(|| panic!("missing action {name}"));
    ActionId(idx as u32)
}

fn to_trace(steps: &[spock_engine::State]) -> Trace {
    let events = steps
        .iter()
        .enumerate()
        .map(|(i, s)| Event {
            action: s.action.map(|id| (id, s.args.iter().cloned().map(Seen::Is).collect())),
            state: Seen::Fields(s.fields.iter().cloned().map(Seen::Is).collect()),
            line: (i + 1) as u32,
        })
        .collect();
    Trace { events }
}

#[test]
fn seeded_walks_are_deterministic_and_equal_across_backends() {
    let program = load(PROTOCOL, "safe");
    let opts = Options { seed: 42, traces: 40, depth: 12, weights: Vec::new() };
    let mc1 = simulate_on(&program, &opts, Backend::MachineCode);
    let mc2 = simulate_on(&program, &opts, Backend::MachineCode);
    let vm = simulate_on(&program, &opts, Backend::Vm);

    assert_eq!(mc1.outcome, Outcome::Ok);
    assert_eq!(mc1.traces.len(), 40);
    assert_eq!(mc1.traces, mc2.traces, "same seed must emit identical traces");
    assert_eq!(mc1.traces, vm.traces, "MachineCode and VM must emit identical traces");

    let other = simulate(&program, &Options { seed: 43, ..opts });
    assert_eq!(other.outcome, Outcome::Ok);
    assert_ne!(mc1.traces, other.traces, "different seeds must diverge");
}

#[test]
fn thousand_simulated_traces_round_trip_through_trace_validator() {
    let program = load(PROTOCOL, "safe");
    let opts = Options { seed: 7, traces: 1_000, depth: 15, weights: Vec::new() };
    let report = simulate(&program, &opts);
    assert_eq!(report.outcome, Outcome::Ok);
    assert_eq!(report.traces.len(), 1_000);
    for (idx, sim_trace) in report.traces.iter().enumerate() {
        assert_eq!(sim_trace.index, idx);
        assert!(sim_trace.steps.len() <= 16);
        assert!(sim_trace.steps[0].action.is_none());
        let trace = to_trace(&sim_trace.steps);
        let checked = validate(&program, &trace, &TraceOptions::default());
        assert!(
            matches!(checked.outcome, TraceOutcome::Matches { .. }),
            "simulated trace {idx} failed validation: {checked:?}"
        );
    }
}

#[test]
fn action_weights_steer_selection_deterministically_and_validate_inputs() {
    let program = load(PROTOCOL, "safe");
    let reset = action_id(&program, "State::reset");
    let count_resets = |report: &spock_engine::simulate::Report| -> usize {
        report.traces.iter().flat_map(|t| &t.steps).filter(|s| s.action == Some(reset)).count()
    };

    let unweighted =
        simulate(&program, &Options { seed: 99, traces: 200, depth: 12, weights: Vec::new() });
    let downweighted = simulate(
        &program,
        &Options {
            seed: 99,
            traces: 200,
            depth: 12,
            weights: vec![ActionWeight { action: reset, numerator: 1, denominator: 8 }],
        },
    );
    let vm_downweighted = simulate_on(
        &program,
        &Options {
            seed: 99,
            traces: 200,
            depth: 12,
            weights: vec![ActionWeight { action: reset, numerator: 1, denominator: 8 }],
        },
        Backend::Vm,
    );

    assert_eq!(unweighted.outcome, Outcome::Ok);
    assert_eq!(downweighted.outcome, Outcome::Ok);
    assert_eq!(downweighted.traces, vm_downweighted.traces);
    let base_resets = count_resets(&unweighted);
    let steered_resets = count_resets(&downweighted);
    assert!(
        steered_resets * 3 < base_resets,
        "expected 1/8 weight to reduce resets significantly (base={base_resets}, steered={steered_resets})"
    );

    // Invalid weights are rejected cleanly.
    let zero_num = simulate(
        &program,
        &Options {
            weights: vec![ActionWeight { action: reset, numerator: 0, denominator: 1 }],
            ..Options::default()
        },
    );
    assert!(matches!(zero_num.outcome, Outcome::Error { .. }), "{zero_num:?}");

    let dup = simulate(
        &program,
        &Options {
            weights: vec![
                ActionWeight { action: reset, numerator: 1, denominator: 2 },
                ActionWeight { action: reset, numerator: 1, denominator: 4 },
            ],
            ..Options::default()
        },
    );
    assert!(matches!(dup.outcome, Outcome::Error { .. }), "{dup:?}");
}

#[test]
fn handles_terminating_models_deadlocks_constraints_invariants_and_depth_zero() {
    let spec = r#"
struct State { x: 0..=4 }
impl State {
    action init() -> State { State { x: 0 } }
    action inc(self) -> State {
        require self.x < 3;
        Self { x: self.x + 1 }
    }
    action next(self) -> State { self.inc() }
    fn done(self) -> Bool { self.x == 3 }
    fn le_one(self) -> Bool { self.x <= 1 }
    fn no_jump_to_two(self, after: State) -> Bool { after.x != 2 }
    fn cap_two(self) -> Bool { self.x <= 2 }
}
model terminating {
    init = State::init;
    next = State::next;
    deadlock = false;
}
model deadlocking {
    init = State::init;
    next = State::next;
    deadlock = true;
}
model with_terminal {
    init = State::init;
    next = State::next;
    deadlock = true;
    terminal = State::done;
}
model constrained {
    init = State::init;
    next = State::next;
    constraints = [State::cap_two];
    deadlock = true;
}
model broken_inv {
    init = State::init;
    next = State::next;
    invariants = [State::le_one];
    deadlock = false;
}
model broken_step {
    init = State::init;
    next = State::next;
    step_properties = [State::no_jump_to_two];
    deadlock = false;
}
"#;

    // depth = 0 emits just the initial state.
    let term = load(spec, "terminating");
    let d0 = simulate(&term, &Options { seed: 1, traces: 3, depth: 0, weights: Vec::new() });
    assert_eq!(d0.outcome, Outcome::Ok);
    assert!(d0.traces.iter().all(|t| t.steps.len() == 1));

    // Terminating model ends cleanly at x = 3 (4 states) even when depth = 10.
    let ended = simulate(&term, &Options { seed: 1, traces: 3, depth: 10, weights: Vec::new() });
    assert_eq!(ended.outcome, Outcome::Ok);
    assert!(ended.traces.iter().all(|t| t.steps.len() == 4));
    assert_eq!(ended.traces[0].steps[3].fields, vec![Value::Int(3)]);

    // Deadlocking model reports Deadlock at x = 3.
    let dead = load(spec, "deadlocking");
    let dead_r = simulate(&dead, &Options { seed: 1, traces: 2, depth: 10, weights: Vec::new() });
    assert!(matches!(dead_r.outcome, Outcome::Deadlock { ref trace } if trace.len() == 4));

    // Terminal predicate prevents Deadlock.
    let with_term = load(spec, "with_terminal");
    let ok_term =
        simulate(&with_term, &Options { seed: 1, traces: 2, depth: 10, weights: Vec::new() });
    assert_eq!(ok_term.outcome, Outcome::Ok);
    assert_eq!(ok_term.traces[0].steps.len(), 4);

    // State constraint stops cleanly at x = 2 without false deadlock.
    let con = load(spec, "constrained");
    let con_r = simulate(&con, &Options { seed: 1, traces: 2, depth: 10, weights: Vec::new() });
    assert_eq!(con_r.outcome, Outcome::Ok);
    assert_eq!(con_r.traces[0].steps.len(), 3);

    // Invariant violation stops and reports the violating trace.
    let inv = load(spec, "broken_inv");
    let inv_r = simulate(&inv, &Options { seed: 1, traces: 2, depth: 10, weights: Vec::new() });
    assert!(
        matches!(inv_r.outcome, Outcome::InvariantViolated { ref name, ref trace } if name == "State::le_one" && trace.len() == 3),
        "{inv_r:?}"
    );

    // Step property violation stops and reports the violating trace.
    let step_p = load(spec, "broken_step");
    let step_r = simulate(&step_p, &Options { seed: 1, traces: 2, depth: 10, weights: Vec::new() });
    assert!(
        matches!(step_r.outcome, Outcome::PropertyViolated { ref name, ref trace } if name == "State::no_jump_to_two" && trace.len() == 3),
        "{step_r:?}"
    );
}
