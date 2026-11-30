//! Zero-allocation, fuel-metered Pandora DSP virtual machine with real-time
//! safety guardrails and lock-free atomic telemetry.

use std::f64::consts::PI;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::compiler::{Builtin, CompiledFn, CompiledProgram, GlobalVar, Op};

const MAX_STACK: usize = 256;
const MAX_FRAMES: usize = 32;
const MAX_LOCALS: usize = 512;

/// Instruction budget per sample (amortized over the block, with a floor).
pub const MAX_OPS_PER_SAMPLE: u64 = 2_000;
const MIN_BLOCK_FUEL: u64 = 32_768;
const INIT_FUEL: u64 = 4_000_000;

/// Parameter smoothing time constant (~5 ms) to prevent zipper noise.
const PARAM_SMOOTH_MS: f64 = 5.0;

/// Denormal flush-to-zero threshold.
const FTZ: f64 = 1e-15;

/// Output level where soft-clipping engages (+6 dBFS); hard asymptote is ±4.0 (+12 dBFS).
const SOFT_CLIP_KNEE: f64 = 2.0;

/// Consecutive runaway/non-finite samples before auto-bypassing wet output (~50 ms at 48 kHz).
const UNSTABLE_TRIP_SAMPLES: u32 = 2_400;

/// Runtime fault codes reported in telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeFault {
    None,
    FuelExceeded,
    StackOverflow,
    UnstableOutput,
}

impl RuntimeFault {
    fn as_u32(self) -> u32 {
        match self {
            Self::None => 0,
            Self::FuelExceeded => 1,
            Self::StackOverflow => 2,
            Self::UnstableOutput => 3,
        }
    }

    fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::FuelExceeded,
            2 => Self::StackOverflow,
            3 => Self::UnstableOutput,
            _ => Self::None,
        }
    }
}

/// Lock-free atomic telemetry shared between the audio thread and control/UI/agent queries.
#[derive(Debug, Default)]
pub struct PandoraTelemetry {
    pub blocks_processed: AtomicU64,
    pub last_block_us: AtomicU64,
    pub peak_block_us: AtomicU64,
    pub avg_block_us_x10: AtomicU64,
    pub cpu_load_pct_x100: AtomicU64,
    pub avg_ops_per_sample: AtomicU64,
    pub peak_output_bits: AtomicU32,
    pub clipped_samples: AtomicU64,
    pub non_finite_samples: AtomicU64,
    pub fuel_exceeded_count: AtomicU64,
    pub fault_code: AtomicU32,
    pub program_hash: AtomicU64,
}

/// Serializable snapshot of [`PandoraTelemetry`] for agents, MCP, and Mixer UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub blocks_processed: u64,
    pub avg_block_us: f64,
    pub peak_block_us: u64,
    pub cpu_load_pct: f64,
    pub avg_ops_per_sample: u64,
    pub peak_output_db: f64,
    pub clipped_samples: u64,
    pub non_finite_samples: u64,
    pub fuel_exceeded_count: u64,
    pub fault: RuntimeFault,
    pub program_hash: u64,
}

