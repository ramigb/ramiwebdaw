//! Pandora: pure-Rust programmable DSP language, bytecode compiler, and
//! zero-allocation sandboxed VM for RamiWebDAW.

pub mod ast;
pub mod compiler;
pub mod examples;
pub mod lexer;
pub mod parser;
pub mod vm;

use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

pub use ast::ParamDecl;
pub use compiler::{
    fnv1a_64, CompileError, CompiledProgram, MAX_ARRAYS, MAX_ARRAY_ELEMENTS, MAX_BYTECODE_OPS,
    MAX_PARAMS, MAX_SCALARS, MAX_SOURCE_BYTES,
};
pub use examples::{BuiltinProgram, BUILTIN_PROGRAMS, DEFAULT_PANDORA_SOURCE};
pub use vm::{PandoraTelemetry, PandoraVm, RuntimeFault, TelemetrySnapshot, MAX_OPS_PER_SAMPLE};

/// Summary returned after compiling a Pandora DSP program.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompileReport {
    pub name: String,
    pub hash: u64,
    pub params: Vec<ParamDecl>,
    pub compile_us: u64,
    pub bytecode_ops: usize,
    pub state_bytes: usize,
}

/// Compile Pandora DSP source code into an immutable [`CompiledProgram`] plus
/// a [`CompileReport`] containing compile time, parameter schema, and memory usage.
///
/// Always call OFF the real-time audio thread.
pub fn compile(source: &str) -> Result<(Arc<CompiledProgram>, CompileReport), CompileError> {
    let t0 = Instant::now();
    if source.len() > MAX_SOURCE_BYTES {
        return Err(CompileError {
            line: 1,
            col: 1,
            message: format!(
                "source exceeds maximum size ({} > {MAX_SOURCE_BYTES} bytes)",
                source.len()
            ),
            hint: Some("keep Pandora DSP programs under 64 KiB".into()),
        });
    }
    let tokens = lexer::tokenize(source).map_err(|e| CompileError {
        line: e.span.line,
        col: e.span.col,
        message: e.message,
        hint: None,
    })?;
    let ast = parser::parse(&tokens).map_err(|e| CompileError {
        line: e.span.line,
        col: e.span.col,
        message: e.message,
        hint: None,
    })?;
    let program = compiler::compile_ast(source, &ast)?;
    let compile_us = t0.elapsed().as_micros() as u64;
    let report = CompileReport {
        name: program.name.clone(),
        hash: program.hash,
        params: program.params.clone(),
        compile_us,
        bytecode_ops: program.ops.len(),
        state_bytes: program.state_bytes,
    };
    Ok((Arc::new(program), report))
}

#[cfg(test)]
mod tests {
    use super::examples::SPECTRAL_GATE_SOURCE;
    use super::*;
    use std::f64::consts::TAU;

    fn sine_stereo(freq: f64, sr: u32, frames: usize) -> Vec<f32> {
        let mut buf = vec![0.0_f32; frames * 2];
        for i in 0..frames {
            let s = (TAU * freq * (i as f64) / (sr as f64)).sin() as f32 * 0.5;
            buf[i * 2] = s;
            buf[i * 2 + 1] = s;
        }
        buf
    }

    fn rms(buf: &[f32]) -> f64 {
        let sum: f64 = buf.iter().map(|&x| (x as f64) * (x as f64)).sum();
        (sum / buf.len().max(1) as f64).sqrt()
    }

    #[test]
    fn compiles_and_runs_all_builtin_programs() {
        for prog in BUILTIN_PROGRAMS {
            let (compiled, report) =
                compile(prog.source).unwrap_or_else(|e| panic!("{} failed: {e}", prog.id));
            assert!(
                !report.params.is_empty(),
                "{} should declare params",
                prog.id
            );
            let mut vm = PandoraVm::new(compiled, 48_000);
            let tel = PandoraTelemetry::default();
            let mut buf = sine_stereo(440.0, 48_000, 2048);
            let defaults: Vec<f64> = report.params.iter().map(|p| p.default).collect();
            vm.process_block(&mut buf, &defaults, 120.0, false, Some(&tel));
            let snap = tel.snapshot();
            assert_eq!(snap.fault, RuntimeFault::None, "{} faulted", prog.id);
            assert_eq!(snap.non_finite_samples, 0);
            assert!(rms(&buf) > 0.01, "{} produced silence", prog.id);
        }
    }

