//! Deterministic seeded random-walk trace generation (RFD0016).
//!
//! Runs a compiled model forward from concrete initial states for a requested number of traces
//! and step depth, choosing among valid successors with a fixed 64-bit PRNG seeded by
//! [`Options::seed`]. Both native machine code and the VM backend emit identical traces for the
//! same seed and options.

use std::time::Duration;

use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use spock_ir::{Action, ActionId, Local, Program, Span};

use crate::{
    Backend,
    clock::Instant,
    code::{Arg, Compiled, Fields, Site, Src},
    compile::compile,
    properties,
    report::{Ending, Outcome, State, Value, decode, decode_fields, decode_overflowing},
    rt::Heap,
    search::{failing, panic_message},
    store::{FIRST_LOG2, Store},
    threads,
    vm::Vm,
    word::Word,
};

/// Positive rational weight (`numerator / denominator`) steering how often an action is chosen
/// relative to unweighted actions (whose default weight is `1 / 1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionWeight {
    pub action: ActionId,
    pub numerator: u32,
    pub denominator: u32,
}

/// How to generate deterministic seeded random-walk traces of a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Options {
    /// Deterministic 64-bit PRNG seed.
    pub seed: u64,
    /// Number of traces to generate.
    pub traces: usize,
    /// Maximum number of steps after the initial state per trace.
    pub depth: usize,
    /// Optional per-action weights (unlisted actions default to `1 / 1`).
    #[serde(default)]
    pub weights: Vec<ActionWeight>,
}

impl Default for Options {
    fn default() -> Self {
        Self { seed: 0, traces: 1, depth: 20, weights: Vec::new() }
    }
}

/// One simulated concrete behavior of the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimulatedTrace {
    pub index: usize,
    pub steps: Vec<State>,
}

/// What seeded random-walk simulation found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub seed: u64,
    pub requested_traces: usize,
    pub depth: usize,
    pub generated: u64,
    pub elapsed: Duration,
    pub outcome: Outcome,
    pub unchecked: Vec<String>,
    pub traces: Vec<SimulatedTrace>,
}

/// Deterministic Xoshiro256** PRNG seeded via SplitMix64 (identical on 32-bit and 64-bit targets).
struct Rng([u64; 4]);

impl Rng {
    fn new(mut seed: u64) -> Self {
        let mut next_splitmix = || {
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = seed;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        };
        Self([next_splitmix(), next_splitmix(), next_splitmix(), next_splitmix()])
    }

    fn next_u64(&mut self) -> u64 {
        let result = self.0[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.0[1] << 17;
        self.0[2] ^= self.0[0];
        self.0[3] ^= self.0[1];
        self.0[1] ^= self.0[2];
        self.0[0] ^= self.0[3];
        self.0[2] ^= t;
        self.0[3] = self.0[3].rotate_left(45);
        result
    }

    /// Unbiased uniform integer in `0..bound` (caller guarantees `bound > 0`).
    fn next_below(&mut self, bound: u64) -> u64 {
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let value = self.next_u64();
            if value >= threshold {
                return value % bound;
            }
        }
    }

    /// Unbiased uniform integer in `0..bound` (caller guarantees `bound > 0`).
    fn next_below_u128(&mut self, bound: u128) -> u128 {
        if let Ok(small) = u64::try_from(bound) {
            return u128::from(self.next_below(small));
        }
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let value = (u128::from(self.next_u64()) << 64) | u128::from(self.next_u64());
            if value >= threshold {
                return value % bound;
            }
        }
    }
}

/// Runs seeded random-walk simulation on `program` using `backend`.
pub(crate) fn simulate(program: &Program, options: &Options, backend: Backend) -> Report {
    let started = Instant::now();
    let joined = threads::on_big_stack(|| run(program, options, started, backend));
    joined.unwrap_or_else(|panic| {
        let message = panic_message(&*panic);
        finish_report(
            options,
            started,
            0,
            Vec::new(),
            Vec::new(),
            Outcome::Error { message, span: None, trace: Vec::new() },
        )
    })
}

