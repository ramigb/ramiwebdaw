//! Proves `PandoraVm::process_block` performs zero heap allocations on the
//! audio thread, including during STFT/FFT spectral processing and telemetry.

use assert_no_alloc::{assert_no_alloc, AllocDisabler};
use rdaw_pandora::examples::BUILTIN_PROGRAMS;
use rdaw_pandora::{compile, PandoraTelemetry, PandoraVm, RuntimeFault};

#[global_allocator]
static A: AllocDisabler = AllocDisabler;

#[test]
fn all_builtin_programs_process_with_zero_allocations() {
    for prog in BUILTIN_PROGRAMS {
        let (compiled, report) = compile(prog.source).unwrap();
        let mut vm = PandoraVm::new(compiled, 48_000);
        let tel = PandoraTelemetry::default();
        let defaults: Vec<f64> = report.params.iter().map(|p| p.default).collect();
        let mut buf = vec![0.25_f32; 512 * 2];

        assert_no_alloc(|| {
            vm.process_block(&mut buf, &defaults, 120.0, false, Some(&tel));
            vm.process_block(&mut buf, &defaults, 120.0, false, Some(&tel));
        });

        assert_eq!(tel.snapshot().fault, RuntimeFault::None, "{}", prog.id);
    }
}