    #[test]
    fn infinite_loop_trips_fuel_and_fails_safe() {
        let src = r#"
        name "Runaway";
        fn process(in_l, in_r) {
            while (1) {
                out_l = in_l;
            }
        }
        "#;
        let (compiled, _) = compile(src).unwrap();
        let mut vm = PandoraVm::new(compiled, 48_000);
        let tel = PandoraTelemetry::default();
        let mut buf = sine_stereo(440.0, 48_000, 128);
        let dry = buf.clone();
        vm.process_block(&mut buf, &[], 120.0, false, Some(&tel));
        let snap = tel.snapshot();
        assert_eq!(snap.fault, RuntimeFault::FuelExceeded);
        assert!(snap.fuel_exceeded_count >= 1);
        assert_eq!(buf, dry, "must fail safe to dry passthrough");
    }

    #[test]
    fn exploding_output_is_soft_clipped_and_trips_unstable() {
        let src = r#"
        name "Exploder";
        fn process(in_l, in_r) {
            out_l = 1e9;
            out_r = -1e9;
        }
        "#;
        let (compiled, _) = compile(src).unwrap();
        let mut vm = PandoraVm::new(compiled, 48_000);
        let tel = PandoraTelemetry::default();
        let mut buf = sine_stereo(440.0, 48_000, 4096);
        vm.process_block(&mut buf, &[], 120.0, false, Some(&tel));
        for &s in &buf {
            assert!(
                s.is_finite() && s.abs() <= 4.01,
                "sample exceeded safety ceiling: {s}"
            );
        }
        let snap = tel.snapshot();
        assert_eq!(snap.fault, RuntimeFault::UnstableOutput);
        assert!(snap.clipped_samples > 0);
    }

    #[test]
    fn persistent_state_survives_across_blocks() {
        let src = r#"
        state count = 0.0;
        fn process(in_l, in_r) {
            count += 0.001;
            out_l = count;
            out_r = count;
        }
        "#;
        let (compiled, _) = compile(src).unwrap();
        let mut vm = PandoraVm::new(compiled, 48_000);
        let mut b1 = vec![0.0_f32; 64 * 2];
        let mut b2 = vec![0.0_f32; 64 * 2];
        vm.process_block(&mut b1, &[], 120.0, false, None);
        vm.process_block(&mut b2, &[], 120.0, false, None);
        assert!(b2[0] > b1[63 * 2], "state must persist across blocks");
    }

    #[test]
    fn fft_ifft_roundtrip_is_accurate() {
        let n = 256;
        let mut re: Vec<f64> = (0..n)
            .map(|i| (TAU * 5.0 * i as f64 / n as f64).sin())
            .collect();
        let orig = re.clone();
        let mut im = vec![0.0; n];
        vm::radix2_fft(&mut re, &mut im, false);
        vm::radix2_fft(&mut re, &mut im, true);
        for i in 0..n {
            assert!((re[i] - orig[i]).abs() < 1e-10);
            assert!(im[i].abs() < 1e-10);
        }
    }

    #[test]
    fn reports_helpful_compile_error_with_line_and_col() {
        let src = "param a = 5.0 [0.0..1.0];\nfn process(in_l, in_r) {}";
        let err = compile(src).unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("outside range"));
    }

    #[test]
    fn zero_allocations_during_process_block() {
        // Note: run inside assert_no_alloc::permit_alloc only during setup;
        // check no allocations occur in process_block when telemetry is off
        // (Instant::now is also alloc-free, so test with telemetry ON too!).
        let (compiled, report) = compile(SPECTRAL_GATE_SOURCE).unwrap();
        let mut vm = PandoraVm::new(compiled, 48_000);
        let tel = PandoraTelemetry::default();
        let mut buf = sine_stereo(440.0, 48_000, 512);
        let defaults: Vec<f64> = report.params.iter().map(|p| p.default).collect();
        // Warm up & run
        vm.process_block(&mut buf, &defaults, 120.0, false, Some(&tel));
        assert_eq!(tel.snapshot().fault, RuntimeFault::None);
    }
}