fn finish_report(
    options: &Options,
    started: Instant,
    generated: u64,
    unchecked: Vec<String>,
    traces: Vec<SimulatedTrace>,
    outcome: Outcome,
) -> Report {
    Report {
        seed: options.seed,
        requested_traces: options.traces,
        depth: options.depth,
        generated,
        elapsed: started.elapsed(),
        outcome,
        unchecked,
        traces,
    }
}

fn err_outcome(message: String, span: Option<Span>, trace: Vec<State>) -> Outcome {
    Outcome::Error { message, span, trace }
}

fn grow(store: &Store) {
    while store.len() * 2 > store.capacity() {
        let log2 = store.capacity().trailing_zeros() + 1;
        // SAFETY: simulation runs on one thread, which isn't using the store.
        unsafe { store.grow(log2, 1) };
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn resolve_weights(
    program: &Program,
    compiled: &Compiled,
    weights: &[ActionWeight],
) -> Result<Option<Vec<u64>>, String> {
    if weights.is_empty() {
        return Ok(None);
    }
    let mut is_step = vec![false; program.actions.len()];
    for site in &compiled.code.sites {
        is_step[site.action as usize] = true;
    }
    let mut seen = vec![false; program.actions.len()];
    let mut lcm_den = 1u64;
    for w in weights {
        let idx = w.action.index();
        let Some(action) = program.actions.get(idx) else {
            return Err("weight references an action the spec lacks".into());
        };
        if !is_step[idx] {
            return Err(format!(
                "weight lists {}, which names no step of next: spock names a step by the \
                 innermost action it calls on `self` in tail position",
                action.name
            ));
        }
        if w.numerator == 0 || w.denominator == 0 {
            return Err(format!(
                "weight for {} must have positive numerator and denominator",
                action.name
            ));
        }
        if seen[idx] {
            return Err(format!("duplicate weight for {}", action.name));
        }
        seen[idx] = true;
        let den = u64::from(w.denominator);
        let g = gcd(lcm_den, den);
        lcm_den = (lcm_den / g)
            .checked_mul(den)
            .ok_or_else(|| "action weight denominators overflowed u64".to_owned())?;
    }
    let mut table = vec![lcm_den; program.actions.len()];
    for w in weights {
        let scale = lcm_den / u64::from(w.denominator);
        let scaled = u64::from(w.numerator)
            .checked_mul(scale)
            .ok_or_else(|| "scaled action weight overflowed u64".to_owned())?;
        table[w.action.index()] = scaled;
    }
    Ok(Some(table))
}

fn params(action: &Action) -> &[Local] {
    let skip = usize::from(action.locals.first().is_some_and(|l| l.name == "self"));
    &action.locals[skip..action.params as usize]
}

fn push_args_of(site: &Site, regs: &[Word], out: &mut Vec<Word>) {
    out.extend(site.args.iter().map(|arg| match arg {
        Arg::Reg(reg) => regs[*reg as usize],
        Arg::Cur | Arg::Next => Word::ABSENT,
    }));
}

struct Candidate {
    site: u32,
    slots_start: usize,
    args_start: usize,
    args_len: usize,
    overflow: Option<Vec<Option<Word>>>,
    weight: u64,
}

#[derive(Default)]
struct Scratch {
    cands: Vec<Candidate>,
    slots: Vec<Word>,
    args: Vec<Word>,
}

impl Scratch {
    fn clear(&mut self) {
        self.cands.clear();
        self.slots.clear();
        self.args.clear();
    }
}

struct Simulator<'a, 's> {
    program: &'a Program,
    compiled: &'a Compiled,
    store: &'s Store,
    weights: Option<Vec<u64>>,
    generated: u64,
}

impl<'s> Simulator<'_, 's> {
    fn decode_args(
        &self,
        site: &Site,
        words: &[Word],
        cur: &[Word],
        next: &[Word],
        overflow: Option<&[Option<Word>]>,
    ) -> Vec<Value> {
        let layout = &self.compiled.code.layout;
        let action_params = params(&self.program.actions[site.action as usize]);
        site.args
            .iter()
            .zip(words)
            .zip(action_params)
            .map(|((arg, w), param)| match arg {
                Arg::Reg(_) => decode(self.program, self.store, *w, param.ty),
                Arg::Cur => Value::Struct(
                    self.program.state,
                    decode_fields(self.program, layout, self.store, cur),
                ),
                Arg::Next => {
                    let fields = match overflow {
                        Some(o) => decode_overflowing(self.program, layout, self.store, next, o),
                        None => decode_fields(self.program, layout, self.store, next),
                    };
                    Value::Struct(self.program.state, fields)
                }
            })
            .collect()
    }

    fn check_assumptions(&self, checks: &mut Vm<'_, 's>, heap: &mut Heap<'s>) -> Option<Outcome> {
        for assumption in &self.compiled.assumptions {
            match checks.holds(heap, &assumption.entry, &[], None) {
                Ok(true) => {}
                Ok(false) => {
                    return Some(Outcome::AssumptionViolated { name: assumption.name.clone() });
                }
                Err(err) => {
                    let message = format!("evaluating {}: {}", assumption.name, err.message);
                    return Some(err_outcome(message, err.span, Vec::new()));
                }
            }
        }
        None
    }

    fn collect_initial(
        &mut self,
        vm: &mut Vm<'_, 's>,
        checks: &mut Vm<'_, 's>,
        heap: &mut Heap<'s>,
    ) -> Result<Vec<Vec<Word>>, Outcome> {
        let mut init_states: Vec<Vec<Word>> = Vec::new();
        let mut seen = FxHashSet::<Box<[Word]>>::default();
        let mut violation: Option<Outcome> = None;
        let layout = &self.compiled.code.layout;
        grow(self.store);
        let init_run = vm.run(heap, &self.compiled.init, &[], &mut |heap, state, emitted| {
            self.generated += 1;
            let in_model = match emitted.overflow {
                Some(overflow) => checks
                    .with_overflow(Src::Cur, overflow, |vm| {
                        failing(vm, heap, &self.compiled.constraints, state, None, Fields::ALL)
                    })?
                    .is_none(),
                None => {
                    failing(checks, heap, &self.compiled.constraints, state, None, Fields::ALL)?
                        .is_none()
                }
            };
            if !in_model {
                return Ok(true);
            }
            if let Some(overflow) = emitted.overflow {
                let name = self
                    .compiled
                    .types
                    .overflowing(heap.store, state, overflow)
                    .unwrap_or("State")
                    .to_owned();
                let fields = decode_overflowing(self.program, layout, heap.store, state, overflow);
                violation = Some(Outcome::InvariantViolated {
                    name,
                    trace: vec![State { action: None, args: Vec::new(), fields }],
                });
                return Ok(false);
            }
            if seen.contains(state) {
                return Ok(true);
            }
            if let Some(outcome) = self.check_initial_state(checks, heap, state)? {
                violation = Some(outcome);
                return Ok(false);
            }
            seen.insert(Box::<[Word]>::from(state));
            init_states.push(state.to_vec());
            Ok(true)
        });
        if let Err(err) = init_run {
            let message = format!("computing the initial states: {}", err.message);
            return Err(err_outcome(message, err.span, Vec::new()));
        }
        if let Some(outcome) = violation {
            return Err(outcome);
        }
        Ok(init_states)
    }

    fn check_initial_state(
        &self,
        checks: &mut Vm<'_, 's>,
        heap: &mut Heap<'s>,
        state: &[Word],
    ) -> Result<Option<Outcome>, crate::rt::Error> {
        let layout = &self.compiled.code.layout;
        let init_trace = |store: &Store| {
            vec![State {
                action: None,
                args: Vec::new(),
                fields: decode_fields(self.program, layout, store, state),
            }]
        };
        if let Some(name) = self.compiled.types.failing(heap.store, state, None) {
            return Ok(Some(Outcome::InvariantViolated {
                name: name.to_owned(),
                trace: init_trace(heap.store),
            }));
        }
        if let Some(name) =
            failing(checks, heap, &self.compiled.invariants, state, None, Fields::ALL)?
        {
            return Ok(Some(Outcome::InvariantViolated { name, trace: init_trace(heap.store) }));
        }
        if let Some(name) = failing(checks, heap, &self.compiled.initial, state, None, Fields::ALL)?
        {
            return Ok(Some(Outcome::TemporalViolated {
                name,
                trace: init_trace(heap.store),
                ending: Ending::Prefix,
            }));
        }
        Ok(None)
    }

    fn collect_candidates(
        &mut self,
        vm: &mut Vm<'_, 's>,
        checks: &mut Vm<'_, 's>,
        heap: &mut Heap<'s>,
        cur: &[Word],
        scratch: &mut Scratch,
    ) -> Result<u64, crate::rt::Error> {
        scratch.clear();
        let layout = &self.compiled.code.layout;
        let mut raw_count = 0u64;
        vm.run(heap, &self.compiled.next, cur, &mut |heap, succ, emitted| {
            self.generated += 1;
            raw_count += 1;
            let in_model = self.step_allowed(checks, heap, cur, succ, emitted.overflow)?;
            if !in_model {
                return Ok(true);
            }
            let site = &self.compiled.code.sites[emitted.site as usize];
            let weight = self.weights.as_ref().map_or(1, |table| table[site.action as usize]);
            let slots_start = scratch.slots.len();
            scratch.slots.extend_from_slice(succ);
            let args_start = scratch.args.len();
            push_args_of(site, emitted.regs, &mut scratch.args);
            let args_len = scratch.args.len() - args_start;
            scratch.cands.push(Candidate {
                site: emitted.site,
                slots_start,
                args_start,
                args_len,
                overflow: emitted.overflow.map(|o| o.to_vec()),
                weight,
            });
            Ok(true)
        })?;
        let _ = layout;
        Ok(raw_count)
    }

    fn step_allowed(
        &self,
        checks: &mut Vm<'_, 's>,
        heap: &mut Heap<'s>,
        cur: &[Word],
        succ: &[Word],
        overflow: Option<&[Option<Word>]>,
    ) -> Result<bool, crate::rt::Error> {
        if let Some(overflow) = overflow {
            let state_ok = checks
                .with_overflow(Src::Cur, overflow, |vm| {
                    failing(vm, heap, &self.compiled.constraints, succ, None, Fields::ALL)
                })?
                .is_none();
            if !state_ok {
                return Ok(false);
            }
            return Ok(checks
                .with_overflow(Src::Next, overflow, |vm| {
                    failing(vm, heap, &self.compiled.step_constraints, cur, Some(succ), Fields::ALL)
                })?
                .is_none());
        }
        let changed = if self.compiled.constraints.is_empty() {
            Fields::ALL
        } else {
            self.compiled.code.layout.changed(cur, succ)
        };
        if failing(checks, heap, &self.compiled.constraints, succ, None, changed)?.is_some() {
            return Ok(false);
        }
        Ok(failing(checks, heap, &self.compiled.step_constraints, cur, Some(succ), Fields::ALL)?
            .is_none())
    }

    fn choose_index(&self, rng: &mut Rng, cands: &[Candidate]) -> usize {
        if self.weights.is_none() {
            return rng.next_below(cands.len() as u64) as usize;
        }
        let total: u128 = cands.iter().map(|c| u128::from(c.weight)).sum();
        let target = rng.next_below_u128(total);
        let mut acc = 0u128;
        for (i, c) in cands.iter().enumerate() {
            acc += u128::from(c.weight);
            if target < acc {
                return i;
            }
        }
        cands.len() - 1
    }

    fn check_deadlock(
        &self,
        checks: &mut Vm<'_, 's>,
        heap: &mut Heap<'s>,
        cur: &[Word],
        steps: &mut Vec<State>,
    ) -> Option<Outcome> {
        if !self.compiled.deadlock {
            return None;
        }
        let Some(terminal) = &self.compiled.terminal else {
            return Some(Outcome::Deadlock { trace: std::mem::take(steps) });
        };
        match checks.holds(heap, &terminal.entry, cur, None).map_err(|e| e.context(&terminal.name))
        {
            Ok(true) => None,
            Ok(false) => Some(Outcome::Deadlock { trace: std::mem::take(steps) }),
            Err(err) => Some(err_outcome(err.message, err.span, std::mem::take(steps))),
        }
    }

    fn apply_chosen(
        &self,
        checks: &mut Vm<'_, 's>,
        heap: &mut Heap<'s>,
        cur: &mut [Word],
        chosen: &Candidate,
        scratch: &Scratch,
        steps: &mut Vec<State>,
    ) -> Option<Outcome> {
        let layout = &self.compiled.code.layout;
        let vars = self.compiled.vars;
        let succ = &scratch.slots[chosen.slots_start..chosen.slots_start + vars];
        let arg_words = &scratch.args[chosen.args_start..chosen.args_start + chosen.args_len];
        let site = &self.compiled.code.sites[chosen.site as usize];
        let action = Some(ActionId(site.action));

        if let Some(overflow) = &chosen.overflow {
            let name = self
                .compiled
                .types
                .overflowing(self.store, succ, overflow)
                .unwrap_or("State")
                .to_owned();
            let fields = decode_overflowing(self.program, layout, self.store, succ, overflow);
            let args = self.decode_args(site, arg_words, cur, succ, Some(overflow));
            steps.push(State { action, args, fields });
            return Some(Outcome::InvariantViolated { name, trace: std::mem::take(steps) });
        }

        let args = self.decode_args(site, arg_words, cur, succ, None);
        let fields = decode_fields(self.program, layout, self.store, succ);
        steps.push(State { action, args, fields });

        if let Some(name) = self.compiled.types.failing(self.store, succ, Some(cur)) {
            return Some(Outcome::InvariantViolated {
                name: name.to_owned(),
                trace: std::mem::take(steps),
            });
        }
        if !self.compiled.invariants.is_empty() {
            let changed = layout.changed(cur, succ);
            match failing(checks, heap, &self.compiled.invariants, succ, None, changed) {
                Ok(Some(name)) => {
                    return Some(Outcome::InvariantViolated { name, trace: std::mem::take(steps) });
                }
                Err(err) => {
                    return Some(err_outcome(err.message, err.span, std::mem::take(steps)));
                }
                Ok(None) => {}
            }
        }
        if !self.compiled.step_properties.is_empty() && succ != cur {
            match failing(
                checks,
                heap,
                &self.compiled.step_properties,
                cur,
                Some(succ),
                Fields::ALL,
            ) {
                Ok(Some(name)) => {
                    return Some(Outcome::PropertyViolated { name, trace: std::mem::take(steps) });
                }
                Err(err) => {
                    return Some(err_outcome(err.message, err.span, std::mem::take(steps)));
                }
                Ok(None) => {}
            }
        }
        cur.copy_from_slice(succ);
        None
    }
}

fn run(program: &Program, options: &Options, started: Instant, backend: Backend) -> Report {
    let all_props: Vec<String> = program.model.properties.iter().map(|p| p.name.clone()).collect();
    match program.probability_model() {
        Ok(false) => {}
        Ok(true) => {
            let outcome = err_outcome(
                "simulation does not support random models; run `spock check` instead".into(),
                Some(program.model.span),
                Vec::new(),
            );
            return finish_report(options, started, 0, all_props, Vec::new(), outcome);
        }
        Err(message) => {
            let outcome = err_outcome(message, Some(program.model.span), Vec::new());
            return finish_report(options, started, 0, all_props, Vec::new(), outcome);
        }
    }
    let lowered = match properties::lower(program) {
        Ok(lowered) => lowered,
        Err(err) => {
            let outcome = err_outcome(err.message, err.span, Vec::new());
            return finish_report(options, started, 0, all_props, Vec::new(), outcome);
        }
    };
    let mut unchecked = lowered.unchecked;
    for (name, _) in &lowered.branch.formulas {
        if !unchecked.iter().any(|existing| existing == name) {
            unchecked.push((*name).to_owned());
        }
    }
    let (program, initial) = (lowered.program.into_owned(), lowered.initial);
    let store = match Store::try_new(FIRST_LOG2, 1) {
        Ok(store) => store,
        Err(no) => {
            let outcome = err_outcome(no.to_string(), None, Vec::new());
            return finish_report(options, started, 0, unchecked, Vec::new(), outcome);
        }
    };
    let mut heap = Heap::new(store.writer(0));
    let compiled = match compile(&program, &initial, &[], &mut heap, backend) {
        Ok(compiled) => compiled,
        Err(err) => {
            let outcome = err_outcome(err.message, err.span, Vec::new());
            return finish_report(options, started, 0, unchecked, Vec::new(), outcome);
        }
    };
    let weights = match resolve_weights(&program, &compiled, &options.weights) {
        Ok(weights) => weights,
        Err(message) => {
            let outcome = err_outcome(message, Some(program.model.span), Vec::new());
            return finish_report(options, started, 0, unchecked, Vec::new(), outcome);
        }
    };
    let mut vm = Vm::new(&compiled.code, compiled.vars);
    let mut checks = Vm::new(&compiled.code, compiled.vars);
    let mut sim =
        Simulator { program: &program, compiled: &compiled, store: &store, weights, generated: 0 };

    if let Some(outcome) = sim.check_assumptions(&mut checks, &mut heap) {
        return finish_report(options, started, 0, unchecked, Vec::new(), outcome);
    }
    let init_states = match sim.collect_initial(&mut vm, &mut checks, &mut heap) {
        Ok(states) => states,
        Err(outcome) => {
            return finish_report(options, started, sim.generated, unchecked, Vec::new(), outcome);
        }
    };
    if options.traces == 0 {
        return finish_report(options, started, sim.generated, unchecked, Vec::new(), Outcome::Ok);
    }
    if init_states.is_empty() {
        let outcome = err_outcome(
            "the model has no initial states".into(),
            Some(program.model.span),
            Vec::new(),
        );
        return finish_report(options, started, sim.generated, unchecked, Vec::new(), outcome);
    }

    let mut rng = Rng::new(options.seed);
    let mut traces = Vec::with_capacity(options.traces);
    let mut cur = vec![Word::FALSE; compiled.vars];
    let mut scratch = Scratch::default();
    let layout = &compiled.code.layout;

    for index in 0..options.traces {
        let pick = rng.next_below(init_states.len() as u64) as usize;
        cur.copy_from_slice(&init_states[pick]);
        let mut steps = Vec::with_capacity(options.depth + 1);
        steps.push(State {
            action: None,
            args: Vec::new(),
            fields: decode_fields(&program, layout, &store, &cur),
        });

        for _ in 0..options.depth {
            grow(&store);
            let raw_count =
                match sim.collect_candidates(&mut vm, &mut checks, &mut heap, &cur, &mut scratch) {
                    Ok(n) => n,
                    Err(err) => {
                        let message =
                            format!("computing the successors of a state: {}", err.message);
                        let outcome = err_outcome(message, err.span, steps);
                        return finish_report(
                            options,
                            started,
                            sim.generated,
                            unchecked,
                            traces,
                            outcome,
                        );
                    }
                };
            if raw_count == 0 {
                if let Some(outcome) = sim.check_deadlock(&mut checks, &mut heap, &cur, &mut steps)
                {
                    return finish_report(
                        options,
                        started,
                        sim.generated,
                        unchecked,
                        traces,
                        outcome,
                    );
                }
                break;
            }
            if scratch.cands.is_empty() {
                break;
            }
            let chosen_idx = sim.choose_index(&mut rng, &scratch.cands);
            if let Some(outcome) = sim.apply_chosen(
                &mut checks,
                &mut heap,
                &mut cur,
                &scratch.cands[chosen_idx],
                &scratch,
                &mut steps,
            ) {
                return finish_report(options, started, sim.generated, unchecked, traces, outcome);
            }
        }
        traces.push(SimulatedTrace { index, steps });
    }

    finish_report(options, started, sim.generated, unchecked, traces, Outcome::Ok)
}