impl PandoraTelemetry {
    pub fn snapshot(&self) -> TelemetrySnapshot {
        let peak_lin = f32::from_bits(self.peak_output_bits.load(Ordering::Relaxed)) as f64;
        let peak_output_db = if peak_lin > 1e-6 {
            20.0 * peak_lin.log10()
        } else {
            -120.0
        };
        TelemetrySnapshot {
            blocks_processed: self.blocks_processed.load(Ordering::Relaxed),
            avg_block_us: self.avg_block_us_x10.load(Ordering::Relaxed) as f64 / 10.0,
            peak_block_us: self.peak_block_us.load(Ordering::Relaxed),
            cpu_load_pct: self.cpu_load_pct_x100.load(Ordering::Relaxed) as f64 / 100.0,
            avg_ops_per_sample: self.avg_ops_per_sample.load(Ordering::Relaxed),
            peak_output_db: (peak_output_db * 100.0).round() / 100.0,
            clipped_samples: self.clipped_samples.load(Ordering::Relaxed),
            non_finite_samples: self.non_finite_samples.load(Ordering::Relaxed),
            fuel_exceeded_count: self.fuel_exceeded_count.load(Ordering::Relaxed),
            fault: RuntimeFault::from_u32(self.fault_code.load(Ordering::Relaxed)),
            program_hash: self.program_hash.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct CallFrame {
    return_ip: usize,
    local_base: usize,
}

/// One live Pandora DSP instance with persistent state and pre-allocated execution buffers.
///
/// Constructed OFF the audio thread; `process_block` performs zero heap allocations.
#[derive(Debug)]
pub struct PandoraVm {
    program: Arc<CompiledProgram>,
    sample_rate: f64,
    param_smooth_alpha: f64,
    scalars: Vec<f64>,
    arrays: Vec<Vec<f64>>,
    param_current: Vec<f64>,
    param_target: Vec<f64>,
    params_seeded: bool,

    // Pre-allocated execution stacks (never grow on the audio thread)
    stack: Vec<f64>,
    frames: Vec<CallFrame>,
    locals: Vec<f64>,

    // Runtime state
    sample_index: u64,
    rng_state: u64,
    out_l: f64,
    out_r: f64,
    /// Transport state for the `playing` global: 1.0 playing, 0.0 stopped.
    playing: f64,
    unstable_streak: u32,
    tripped: bool,
}

impl PandoraVm {
    /// Allocate and initialize a new VM for `program` at `sample_rate`.
    /// Runs `fn init()` if declared. Call OFF the audio thread.
    pub fn new(program: Arc<CompiledProgram>, sample_rate: u32) -> Self {
        let sr = f64::from(sample_rate.max(1));
        let alpha = 1.0 - (-1.0 / (PARAM_SMOOTH_MS * 0.001 * sr)).exp();
        let scalars = program.scalar_inits.clone();
        let arrays = program
            .array_sizes
            .iter()
            .map(|&n| vec![0.0_f64; n])
            .collect();
        let defaults: Vec<f64> = program.params.iter().map(|p| p.default).collect();

        let mut vm = Self {
            program: Arc::clone(&program),
            sample_rate: sr,
            param_smooth_alpha: alpha.clamp(1e-5, 1.0),
            scalars,
            arrays,
            param_current: defaults.clone(),
            param_target: defaults,
            params_seeded: false,
            stack: Vec::with_capacity(MAX_STACK),
            frames: Vec::with_capacity(MAX_FRAMES),
            locals: vec![0.0; MAX_LOCALS],
            sample_index: 0,
            rng_state: 0x9e37_79b9_7f4a_7c15 ^ program.hash.max(1),
            out_l: 0.0,
            out_r: 0.0,
            playing: 1.0,
            unstable_streak: 0,
            tripped: false,
        };

        if let Some(init_fn) = program.init_fn {
            let mut fuel = INIT_FUEL;
            let _ = vm.exec_fn(&init_fn, &[], 120.0, 0, &mut fuel);
        }
        vm
    }

    /// Set the `playing` global (transport running or stopped). Audio-thread safe.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = if playing { 1.0 } else { 0.0 };
    }

    pub fn program_hash(&self) -> u64 {
        self.program.hash
    }

    pub fn program(&self) -> &Arc<CompiledProgram> {
        &self.program
    }

    /// Process an interleaved stereo buffer `[L0, R0, L1, R1, ...]` in place.
    /// Zero allocations, zero locks, bounded execution time.
    pub fn process_block(
        &mut self,
        buf: &mut [f32],
        param_values: &[f64],
        tempo_bpm: f64,
        bypass: bool,
        telemetry: Option<&PandoraTelemetry>,
    ) {
        if bypass || buf.len() < 2 {
            return;
        }
        let frames = buf.len() / 2;
        let t0 = telemetry.map(|_| Instant::now());

        // Update param targets (clamped to declared ranges); an empty slice keeps existing targets.
        if !param_values.is_empty() {
            for (i, decl) in self.program.params.iter().enumerate() {
                let v = param_values
                    .get(i)
                    .copied()
                    .filter(|x| x.is_finite())
                    .unwrap_or(decl.default)
                    .clamp(decl.min, decl.max);
                self.param_target[i] = v;
                if !self.params_seeded {
                    self.param_current[i] = v;
                }
            }
        }
        self.params_seeded = true;

        let tempo = if tempo_bpm.is_finite() {
            tempo_bpm.clamp(20.0, 400.0)
        } else {
            120.0
        };

        let budget = (frames as u64)
            .saturating_mul(MAX_OPS_PER_SAMPLE)
            .max(MIN_BLOCK_FUEL);
        let mut fuel = budget;
        let mut block_fault = if self.tripped {
            RuntimeFault::UnstableOutput
        } else {
            RuntimeFault::None
        };
        let mut peak_lin: f32 = 0.0;
        let mut block_clipped: u64 = 0;
        let mut block_non_finite: u64 = 0;
        let mut fuel_hit = false;

        let process_fn = self.program.process_fn;
        let alpha = self.param_smooth_alpha;

        for f in 0..frames {
            // Smooth parameters per sample
            for i in 0..self.param_current.len() {
                self.param_current[i] += alpha * (self.param_target[i] - self.param_current[i]);
            }

            let in_l = buf[f * 2] as f64;
            let in_r = buf[f * 2 + 1] as f64;

            if self.tripped || fuel_hit {
                // Fail-safe dry passthrough
                self.sample_index = self.sample_index.wrapping_add(1);
                continue;
            }

            self.out_l = in_l;
            self.out_r = in_r;

            match self.exec_fn(&process_fn, &[in_l, in_r], tempo, frames, &mut fuel) {
                Ok(()) => {}
                Err(fault) => {
                    block_fault = fault;
                    if fault == RuntimeFault::FuelExceeded {
                        fuel_hit = true;
                    }
                    // Restore dry for this sample
                    self.sample_index = self.sample_index.wrapping_add(1);
                    continue;
                }
            }

            let (sl, clip_l, nf_l, unst_l) = sanitize_sample(self.out_l);
            let (sr, clip_r, nf_r, unst_r) = sanitize_sample(self.out_r);
            if clip_l {
                block_clipped += 1;
            }
            if clip_r {
                block_clipped += 1;
            }
            if nf_l {
                block_non_finite += 1;
            }
            if nf_r {
                block_non_finite += 1;
            }
            if unst_l || unst_r {
                self.unstable_streak = self.unstable_streak.saturating_add(1);
                if self.unstable_streak >= UNSTABLE_TRIP_SAMPLES {
                    self.tripped = true;
                    block_fault = RuntimeFault::UnstableOutput;
                }
            } else {
                self.unstable_streak = 0;
            }

            let fl = sl as f32;
            let fr = sr as f32;
            buf[f * 2] = fl;
            buf[f * 2 + 1] = fr;
            peak_lin = peak_lin.max(fl.abs()).max(fr.abs());
            self.sample_index = self.sample_index.wrapping_add(1);
        }

        if let (Some(tel), Some(start)) = (telemetry, t0) {
            let elapsed_us = start.elapsed().as_micros() as u64;
            let blocks = tel.blocks_processed.fetch_add(1, Ordering::Relaxed) + 1;
            tel.last_block_us.store(elapsed_us, Ordering::Relaxed);
            let prev_peak = tel.peak_block_us.load(Ordering::Relaxed);
            if elapsed_us > prev_peak {
                tel.peak_block_us.store(elapsed_us, Ordering::Relaxed);
            }
            let prev_avg = tel.avg_block_us_x10.load(Ordering::Relaxed);
            let new_avg = if blocks == 1 {
                elapsed_us * 10
            } else {
                (prev_avg * 7 + elapsed_us * 10) / 8
            };
            tel.avg_block_us_x10.store(new_avg, Ordering::Relaxed);

            let block_dur_us = (frames as f64 / self.sample_rate) * 1_000_000.0;
            let cpu_pct = if block_dur_us > 0.0 {
                ((new_avg as f64 / 10.0) / block_dur_us * 100.0).min(999.99)
            } else {
                0.0
            };
            tel.cpu_load_pct_x100
                .store((cpu_pct * 100.0) as u64, Ordering::Relaxed);

            let ops_used = budget.saturating_sub(fuel);
            tel.avg_ops_per_sample
                .store(ops_used / (frames as u64).max(1), Ordering::Relaxed);
            tel.peak_output_bits
                .store(peak_lin.to_bits(), Ordering::Relaxed);
            if block_clipped > 0 {
                tel.clipped_samples
                    .fetch_add(block_clipped, Ordering::Relaxed);
            }
            if block_non_finite > 0 {
                tel.non_finite_samples
                    .fetch_add(block_non_finite, Ordering::Relaxed);
            }
            if fuel_hit {
                tel.fuel_exceeded_count.fetch_add(1, Ordering::Relaxed);
            }
            if block_fault != RuntimeFault::None {
                tel.fault_code
                    .store(block_fault.as_u32(), Ordering::Relaxed);
            }
            tel.program_hash.store(self.program.hash, Ordering::Relaxed);
        }
    }

    #[inline]
    fn next_noise(&mut self) -> f64 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        let r = x.wrapping_mul(0x2545_f491_4f6c_dd1d);
        // Map top 53 bits to [-1.0, 1.0]
        let u = ((r >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
        u * 2.0 - 1.0
    }

    fn exec_fn(
        &mut self,
        entry: &CompiledFn,
        args: &[f64],
        tempo_bpm: f64,
        block_size: usize,
        fuel: &mut u64,
    ) -> Result<(), RuntimeFault> {
        self.stack.clear();
        self.frames.clear();
        let locals_needed = entry.locals as usize;
        if locals_needed > MAX_LOCALS {
            return Err(RuntimeFault::StackOverflow);
        }
        for i in 0..locals_needed {
            self.locals[i] = args.get(i).copied().unwrap_or(0.0);
        }
        self.frames.push(CallFrame {
            return_ip: usize::MAX,
            local_base: 0,
        });

        let ops_len = self.program.ops.len();
        let mut ip = entry.addr as usize;
        let mut local_base = 0usize;

        while ip < ops_len {
            if *fuel == 0 {
                return Err(RuntimeFault::FuelExceeded);
            }
            *fuel -= 1;

            let op = self.program.ops[ip];
            ip += 1;

            match op {
                Op::PushConst(v) => {
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(v);
                }
                Op::Pop => {
                    self.stack.pop();
                }
                Op::Dup => {
                    if let Some(&v) = self.stack.last() {
                        if self.stack.len() >= MAX_STACK {
                            return Err(RuntimeFault::StackOverflow);
                        }
                        self.stack.push(v);
                    }
                }
                Op::LoadLocal(slot) => {
                    let v = self
                        .locals
                        .get(local_base + slot as usize)
                        .copied()
                        .unwrap_or(0.0);
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(v);
                }
                Op::StoreLocal(slot) => {
                    let v = self.stack.pop().unwrap_or(0.0);
                    if let Some(cell) = self.locals.get_mut(local_base + slot as usize) {
                        *cell = v;
                    }
                }
                Op::LoadParam(idx) => {
                    let v = self.param_current.get(idx as usize).copied().unwrap_or(0.0);
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(v);
                }
                Op::LoadScalar(idx) => {
                    let v = self.scalars.get(idx as usize).copied().unwrap_or(0.0);
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(v);
                }
                Op::StoreScalar(idx) => {
                    let v = self.stack.pop().unwrap_or(0.0);
                    if let Some(cell) = self.scalars.get_mut(idx as usize) {
                        *cell = if v.is_finite() {
                            if v.abs() < FTZ {
                                0.0
                            } else {
                                v
                            }
                        } else {
                            0.0
                        };
                    }
                }
                Op::LoadGlobal(g) => {
                    let v = match g {
                        GlobalVar::SampleRate => self.sample_rate,
                        GlobalVar::TempoBpm => tempo_bpm,
                        GlobalVar::BlockSize => block_size as f64,
                        GlobalVar::SampleIndex => self.sample_index as f64,
                        GlobalVar::TimeSec => self.sample_index as f64 / self.sample_rate,
                        GlobalVar::OutL => self.out_l,
                        GlobalVar::OutR => self.out_r,
                        GlobalVar::Playing => self.playing,
                    };
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(v);
                }
                Op::StoreOutL => {
                    self.out_l = self.stack.pop().unwrap_or(0.0);
                }
                Op::StoreOutR => {
                    self.out_r = self.stack.pop().unwrap_or(0.0);
                }
                Op::LoadArray(arr_idx) => {
                    let idx_f = self.stack.pop().unwrap_or(0.0);
                    let v = if let Some(arr) = self.arrays.get(arr_idx as usize) {
                        if arr.is_empty() || !idx_f.is_finite() {
                            0.0
                        } else {
                            let idx = (idx_f.floor() as i64).rem_euclid(arr.len() as i64) as usize;
                            arr[idx]
                        }
                    } else {
                        0.0
                    };
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(v);
                }
                Op::StoreArray(arr_idx) => {
                    let val = self.stack.pop().unwrap_or(0.0);
                    let idx_f = self.stack.pop().unwrap_or(0.0);
                    if let Some(arr) = self.arrays.get_mut(arr_idx as usize) {
                        if !arr.is_empty() && idx_f.is_finite() {
                            let idx = (idx_f.floor() as i64).rem_euclid(arr.len() as i64) as usize;
                            arr[idx] = if val.is_finite() {
                                if val.abs() < FTZ {
                                    0.0
                                } else {
                                    val
                                }
                            } else {
                                0.0
                            };
                        }
                    }
                }
                Op::ArrayLen(arr_idx) => {
                    let n = self.arrays.get(arr_idx as usize).map_or(0, Vec::len) as f64;
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(n);
                }
                Op::BufReadLerp(arr_idx) => {
                    let pos = self.stack.pop().unwrap_or(0.0);
                    let v = self
                        .arrays
                        .get(arr_idx as usize)
                        .map_or(0.0, |arr| read_lerp(arr, pos));
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(v);
                }
                Op::DelayRead(arr_idx) => {
                    let write_pos = self.stack.pop().unwrap_or(0.0);
                    let delay = self.stack.pop().unwrap_or(0.0).max(0.0);
                    let v = self
                        .arrays
                        .get(arr_idx as usize)
                        .map_or(0.0, |arr| read_lerp(arr, write_pos - delay));
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(v);
                }
                Op::Fft(re_idx, im_idx) | Op::Ifft(re_idx, im_idx) => {
                    let inverse = matches!(op, Op::Ifft(_, _));
                    let size_f = self.stack.pop().unwrap_or(0.0);
                    let size = if size_f.is_finite() && (16.0..=2048.0).contains(&size_f) {
                        size_f as usize
                    } else {
                        0
                    };
                    if size.is_power_of_two() {
                        // Charge proportional fuel for FFT work (N log2 N)
                        let cost = (size as u64) * (size.trailing_zeros() as u64);
                        if *fuel < cost {
                            *fuel = 0;
                            return Err(RuntimeFault::FuelExceeded);
                        }
                        *fuel -= cost;
                        let r = re_idx as usize;
                        let im = im_idx as usize;
                        if r != im && r < self.arrays.len() && im < self.arrays.len() {
                            if r < im {
                                let (left, right) = self.arrays.split_at_mut(im);
                                if left[r].len() >= size && right[0].len() >= size {
                                    radix2_fft(
                                        &mut left[r][..size],
                                        &mut right[0][..size],
                                        inverse,
                                    );
                                }
                            } else {
                                let (left, right) = self.arrays.split_at_mut(r);
                                if right[0].len() >= size && left[im].len() >= size {
                                    radix2_fft(
                                        &mut right[0][..size],
                                        &mut left[im][..size],
                                        inverse,
                                    );
                                }
                            }
                        }
                    }
                }
                Op::Add => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(a + b);
                }
                Op::Sub => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(a - b);
                }
                Op::Mul => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(a * b);
                }
                Op::Div => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(if b == 0.0 { 0.0 } else { a / b });
                }
                Op::Rem => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(if b == 0.0 { 0.0 } else { a % b });
                }
                Op::Neg => {
                    if let Some(v) = self.stack.last_mut() {
                        *v = -*v;
                    }
                }
                Op::Not => {
                    if let Some(v) = self.stack.last_mut() {
                        *v = if *v == 0.0 { 1.0 } else { 0.0 };
                    }
                }
                Op::Eq => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack
                        .push(if (a - b).abs() < 1e-12 { 1.0 } else { 0.0 });
                }
                Op::Ne => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack
                        .push(if (a - b).abs() >= 1e-12 { 1.0 } else { 0.0 });
                }
                Op::Lt => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(if a < b { 1.0 } else { 0.0 });
                }
                Op::Le => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(if a <= b { 1.0 } else { 0.0 });
                }
                Op::Gt => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(if a > b { 1.0 } else { 0.0 });
                }
                Op::Ge => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack.push(if a >= b { 1.0 } else { 0.0 });
                }
                Op::And => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack
                        .push(if a != 0.0 && b != 0.0 { 1.0 } else { 0.0 });
                }
                Op::Or => {
                    let b = self.stack.pop().unwrap_or(0.0);
                    let a = self.stack.pop().unwrap_or(0.0);
                    self.stack
                        .push(if a != 0.0 || b != 0.0 { 1.0 } else { 0.0 });
                }
                Op::CallBuiltin(b) => {
                    let res = self.eval_builtin(b);
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(res);
                }
                Op::CallFn {
                    addr,
                    arity,
                    locals,
                } => {
                    if self.frames.len() >= MAX_FRAMES {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    let new_base = local_base + locals_needed_for_frame(self.frames.len());
                    if new_base + locals as usize > MAX_LOCALS {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    let arity_u = arity as usize;
                    for i in (0..arity_u).rev() {
                        self.locals[new_base + i] = self.stack.pop().unwrap_or(0.0);
                    }
                    for i in arity_u..locals as usize {
                        self.locals[new_base + i] = 0.0;
                    }
                    self.frames.push(CallFrame {
                        return_ip: ip,
                        local_base,
                    });
                    local_base = new_base;
                    ip = addr as usize;
                }
                Op::Return => {
                    let ret = self.stack.pop().unwrap_or(0.0);
                    let frame = self.frames.pop().unwrap();
                    if frame.return_ip == usize::MAX {
                        return Ok(());
                    }
                    local_base = frame.local_base;
                    ip = frame.return_ip;
                    if self.stack.len() >= MAX_STACK {
                        return Err(RuntimeFault::StackOverflow);
                    }
                    self.stack.push(ret);
                }
                Op::Jump(target) => {
                    ip = target as usize;
                }
                Op::JumpIfFalse(target) => {
                    let c = self.stack.pop().unwrap_or(0.0);
                    if c == 0.0 {
                        ip = target as usize;
                    }
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn eval_builtin(&mut self, b: Builtin) -> f64 {
        match b {
            Builtin::Noise => self.next_noise(),
            Builtin::Sin => self.stack.pop().unwrap_or(0.0).sin(),
            Builtin::Cos => self.stack.pop().unwrap_or(0.0).cos(),
            Builtin::Tan => self.stack.pop().unwrap_or(0.0).tan(),
            Builtin::Asin => self.stack.pop().unwrap_or(0.0).clamp(-1.0, 1.0).asin(),
            Builtin::Acos => self.stack.pop().unwrap_or(0.0).clamp(-1.0, 1.0).acos(),
            Builtin::Atan => self.stack.pop().unwrap_or(0.0).atan(),
            Builtin::Sinh => self.stack.pop().unwrap_or(0.0).clamp(-20.0, 20.0).sinh(),
            Builtin::Cosh => self.stack.pop().unwrap_or(0.0).clamp(-20.0, 20.0).cosh(),
            Builtin::Tanh => self.stack.pop().unwrap_or(0.0).tanh(),
            Builtin::Exp => self.stack.pop().unwrap_or(0.0).clamp(-50.0, 50.0).exp(),
            Builtin::Log => self.stack.pop().unwrap_or(0.0).max(1e-12).ln(),
            Builtin::Log2 => self.stack.pop().unwrap_or(0.0).max(1e-12).log2(),
            Builtin::Log10 => self.stack.pop().unwrap_or(0.0).max(1e-12).log10(),
            Builtin::Sqrt => self.stack.pop().unwrap_or(0.0).max(0.0).sqrt(),
            Builtin::Abs => self.stack.pop().unwrap_or(0.0).abs(),
            Builtin::Floor => self.stack.pop().unwrap_or(0.0).floor(),
            Builtin::Ceil => self.stack.pop().unwrap_or(0.0).ceil(),
            Builtin::Round => self.stack.pop().unwrap_or(0.0).round(),
            Builtin::Fract => {
                let x = self.stack.pop().unwrap_or(0.0);
                x - x.floor()
            }
            Builtin::Sign => {
                let x = self.stack.pop().unwrap_or(0.0);
                if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    0.0
                }
            }
            Builtin::Db2Lin => {
                let db = self.stack.pop().unwrap_or(0.0).clamp(-120.0, 60.0);
                10.0_f64.powf(db / 20.0)
            }
            Builtin::Lin2Db => {
                let x = self.stack.pop().unwrap_or(0.0).abs().max(1e-6);
                20.0 * x.log10()
            }
            Builtin::Mtof => {
                let m = self.stack.pop().unwrap_or(69.0).clamp(-24.0, 150.0);
                440.0 * 2.0_f64.powf((m - 69.0) / 12.0)
            }
            Builtin::Ftom => {
                let f = self.stack.pop().unwrap_or(440.0).max(1.0);
                69.0 + 12.0 * (f / 440.0).log2()
            }
            Builtin::Min => {
                let b = self.stack.pop().unwrap_or(0.0);
                let a = self.stack.pop().unwrap_or(0.0);
                a.min(b)
            }
            Builtin::Max => {
                let b = self.stack.pop().unwrap_or(0.0);
                let a = self.stack.pop().unwrap_or(0.0);
                a.max(b)
            }
            Builtin::Pow => {
                let b = self.stack.pop().unwrap_or(0.0);
                let a = self.stack.pop().unwrap_or(0.0);
                a.powf(b)
            }
            Builtin::Atan2 => {
                let x = self.stack.pop().unwrap_or(0.0);
                let y = self.stack.pop().unwrap_or(0.0);
                y.atan2(x)
            }
            Builtin::Hypot => {
                let b = self.stack.pop().unwrap_or(0.0);
                let a = self.stack.pop().unwrap_or(0.0);
                a.hypot(b)
            }
            Builtin::Mod => {
                let b = self.stack.pop().unwrap_or(0.0);
                let a = self.stack.pop().unwrap_or(0.0);
                if b == 0.0 {
                    0.0
                } else {
                    a.rem_euclid(b)
                }
            }
            Builtin::Clamp => {
                let hi = self.stack.pop().unwrap_or(1.0);
                let lo = self.stack.pop().unwrap_or(0.0);
                let x = self.stack.pop().unwrap_or(0.0);
                if lo <= hi {
                    x.clamp(lo, hi)
                } else {
                    x.clamp(hi, lo)
                }
            }
            Builtin::Lerp => {
                let t = self.stack.pop().unwrap_or(0.0);
                let b = self.stack.pop().unwrap_or(0.0);
                let a = self.stack.pop().unwrap_or(0.0);
                a + (b - a) * t
            }
            Builtin::Smoothstep => {
                let x = self.stack.pop().unwrap_or(0.0);
                let e1 = self.stack.pop().unwrap_or(1.0);
                let e0 = self.stack.pop().unwrap_or(0.0);
                let t = if (e1 - e0).abs() < 1e-12 {
                    0.0
                } else {
                    ((x - e0) / (e1 - e0)).clamp(0.0, 1.0)
                };
                t * t * (3.0 - 2.0 * t)
            }
        }
    }
}

#[inline]
fn locals_needed_for_frame(depth: usize) -> usize {
    // Fixed stride of 32 locals per nested helper call (process_fn gets 0..64+).
    if depth == 1 {
        64
    } else {
        16
    }
}

#[inline]
fn read_lerp(arr: &[f64], pos: f64) -> f64 {
    let len = arr.len();
    if len == 0 || !pos.is_finite() {
        return 0.0;
    }
    let len_f = len as f64;
    let wrapped = pos.rem_euclid(len_f);
    let i0 = (wrapped.floor() as usize) % len;
    let i1 = (i0 + 1) % len;
    let frac = wrapped - wrapped.floor();
    arr[i0] + (arr[i1] - arr[i0]) * frac
}

/// Sanitize one output sample: guard NaN/Inf, soft-clip excessive levels, flush denormals.
/// Returns `(safe_value, was_clipped, was_non_finite, is_unstable)`.
#[inline]
fn sanitize_sample(x: f64) -> (f64, bool, bool, bool) {
    if !x.is_finite() {
        return (0.0, false, true, true);
    }
    let ax = x.abs();
    if ax < FTZ {
        return (0.0, false, false, false);
    }
    if ax > SOFT_CLIP_KNEE {
        let sign = x.signum();
        let over = ax - SOFT_CLIP_KNEE;
        let clipped = sign * (SOFT_CLIP_KNEE + SOFT_CLIP_KNEE * (over / SOFT_CLIP_KNEE).tanh());
        let unstable = ax > 16.0;
        return (clipped, true, false, unstable);
    }
    (x, false, false, false)
}

/// Zero-allocation in-place radix-2 Cooley-Tukey FFT / IFFT.
/// `re.len() == im.len() == n` where `n` is a power of two.
pub fn radix2_fft(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    if n <= 1 || !n.is_power_of_two() || im.len() != n {
        return;
    }
    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Cooley-Tukey butterflies
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let angle = sign * 2.0 * PI / (len as f64);
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();
        let mut i = 0usize;
        while i < n {
            let mut w_re = 1.0_f64;
            let mut w_im = 0.0_f64;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
                let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                let next_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
                w_im = next_im;
            }
            i += len;
        }
        len <<= 1;
    }

    if inverse {
        let inv_n = 1.0 / (n as f64);
        for k in 0..n {
            re[k] *= inv_n;
            im[k] *= inv_n;
        }
    }
}
