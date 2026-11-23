#!/usr/bin/env bash
# Check the done-when tests for all milestones, or one selected milestone.
set -uo pipefail

cd "$(dirname "$0")/.."

# Tests must never write into the real user taste dir: spawned headless
# binaries get a fresh tempdir (C-268). Left in /tmp.
export RDAW_TASTE_DIR="${RDAW_TASTE_DIR:-$(mktemp -d)}"
# Same for the app settings file (C-334): never the real settings.json.
export RDAW_SETTINGS_DIR="${RDAW_SETTINGS_DIR:-$(mktemp -d)}"

# Agent cycles pile up stale test binaries (hit 93 GB once); wipe the debug cache past 30 GB so WSL can't fill up.
if [ -d target/debug ] && [ "$(du -s --block-size=1G target/debug | cut -f1)" -gt 30 ]; then rm -rf target/debug; fi

valid_ids="M0 M1 M2 M3 M4 M5 M6 M7 M8 M9 M10 M11 M12 M13 M14 M14.5 M15 M16"
all_milestones=(
    M0 M1 M2 M3 M4 M5 M6 M7 M8 M9 M10 M11 M12 M13 M14 M14.5 M15 M16
)

if [ "$#" -eq 0 ]; then
    selected_milestones=("${all_milestones[@]}")
elif [ "$#" -eq 1 ]; then
    case " $valid_ids " in
        *" $1 "*) selected_milestones=("$1") ;;
        *)
            echo "Invalid milestone '$1'. Valid ids: $valid_ids" >&2
            exit 2
            ;;
    esac
else
    echo "Usage: milestones-check.sh [M0..M16, M14.5]" >&2
    echo "Valid ids: $valid_ids" >&2
    exit 2
fi

expect_ok() {
    local logfile="$1"
    shift

    local name
    local status=0
    for name in "$@"; do
        if ! grep -Eq "^test (.*::)?${name} \\.\\.\\. ok$" "$logfile"; then
            echo "MISSING TEST: $name" >&2
            status=1
        fi
    done
    return "$status"
}

# M0
check_M0() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    local status=0

    echo "== M0 property tests (undo, save/load, peers, fork/merge, garbage ops) =="
    cargo test -p rdaw-core --test properties || status=1

    echo "== M0 MCP stdio smoke =="
    cargo test -p rdaw-headless --test transports mcp_stdio_smoke || status=1

    echo "== M0 Playwright tempo story =="
    (cd ui && npm run e2e -- --grep "tempo 120") || status=1

    return "$status"
}

# M1
check_M1() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M1 engine tests =="
    if cargo test -p rdaw-engine 2>&1 | tee target/ms-M1-engine.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M1-engine.log \
        four_on_the_floor_onsets_at_120bpm \
        onsets_independent_of_block_size \
        loop_wraps_sample_accurately \
        loop_wrap_mid_block_independent_of_block_size \
        metronome_clicks_on_the_beats \
        metronome_clicks_after_loop_wrap \
        process_never_allocates \
        renderer_never_allocates \
        guard_detects_allocation || status=1

    echo "== M1 host wiring tests =="
    if cargo test -p rdaw-headless 2>&1 | tee target/ms-M1-headless.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M1-headless.log \
        ws_play_moves_playhead \
        dispatcher_is_send || status=1

    # The "transport play" Playwright story is being written by a parallel card.
    echo "== M1 Playwright transport play story =="
    if (cd ui && npm run e2e -- --grep "transport play"); then
        :
    else
        status=1
    fi

    if rustup target list --installed | grep -qx "x86_64-pc-windows-msvc"; then
        echo "== M1 Windows cpal type check =="
        # CARGO_FEATURE_PURE: blake3 skips its MASM build (no ml64.exe in WSL); type check only.
        # headless is checked with --no-default-features so the default-on
        # `ml` and `net` features stay out: rdaw-ml's ring/ureq and
        # rdaw-net's iroh → ring builds need lib.exe/cl.exe.
        if CARGO_FEATURE_PURE=1 cargo clippy -p rdaw-engine --features audio-out --target x86_64-pc-windows-msvc -- -D warnings \
            2>&1 | tee target/ms-M1-windows-clippy.log; then
            :
        else
            status=1
        fi
        if CARGO_FEATURE_PURE=1 cargo clippy -p rdaw-headless --no-default-features --features audio-out --target x86_64-pc-windows-msvc -- -D warnings \
            2>&1 | tee -a target/ms-M1-windows-clippy.log; then
            :
        else
            status=1
        fi
    else
        echo "SKIP windows clippy: target not installed"
    fi

    echo "== M1 kick-loop script =="
    if cargo build -p rdaw-headless 2>&1 | tee target/ms-M1-kickloop.log; then
        :
    else
        status=1
    fi
    if node --test scripts/kick-loop.test.mjs >> target/ms-M1-kickloop.log 2>&1; then
        :
    else
        status=1
    fi

    return "$status"
}

# M2
check_M2() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M2 engine tests =="
    if cargo test -p rdaw-engine 2>&1 | tee target/ms-M2-engine.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M2-engine.log \
        swing_50_percent_timing_is_exact \
        choke_works_closed_hat_cuts_open_hat || status=1

    echo "== M2 core tests =="
    if cargo test -p rdaw-core 2>&1 | tee target/ms-M2-core.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M2-core.log \
        polymeter_12_over_16_writes_the_right_ticks \
        search_kick_ranks_kit_kicks_first \
        new_project_defaults || status=1

    echo "== M2 Playwright basic beat story =="
    if (cd ui && npm run e2e -- --grep "basic beat") 2>&1 | tee target/ms-M2-playwright.log; then
        :
    else
        status=1
    fi

    return "$status"
}

# M3
check_M3() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M3 build headless =="
    cargo build -q -p rdaw-headless || status=1

    echo "== M3 agent vs headless =="
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M3-turns.log; then
        :
    else
        status=1
    fi
    for test_name in \
        five_calls_one_undo_step \
        stop_mid_turn_one_undo_step \
        hero3_part1; do
        if ! grep -Fqx "PASS $test_name" target/ms-M3-turns.log; then
            echo "MISSING PASS: $test_name" >&2
            status=1
        fi
    done

    echo "== M3 hero 3 eval exists =="
    if {
        test -f evals/hero3/part1.ts &&
            (cd ui && npm run eval -- --eval hero3-part1 --provider scripted --model hero3)
    } 2>&1 | tee target/ms-M3-eval.log; then
        :
    else
        status=1
    fi

    echo "== M3 parity + core tests =="
    if cargo test -p rdaw-headless 2>&1 | tee target/ms-M3-headless.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M3-headless.log \
        every_command_and_query_is_a_valid_tool \
        ws_agent_turn_is_one_undo_step || status=1

    if cargo test -p rdaw-core --test agent_context 2>&1 | tee target/ms-M3-core.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M3-core.log \
        view_commands_never_join_undo_or_history \
        get_context_drops_chat_and_stays_capped || status=1

    echo "== M3 Playwright agent story =="
    if (cd ui && npm run e2e -- --grep "agent boom-bap") 2>&1 | tee target/ms-M3-playwright.log; then
        :
    else
        status=1
    fi

    return "$status"
}

# M4
check_M4() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M4 synth tests =="
    if cargo test -p rdaw-engine --test synth 2>&1 | tee target/ms-M4-synth.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M4-synth.log \
        synth_a4_is_440_hz \
        bass_808_glides_on_overlap \
        bass_808_overlap_has_no_retrigger_onset || status=1

    echo "== M4 audio-thread allocation tests =="
    if cargo test -p rdaw-engine --test no_alloc 2>&1 | tee target/ms-M4-no-alloc.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M4-no-alloc.log \
        process_never_allocates || status=1

    echo "== M4 command/query parity tests =="
    if cargo test -p rdaw-headless --test parity 2>&1 | tee target/ms-M4-parity.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M4-parity.log \
        every_command_and_query_is_a_valid_tool || status=1

    echo "== M4 melodic tests =="
    if cargo test -p rdaw-engine --test melodic 2>&1 | tee target/ms-M4-melodic.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M4-melodic.log \
        melodic_root_plays_unpitched \
        melodic_root_plus_12_plays_2x_rate \
        melodic_note_len_gates \
        kit_step_detune_12_plays_2x_fast || status=1

    echo "== M4 instrument tests =="
    if cargo test -p rdaw-core --test instruments 2>&1 | tee target/ms-M4-instruments.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M4-instruments.log \
        add_track_synth_basic_materializes_synth_track \
        add_track_808_materializes_808_synth_track \
        add_track_sampler_melodic_materializes_melodic_track \
        add_track_per_preset_default_names_suffix \
        synth_params_are_default_filled_to_all_18 \
        list_param_descriptors_on_synth_lists_all_18 \
        list_param_descriptors_on_melodic_lists_sample_and_root \
        list_param_descriptors_pad_arg_on_synth_errors \
        save_load_round_trip_keeps_synth_params_and_melodic_root \
        hostile_synth_params_clamp_and_default_without_panic \
        hostile_melodic_root_clamps_and_missing_sample_drops \
        update_pad_on_synth_track_errors_listing_kit_tracks \
        set_instrument_kit_to_808_keeps_name_and_patterns_one_undo_restores \
        set_instrument_unknown_preset_lists_presets \
        set_instrument_unknown_track_lists_track_ids \
        set_instrument_param_synth_persists_and_undoes \
        set_instrument_param_out_of_range_names_min_and_max \
        set_instrument_param_unknown_param_lists_all_ids_with_ranges \
        set_instrument_param_int_param_rejects_fraction \
        set_instrument_param_melodic_root_and_sample \
        set_instrument_param_kit_track_points_at_update_pad \
        set_instrument_param_same_value_is_changed_false_no_undo || status=1

    echo "== M4 build headless =="
    if cargo build -q -p rdaw-headless 2>&1 | tee target/ms-M4-build.log; then
        :
    else
        status=1
    fi

    echo "== M4 agent vs headless =="
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M4-turns.log; then
        :
    else
        status=1
    fi
    if ! grep -Fqx "PASS hero3_part2" target/ms-M4-turns.log; then
        echo "MISSING PASS: hero3_part2" >&2
        status=1
    fi

    echo "== M4 hero 3 part 2 eval =="
    if {
        test -f evals/hero3/part2.ts &&
            (cd ui && npm run eval -- --eval hero3-part2 --provider scripted --model hero3-part2)
    } 2>&1 | tee target/ms-M4-eval.log; then
        :
    else
        status=1
    fi

    echo "== M4 Playwright piano draw story =="
    if (cd ui && npm run e2e -- --grep "piano draw shows in steps") 2>&1 | tee target/ms-M4-playwright.log; then
        :
    else
        status=1
    fi
    if grep -Eiq "No tests found|(^|[^0-9])0 passed" target/ms-M4-playwright.log; then
        echo "M4 Playwright found no passing piano draw story" >&2
        status=1
    fi

    return "$status"
}

# M5
check_M5() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M5 mute/solo tests =="
    if cargo test -p rdaw-engine --test mute_solo 2>&1 | tee target/ms-M5-mute-solo.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M5-mute-solo.log \
        mute_and_solo_gate_the_render || status=1

    echo "== M5 clip render tests =="
    if cargo test -p rdaw-engine --test clips_render 2>&1 | tee target/ms-M5-clips-render.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M5-clips-render.log \
        linked_slot_edit_changes_all_clips \
        make_unique_then_edit_changes_only_one \
        pattern_clip_loops \
        split_clip_renders_identically || status=1

    echo "== M5 audio clip tests =="
    if cargo test -p rdaw-engine --test audio_clips 2>&1 | tee target/ms-M5-audio-clips.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M5-audio-clips.log \
        audio_clip_lands_on_its_start_tick \
        audio_clip_src_offset_and_clip_end \
        muted_audio_clip_and_track_are_silent \
        playhead_inside_audio_clip_chases \
        mp3_audio_clip_plays || status=1

    echo "== M5 media tests =="
    if cargo test -p rdaw-core --test media 2>&1 | tee target/ms-M5-media.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M5-media.log \
        import_mp3_reads_header_and_copies \
        audio_peaks_shape_and_range || status=1

    echo "== M5 audio-thread allocation tests =="
    if cargo test -p rdaw-engine --test no_alloc 2>&1 | tee target/ms-M5-no-alloc.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M5-no-alloc.log \
        process_never_allocates || status=1

    echo "== M5 command/query parity tests =="
    if cargo test -p rdaw-headless --test parity 2>&1 | tee target/ms-M5-parity.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M5-parity.log \
        every_command_and_query_is_a_valid_tool || status=1

    echo "== M5 Playwright arrangement story =="
    if (cd ui && npm run e2e -- --grep "arrangement 8 bars 2 patterns 1 wav 2 sections") 2>&1 | tee target/ms-M5-playwright.log; then
        :
    else
        status=1
    fi
    if grep -Eiq "No tests found|(^|[^0-9])0 passed" target/ms-M5-playwright.log; then
        echo "M5 Playwright found no passing arrangement story" >&2
        status=1
    fi

    return "$status"
}

# M6
check_M6() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M6 engine switch tests =="
    if cargo test -p rdaw-engine --test alt_switch 2>&1 | tee target/ms-M6-alt-switch.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-alt-switch.log \
        alternative_switch_lands_on_next_bar \
        alternative_switch_beat_quantum \
        alternative_switch_lands_on_loop_wrap \
        alternative_switch_no_discontinuity \
        stop_applies_pending_switch || status=1

    echo "== M6 dice tests =="
    if cargo test -p rdaw-core --test dice 2>&1 | tee target/ms-M6-dice.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-dice.log \
        dice_same_seed_identical \
        dice_1000_seeds_in_key_inside_pattern_non_empty \
        dice_strength_low_changes_fewer_notes_on_average \
        dice_adds_active_alternative_with_dice_origin || status=1

    echo "== M6 history core tests =="
    if cargo test -p rdaw-core --test history 2>&1 | tee target/ms-M6-history.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-history.log \
        preview_moment_shows_moment_and_keeps_live \
        restore_moment_equals_moment_and_history_grows \
        restore_moment_keeps_later_chat \
        get_context_while_previewing_returns_moment \
        doc_change_clears_preview_context \
        entity_queries_read_the_previewed_moment || status=1

    echo "== M6 history render tests =="
    if cargo test -p rdaw-headless --test history_render 2>&1 | tee target/ms-M6-history-render.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-history-render.log \
        preview_moment_renders_like_then || status=1

    if cargo test -p rdaw-headless --test history_preview 2>&1 | tee target/ms-M6-history-preview.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-history-preview.log \
        engine_gets_preview_snapshot_then_live_again || status=1

    echo "== M6 branches tests =="
    if cargo test -p rdaw-core --test branches 2>&1 | tee target/ms-M6-branches.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-branches.log \
        fork_edit_both_merge_is_union \
        branch_from_moment \
        same_note_moved_on_both_branches_one_conflict \
        same_change_both_sides_is_not_a_conflict \
        delete_vs_edit_is_a_conflict || status=1

    echo "== M6 stacks tests =="
    if cargo test -p rdaw-core --test stacks 2>&1 | tee target/ms-M6-stacks.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-stacks.log \
        set_active_alternative_by_clip_flips_linked_clips \
        set_active_alternative_rejects_bad_index_with_range \
        stack_ops_are_one_undo_step_each \
        clean_stack_keeps_only_keeper_and_deletes_patterns \
        clean_stack_without_keeper_is_a_clear_error || status=1

    echo "== M6 audio-thread allocation tests =="
    if cargo test -p rdaw-engine --test no_alloc 2>&1 | tee target/ms-M6-no-alloc.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-no-alloc.log \
        process_never_allocates || status=1

    echo "== M6 command/query parity tests =="
    if cargo test -p rdaw-headless --test parity 2>&1 | tee target/ms-M6-parity.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M6-parity.log \
        every_command_and_query_is_a_valid_tool || status=1

    echo "== M6 agent vs headless =="
    cargo build -q -p rdaw-headless || status=1
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M6-turns.log; then
        :
    else
        status=1
    fi
    if ! grep -Fqx "PASS another_bassline_adds_to_stack" target/ms-M6-turns.log; then
        echo "MISSING PASS: another_bassline_adds_to_stack" >&2
        status=1
    fi

    echo "== M6 Playwright explore story =="
    if (cd ui && npm run e2e -- --grep "explore beat dice flip keep clean scrub restore") 2>&1 | tee target/ms-M6-playwright.log; then
        :
    else
        status=1
    fi
    if grep -Eiq "No tests found|(^|[^0-9])0 passed" target/ms-M6-playwright.log; then
        echo "M6 Playwright found no passing explore story" >&2
        status=1
    fi

    return "$status"
}

# M7
check_M7() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M7 analysis truth tests =="
    if cargo test -p rdaw-analysis --test truth 2>&1 | tee target/ms-M7-truth.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M7-truth.log \
        lufs_sine_1k_minus20_reads_minus23 \
        lufs_gates_silence \
        lufs_48k_and_44k1_agree \
        peak_db_and_rms_db_sine \
        silences_tone_burst_edges_within_5ms \
        silences_min_length_respected \
        bands_sine_1k_peaks_in_1k_band \
        analysis_never_panics_on_empty_and_nan \
        onsets_click_train_within_5ms \
        onsets_tone_bursts_within_5ms \
        onsets_drum_like_mix \
        bpm_click_train_120 \
        bpm_click_train_93 \
        bpm_click_train_174_within_1 \
        bpm_none_on_silence \
        onsets_empty_and_nan_safe \
        pitch_yin_sines_within_10_cents \
        pitch_yin_harmonic_tone_within_10_cents \
        pitch_detuned_reports_cents \
        pitch_none_on_silence_and_noise \
        key_c_major_scale \
        key_a_minor_triads \
        key_none_on_silence || status=1

    echo "== M7 headless recording tests =="
    if cargo test -p rdaw-headless --lib 2>&1 | tee target/ms-M7-headless-recording.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M7-headless-recording.log \
        fake_input_recording_lands_at_right_tick \
        recording_while_playing_stamps_engine_tick \
        record_twice_gives_two_takes \
        calibration_measures_fake_loopback \
        compensated_loopback_recording_lands_aligned || status=1

    echo "== M7 engine recording tests =="
    if cargo test -p rdaw-engine --test record 2>&1 | tee target/ms-M7-engine-record.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M7-engine-record.log \
        recorder_captures_fake_input_bit_exact \
        stamps_playhead_at_first_captured_frame \
        stop_recording_acks_and_joins_the_writer \
        missing_input_records_silence \
        dropped_recording_still_finalizes_the_file \
        loopback_returns_output_delayed_exactly \
        skip_frames_compensates_loopback_delay || status=1

    echo "== M7 render and analyze tests =="
    if cargo test -p rdaw-headless --test render_analyze 2>&1 | tee target/ms-M7-render-analyze.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M7-render-analyze.log \
        render_and_analyze_hears_the_beat \
        render_and_analyze_track_filter_mutes_the_rest \
        render_and_analyze_leaves_doc_and_history_untouched \
        render_and_analyze_range_selects_the_span \
        render_and_analyze_empty_project_says_add_clips || status=1

    echo "== M7 command/query parity tests =="
    if cargo test -p rdaw-headless --test parity 2>&1 | tee target/ms-M7-parity.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M7-parity.log \
        every_command_and_query_is_a_valid_tool || status=1

    echo "== M7 agent vs headless =="
    cargo build -q -p rdaw-headless || status=1
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M7-turns.log; then
        :
    else
        status=1
    fi
    if ! grep -Fqx "PASS hero2" target/ms-M7-turns.log; then
        echo "MISSING PASS: hero2" >&2
        status=1
    fi

    return "$status"
}

# M8
check_M8() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M8 core slicer tests =="
    if cargo test -p rdaw-core --test slicer 2>&1 | tee target/ms-M8-core-slicer.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M8-core-slicer.log \
        set_instrument_slicer_needs_valid_audio \
        set_slice_markers_roundtrip_and_one_undo_step \
        set_slice_markers_rejects_unsorted_out_of_range_and_too_many \
        set_slice_markers_on_kit_track_errors \
        materialize_sanitizes_bad_remote_markers \
        auto_slice_transients_within_5ms \
        auto_slice_grid_evenly_spaced \
        auto_slice_is_one_undo_step \
        auto_slice_errors_are_fixable \
        slicer_survives_save_open \
        slicer_to_kit_one_pad_per_slice \
        slicer_to_kit_is_one_undo_step \
        slicer_to_kit_rejects_non_slicer || status=1

    echo "== M8 engine slicer render tests =="
    if cargo test -p rdaw-engine --test slicer 2>&1 | tee target/ms-M8-engine-slicer.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M8-engine-slicer.log \
        every_slice_triggers_at_its_step \
        slice_plays_only_its_range \
        slicer_with_missing_audio_is_silent \
        out_of_range_key_is_silent \
        muted_slicer_track_is_silent \
        slice_detune_shifts_rate \
        slicer_to_kit_renders_identically \
        kit_pad_with_audio_id_plays \
        kit_pad_with_missing_audio_is_silent || status=1

    echo "== M8 hero 1 scripted plan vs headless =="
    cargo build -q -p rdaw-headless || status=1
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M8-turns.log; then
        :
    else
        status=1
    fi
    if ! grep -Fqx "PASS hero1" target/ms-M8-turns.log; then
        echo "MISSING PASS: hero1" >&2
        status=1
    fi

    echo "== M8 hero 1 eval exists =="
    if {
        test -f evals/hero1/eval.ts &&
            (cd ui && npm run eval -- --eval hero1 --provider scripted --model hero1)
    } 2>&1 | tee target/ms-M8-eval.log; then
        :
    else
        status=1
    fi

    echo "== M8 slicer UI story =="
    if (cd ui && npx playwright test e2e/slicer.spec.ts) 2>&1 | tee target/ms-M8-pw.log; then
        :
    else
        status=1
    fi
    if ! { grep -F "slicer auto-slice plays from steps" target/ms-M8-pw.log | grep -Fq "✓" ||
        grep -Eq '(^|[^0-9])1 passed' target/ms-M8-pw.log; }; then
        echo "MISSING PASS: slicer auto-slice plays from steps" >&2
        status=1
    fi

    return "$status"
}

# M9
check_M9() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M9 core mixer tests =="
    if cargo test -p rdaw-core --test mixer 2>&1 | tee target/ms-M9-core-mixer.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M9-core-mixer.log \
        sidechain_cycle_rejected_with_helpful_error \
        materialize_breaks_merged_sidechain_cycles || status=1

    echo "== M9 engine EQ and limiter tests =="
    if cargo test -p rdaw-engine --test fx_eq_limiter 2>&1 | tee target/ms-M9-engine-eq-limiter.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M9-engine-eq-limiter.log \
        eq_low_cut_attenuates_50hz_12db \
        limiter_output_never_exceeds_ceiling || status=1

    echo "== M9 engine delay and reverb tests =="
    if cargo test -p rdaw-engine --test fx_delay_reverb 2>&1 | tee target/ms-M9-engine-delay-reverb.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M9-engine-delay-reverb.log \
        delay_echo_at_synced_time \
        reverb_tail_decays || status=1

    echo "== M9 engine compressor tests =="
    if cargo test -p rdaw-engine --test fx_compressor 2>&1 | tee target/ms-M9-engine-compressor.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M9-engine-compressor.log \
        sidechain_ducks_target || status=1

    echo "== M9 engine automation tests =="
    if cargo test -p rdaw-engine --test automation 2>&1 | tee target/ms-M9-engine-automation.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M9-engine-automation.log \
        volume_ramp_lowers_rms || status=1

    echo "== M9 mixer UI story =="
    if (cd ui && npx playwright test e2e/mixer.spec.ts) 2>&1 | tee target/ms-M9-pw.log; then
        :
    else
        status=1
    fi
    if ! grep -F "reverb send moves the Reverb return meter" target/ms-M9-pw.log | grep -Fq "✓"; then
        echo "MISSING PASS: reverb send moves the Reverb return meter" >&2
        status=1
    fi

    return "$status"
}

# M10
check_M10() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi
    mkdir -p target || return 1
    local status=0

    echo "== M10 analysis spectrogram tests =="
    if cargo test -p rdaw-analysis --test spectrogram 2>&1 | tee target/ms-M10-analysis-spectrogram.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M10-analysis-spectrogram.log \
        spectrogram_png_has_requested_size \
        spectrogram_axes_are_drawn \
        spectrogram_bright_band_at_sine || status=1

    echo "== M10 headless view_spectrogram tests =="
    if cargo test -p rdaw-headless --test view_spectrogram 2>&1 | tee target/ms-M10-headless-view-spectrogram.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M10-headless-view-spectrogram.log \
        view_spectrogram_mix_render_bars_axis \
        mcp_view_spectrogram_returns_image_content || status=1

    echo "== M10 core energy tests =="
    if cargo test -p rdaw-core --test energy 2>&1 | tee target/ms-M10-core-energy.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M10-core-energy.log \
        set_energy_points_roundtrips_sorted || status=1

    echo "== M10 core fill tests =="
    if cargo test -p rdaw-core --test fill 2>&1 | tee target/ms-M10-core-fill.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M10-core-fill.log \
        fill_high_energy_sections_have_more_active_roles \
        fill_always_creates_a_new_branch || status=1

    echo "== M10 hero 5 scripted plan build =="
    if cargo build -q -p rdaw-headless 2>&1 | tee target/ms-M10-headless-build.log; then
        :
    else
        status=1
    fi
    echo "== M10 hero 5 scripted plan =="
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M10-turns.log; then
        :
    else
        status=1
    fi
    if grep -qx 'PASS hero5' target/ms-M10-turns.log; then
        :
    else
        echo "MISSING PASS: hero 5 scripted plan" >&2
        status=1
    fi

    echo "== M10 hero 5 scripted eval =="
    if test -f evals/hero5/eval.ts; then
        :
    else
        echo "MISSING PASS: hero 5 eval file" >&2
        status=1
    fi
    if (cd ui && npm run eval -- --eval hero5 --provider scripted --model hero5) 2>&1 | tee target/ms-M10-eval.log; then
        :
    else
        status=1
    fi
    if grep -F '"eval":"hero5"' target/ms-M10-eval.log | grep -Fq '"pass":true'; then
        :
    else
        echo "MISSING PASS: hero 5 scripted eval" >&2
        status=1
    fi

    echo "== M10 energy Playwright story =="
    if (cd ui && npx playwright test e2e/energy.spec.ts) 2>&1 | tee target/ms-M10-pw.log; then
        :
    else
        status=1
    fi
    if grep -F 'energy curve → Fill → new branch thickens the Hook (live engine)' target/ms-M10-pw.log | grep -Fq '✓'; then
        :
    else
        echo "MISSING PASS: energy Fill Playwright story" >&2
        status=1
    fi

    return "$status"
}

# M11
check_M11() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi
    mkdir -p target || return 1
    local status=0

    echo "== M11 fetch models (sha256 verified, idempotent) =="
    if bash scripts/fetch-models.sh 2>&1 | tee target/ms-M11-fetch.log; then
        :
    else
        status=1
    fi

    echo "== M11 model download tests =="
    if cargo test -p rdaw-ml --test download 2>&1 | tee target/ms-M11-download.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M11-download.log \
        bad_hash_rejected_and_no_final_file \
        good_file_verified_and_renamed \
        cancel_leaves_no_partial || status=1

    echo "== M11 CLAP rank test =="
    if cargo test -p rdaw-ml --test clap -- --nocapture 2>&1 | tee target/ms-M11-clap.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M11-clap.log \
        clap_text_kick_drum_ranks_kicks_above_hats_and_pads || status=1
    if ! grep -q "CLAP_RANK_TEST_RAN" target/ms-M11-clap.log; then
        echo "MISSING PASS: CLAP rank test did not run" >&2
        status=1
    fi
    if grep -q "warning: skipping" target/ms-M11-clap.log; then
        echo "MISSING PASS: CLAP rank test skipped (run scripts/fetch-models.sh)" >&2
        status=1
    fi

    echo "== M11 index search speed test =="
    if cargo test --release -p rdaw-ml --test index index_search_10k_under_100ms -- --nocapture 2>&1 | tee target/ms-M11-index.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M11-index.log \
        index_search_10k_under_100ms || status=1
    local search_ms
    search_ms=$(awk '/search over 10_000 embeddings took/ {print $(NF-1)}' target/ms-M11-index.log | tail -n 1)
    if [ -n "$search_ms" ] &&
        awk -v ms="$search_ms" 'BEGIN {exit !(ms ~ /^[0-9]+(\.[0-9]+)?$/ && ms + 0 < 100)}'; then
        :
    else
        echo "MISSING PASS: search over 10k embeddings under 100 ms (measured: ${search_ms:-none})" >&2
        status=1
    fi

    echo "== M11 vibe search headless tests =="
    if cargo test -p rdaw-headless --lib search_samples_vibe -- --nocapture 2>&1 | tee target/ms-M11-vibe.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M11-vibe.log \
        search_samples_vibe_ranks_kicks \
        search_samples_vibe_needs_the_model || status=1
    if ! grep -Fq 'vibe "kick drum" top hits:' target/ms-M11-vibe.log; then
        echo "MISSING PASS: vibe search printed no top hits" >&2
        status=1
    fi
    if grep -q "warning: skipping" target/ms-M11-vibe.log; then
        echo "MISSING PASS: vibe search test skipped (run scripts/fetch-models.sh)" >&2
        status=1
    fi

    echo "== M11 indexing Playwright story =="
    if (cd ui && npx playwright test e2e/indexing.spec.ts) 2>&1 | tee target/ms-M11-pw.log; then
        :
    else
        status=1
    fi
    if grep -F "ui stays responsive while indexing a library folder" target/ms-M11-pw.log | grep -Fq "✓"; then
        :
    else
        echo "MISSING PASS: indexing Playwright story" >&2
        status=1
    fi

    return "$status"
}

# M12
check_M12() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi
    mkdir -p target || return 1
    local status=0

    echo "== M12 fetch models (sha256 verified, idempotent) =="
    if bash scripts/fetch-models.sh 2>&1 | tee target/ms-M12-fetch.log; then
        :
    else
        status=1
    fi

    echo "== M12 demucs reference fixture (idempotent) =="
    if bash scripts/demucs-reference.sh 2>&1 | tee target/ms-M12-ref.log; then
        :
    else
        status=1
    fi

    echo "== M12 demucs ONNX tests =="
    if cargo test -p rdaw-ml --test demucs -- --nocapture 2>&1 | tee target/ms-M12-demucs.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M12-demucs.log \
        demucs_synthetic_mix_drums_correlate \
        demucs_onnx_matches_pytorch_reference || status=1
    if grep -q "warning: skipping" target/ms-M12-demucs.log; then
        echo "MISSING PASS: demucs tests skipped (run scripts/fetch-models.sh / scripts/demucs-reference.sh)" >&2
        status=1
    fi
    for marker in DEMUCS_MIX_TEST_RAN DEMUCS_REF_TEST_RAN; do
        if ! grep -q "$marker" target/ms-M12-demucs.log; then
            echo "MISSING PASS: demucs test did not run ($marker)" >&2
            status=1
        fi
    done

    # `stems` alone does not match cancel_split_leaves_no_tracks_or_media,
    # so the two filters run separately into the same log.
    echo "== M12 split stems headless tests =="
    if cargo test -p rdaw-headless --lib split_stems -- --nocapture 2>&1 | tee target/ms-M12-headless.log; then
        :
    else
        status=1
    fi
    if cargo test -p rdaw-headless --lib cancel_split -- --nocapture 2>&1 | tee -a target/ms-M12-headless.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M12-headless.log \
        split_stems_lands_four_linked_tracks_in_one_undo \
        cancel_split_leaves_no_tracks_or_media \
        split_stems_errors_teach_the_fix || status=1
    if grep -q "warning: skipping" target/ms-M12-headless.log; then
        echo "MISSING PASS: stems tests skipped (run scripts/fetch-models.sh)" >&2
        status=1
    fi

    echo "== M12 hero 4 scripted plan =="
    if cargo build -q -p rdaw-headless 2>&1 | tee target/ms-M12-headless-build.log; then
        :
    else
        status=1
    fi
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M12-turns.log; then
        :
    else
        status=1
    fi
    if grep -Fqx "PASS hero4" target/ms-M12-turns.log; then
        :
    else
        echo "MISSING PASS: hero4" >&2
        status=1
    fi
    if grep -q "warning: skipping hero4" target/ms-M12-turns.log; then
        echo "MISSING PASS: hero4 skipped (run scripts/fetch-models.sh)" >&2
        status=1
    fi

    echo "== M12 hero 4 eval exists =="
    if test -f evals/hero4/eval.ts && test -f evals/hero4/check.ts; then
        :
    else
        echo "MISSING: evals/hero4" >&2
        status=1
    fi

    echo "== M12 stems Playwright story =="
    if (cd ui && npx playwright test e2e/stems.spec.ts) 2>&1 | tee target/ms-M12-pw.log; then
        :
    else
        status=1
    fi
    for title in \
        "split stems from the playlist (live headless)" \
        "cancel stem split leaves nothing behind"; do
        if ! { grep -F "$title" target/ms-M12-pw.log | grep -Fq "✓"; }; then
            echo "MISSING PASS: $title" >&2
            status=1
        fi
    done
    if grep -q "skipped" target/ms-M12-pw.log; then
        echo "MISSING PASS: stems Playwright story skipped (run scripts/fetch-models.sh)" >&2
        status=1
    fi

    return "$status"
}

# M13
check_M13() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi
    mkdir -p target || return 1
    local status=0

    echo "== M13 fetch models (sha256 verified, idempotent) =="
    if bash scripts/fetch-models.sh 2>&1 | tee target/ms-M13-fetch.log; then
        :
    else
        status=1
    fi

    echo "== M13 beatbox spectral-fallback tests =="
    if cargo test -p rdaw-analysis --lib spectral_labels_beatbox_fixture -- --nocapture 2>&1 | tee target/ms-M13-analysis.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M13-analysis.log \
        spectral_labels_beatbox_fixture || status=1

    echo "== M13 basic-pitch + CLAP beatbox tests =="
    if cargo test -p rdaw-ml --test basic_pitch -- --nocapture 2>&1 | tee target/ms-M13-ml.log; then
        :
    else
        status=1
    fi
    if cargo test -p rdaw-ml --test drums -- --nocapture 2>&1 | tee -a target/ms-M13-ml.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M13-ml.log \
        basic_pitch_transcribes_vowel_tones \
        basic_pitch_load_missing_model_is_actionable \
        clap_zero_shot_beatbox_fixture || status=1

    echo "== M13 core capture tests =="
    if cargo test -p rdaw-core --test capture 2>&1 | tee target/ms-M13-core.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M13-core.log \
        land_hum_lands_new_alternative_in_one_undo \
        land_beatbox_maps_hits_to_kit_pads_in_one_undo || status=1

    # `hum_to_notes` and `beatbox_to_pattern` are separate name filters,
    # so the two runs append into the same log.
    echo "== M13 hum/beatbox headless tests =="
    if cargo test -p rdaw-headless --lib hum_to_notes -- --nocapture 2>&1 | tee target/ms-M13-headless.log; then
        :
    else
        status=1
    fi
    if cargo test -p rdaw-headless --lib beatbox_to_pattern -- --nocapture 2>&1 | tee -a target/ms-M13-headless.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M13-headless.log \
        hum_to_notes_lands_vowel_take_as_new_alternative \
        hum_to_notes_record_bars_lands_fake_input_take \
        hum_to_notes_errors_teach_the_fix \
        beatbox_to_pattern_lands_fixture_as_new_alternative \
        beatbox_to_pattern_record_bars_lands_fake_input_take \
        beatbox_to_pattern_errors_teach_the_fix \
        beatbox_to_pattern_spectral_only_still_lands || status=1

    # These tests print "warning: skipping <name>" and still return ok
    # when a model or the ONNX runtime is missing, so "... ok" alone is
    # not proof they ran.
    for log in target/ms-M13-analysis.log target/ms-M13-ml.log target/ms-M13-headless.log; do
        if grep -q "warning: skipping" "$log"; then
            echo "MISSING PASS: M13 tests skipped (run scripts/fetch-models.sh)" >&2
            status=1
        fi
    done

    echo "== M13 hero 6 scripted plan =="
    if cargo build -q -p rdaw-headless 2>&1 | tee target/ms-M13-headless-build.log; then
        :
    else
        status=1
    fi
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M13-turns.log; then
        :
    else
        status=1
    fi
    if grep -Fqx "PASS hero6" target/ms-M13-turns.log; then
        :
    else
        echo "MISSING PASS: hero6" >&2
        status=1
    fi
    if grep -q "warning: skipping hero6" target/ms-M13-turns.log; then
        echo "MISSING PASS: hero6 skipped (run scripts/fetch-models.sh)" >&2
        status=1
    fi

    echo "== M13 hero 6 eval exists =="
    if test -f evals/hero6/eval.ts && test -f evals/hero6/check.ts; then
        :
    else
        echo "MISSING: evals/hero6" >&2
        status=1
    fi

    echo "== M13 hero 6 scripted eval =="
    if (cd ui && npm run eval -- --eval hero6 --provider scripted --model hero6) 2>&1 | tee target/ms-M13-eval.log; then
        :
    else
        status=1
    fi
    if grep -F '"eval":"hero6"' target/ms-M13-eval.log | grep -Fq '"pass":true'; then
        :
    else
        echo "MISSING PASS: hero 6 scripted eval" >&2
        status=1
    fi

    echo "== M13 hum/beatbox Playwright story =="
    if (cd ui && npx playwright test e2e/capture.spec.ts) 2>&1 | tee target/ms-M13-pw.log; then
        :
    else
        status=1
    fi
    for title in \
        "hum button records 2 bars into a new active alternative" \
        "beatbox button records 2 bars into a new active alternative"; do
        if ! { grep -F "$title" target/ms-M13-pw.log | grep -Fq "✓"; }; then
            echo "MISSING PASS: $title" >&2
            status=1
        fi
    done
    if grep -q "skipped" target/ms-M13-pw.log; then
        echo "MISSING PASS: capture Playwright story skipped (run scripts/fetch-models.sh)" >&2
        status=1
    fi

    return "$status"
}

# M14
check_M14() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi
    mkdir -p target || return 1
    local status=0

    echo "== M14 taste core tests =="
    if cargo test -p rdaw-core --test taste -- --nocapture 2>&1 | tee target/ms-M14-core.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M14-core.log \
        keeping_high_swing_dice_results_shifts_swing_mean \
        dice_with_profile_is_closer_to_profile_over_500_seeds \
        taste_export_contains_no_paths_names_or_peer_ids || status=1

    echo "== M14 taste headless test =="
    if cargo test -p rdaw-headless --lib import_taste_set_active_get_taste_via_agent_tools -- --nocapture 2>&1 | tee target/ms-M14-headless.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M14-headless.log \
        import_taste_set_active_get_taste_via_agent_tools || status=1

    echo "== M14 taste scripted turn =="
    if cargo build -q -p rdaw-headless 2>&1 | tee target/ms-M14-headless-build.log; then
        :
    else
        status=1
    fi
    if (cd ui && node ../evals/turns.mjs) 2>&1 | tee target/ms-M14-turns.log; then
        :
    else
        status=1
    fi
    if grep -Fqx "PASS taste" target/ms-M14-turns.log; then
        :
    else
        echo "MISSING PASS: taste" >&2
        status=1
    fi

    echo "== M14 taste Playwright story =="
    if (cd ui && npx playwright test e2e/taste.spec.ts) 2>&1 | tee target/ms-M14-pw.log; then
        :
    else
        status=1
    fi
    for title in \
        "taste note round trip: export, import, set active, get_taste returns it"; do
        if ! { grep -F "$title" target/ms-M14-pw.log | grep -Fq "✓"; }; then
            echo "MISSING PASS: $title" >&2
            status=1
        fi
    done
    if grep -q "skipped" target/ms-M14-pw.log; then
        echo "MISSING PASS: taste Playwright story skipped" >&2
        status=1
    fi

    return "$status"
}

# M14.5 (function name uses _ for the dot)
check_M14_5() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi

    mkdir -p target || return 1
    local status=0

    echo "== M14.5 first-time-user stories =="
    # Stale screenshots from an earlier run must not count toward the
    # "every view and menu reviewed" done-when — clear before the run.
    rm -rf ui/test-results/screens/M14.5
    if (cd ui && npx playwright test e2e/first-time.spec.ts) 2>&1 | tee target/ms-M14_5-pw.log; then
        :
    else
        status=1
    fi
    local title
    for title in \
        "first-time story 1: make a beat and play it" \
        "first-time story 2: add a Melodic Sampler, pick a sample, draw notes in Piano, hear it" \
        "first-time story 3: import a WAV, slice it, play slices from Steps" \
        "first-time story 4: send the drums to Reverb in the Mixer and hear it" \
        "first-time story 5: open every panel and menu"; do
        # Exact title on a ✓ line: no "N passed" fallback (critic M9, C-193).
        if ! grep -F "$title" target/ms-M14_5-pw.log | grep -Fq "✓"; then
            echo "MISSING PASS: $title" >&2
            status=1
        fi
    done
    if grep -Eq '[0-9]+ skipped' target/ms-M14_5-pw.log; then
        echo "M14.5: a first-time story was skipped" >&2
        status=1
    fi
    local shots
    shots=$(find ui/test-results/screens/M14.5 -name '*.png' 2>/dev/null | wc -l)
    if [ "$shots" -lt 26 ]; then
        echo "M14.5: only $shots screenshots in ui/test-results/screens/M14.5 (need ≥ 26)" >&2
        status=1
    fi

    return "$status"
}

# M15
check_M15() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi
    mkdir -p target || return 1
    local status=0

    echo "== M15 rdaw-net tests =="
    if cargo test -p rdaw-net 2>&1 | tee target/ms-M15-net.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M15-net.log \
        join_by_ticket_connects \
        revoked_ticket_is_rejected \
        wrong_alpn_or_garbage_hello_is_dropped_without_crash \
        three_peers_random_concurrent_edits_converge \
        malformed_updates_are_dropped_without_crash \
        late_joiner_gets_full_history \
        missing_audio_transfers_and_verifies \
        corrupt_blob_dropped \
        oversize_blob_dropped \
        presence_relays_from_a_to_b_through_host \
        oversized_or_garbage_presence_is_dropped || status=1

    echo "== M15 headless net tests =="
    if cargo test -p rdaw-headless --test net 2>&1 | tee target/ms-M15-headless.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M15-headless.log \
        three_headless_peers_join_and_converge \
        missing_audio_reaches_joined_peer \
        revoked_ticket_rejected_by_join \
        peer_b_sees_peer_a_selection \
        follow_peer_mirrors_view || status=1

    echo "== M15 undo-over-sync tests =="
    if cargo test -p rdaw-core --test undo 2>&1 | tee target/ms-M15-undo.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M15-undo.log \
        undo_reverts_only_local_ops_after_sync \
        remote_ops_never_enter_local_undo_stack \
        undo_interleaved_with_remote_edit_same_track || status=1

    echo "== M15 multiplayer Playwright story =="
    # Stale screenshots from an earlier run must not count toward the
    # done-when — clear before the run.
    rm -rf ui/test-results/screens/M15
    if (cd ui && npx playwright test e2e/multiplayer.spec.ts) 2>&1 | tee target/ms-M15-pw.log; then
        :
    else
        status=1
    fi
    local title
    for title in \
        "two people jam: an edit in one browser shows up in the other within 500 ms"; do
        # Exact title on a ✓ line: no "N passed" fallback.
        if ! grep -F "$title" target/ms-M15-pw.log | grep -Fq "✓"; then
            echo "MISSING PASS: $title" >&2
            status=1
        fi
    done
    if grep -Eq '[0-9]+ skipped' target/ms-M15-pw.log; then
        echo "M15: multiplayer Playwright story skipped" >&2
        status=1
    fi
    local shots
    shots=$(find ui/test-results/screens/M15 -name '*.png' 2>/dev/null | wc -l)
    if [ "$shots" -lt 3 ]; then
        echo "M15: only $shots screenshots in ui/test-results/screens/M15 (need ≥ 3)" >&2
        status=1
    fi

    return "$status"
}

# M16
check_M16() {
    if [ ! -d ui/node_modules ]; then
        echo "== npm ci =="
        (cd ui && npm ci) || return 1
    fi
    mkdir -p target || return 1
    local status=0

    echo "== M16 export_mix tests =="
    if cargo test -p rdaw-headless --test export_mix 2>&1 | tee target/ms-M16-export.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M16-export.log \
        export_wav_is_sample_identical_to_offline_render \
        export_wav_44k1_matches_offline_render \
        export_wav_loop_span_has_exact_length \
        export_mp3_duration_within_one_frame \
        export_mp3_rejects_bad_args || status=1

    echo "== M16 MCP-only beat test =="
    if cargo test -p rdaw-headless --test mcp_beat 2>&1 | tee target/ms-M16-mcp-beat.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M16-mcp-beat.log \
        mcp_only_beat_exports_wav_with_every_track_audible || status=1

    echo "== M16 MCP HTTP tests =="
    if cargo test -p rdaw-headless --test mcp_http 2>&1 | tee target/ms-M16-mcp-http.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M16-mcp-http.log \
        mcp_http_is_off_by_default \
        mcp_http_requires_bearer_token \
        mcp_http_tools_list_matches_tools_json \
        mcp_http_disable_closes_port || status=1

    echo "== M16 settings tests =="
    if cargo test -p rdaw-headless --test settings 2>&1 | tee target/ms-M16-settings.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M16-settings.log \
        settings_persist_across_restart \
        settings_file_corrupt_is_ignored \
        set_audio_config_headless_not_applied || status=1

    echo "== M16 recording-input settings test =="
    if cargo test -p rdaw-headless --lib set_audio_config_keeps_the_recording_input 2>&1 | tee target/ms-M16-settings-lib.log; then
        :
    else
        status=1
    fi
    expect_ok target/ms-M16-settings-lib.log \
        set_audio_config_keeps_the_recording_input || status=1

    echo "== M16 Playwright export/settings/project stories =="
    # Stale screenshots from an earlier run must not count toward the
    # done-when — clear before the run.
    rm -rf ui/test-results/screens/M16
    if (cd ui && npx playwright test e2e/export.spec.ts e2e/settings.spec.ts e2e/project.spec.ts) 2>&1 | tee target/ms-M16-pw.log; then
        :
    else
        status=1
    fi
    local title
    for title in \
        "first-time story: export my beat as WAV" \
        "first-time story: export my beat as MP3" \
        "first-time story: set every kind of item in the Settings panel" \
        "first-time story: save my project, start a new one, open it again"; do
        # Exact title on a ✓ line: no "N passed" fallback.
        if ! grep -F "$title" target/ms-M16-pw.log | grep -Fq "✓"; then
            echo "MISSING PASS: $title" >&2
            status=1
        fi
    done
    if grep -Eq '[0-9]+ skipped' target/ms-M16-pw.log; then
        echo "M16: a Playwright story was skipped" >&2
        status=1
    fi
    local shots
    shots=$(find ui/test-results/screens/M16 -name '*.png' 2>/dev/null | wc -l)
    if [ "$shots" -lt 8 ]; then
        echo "M16: only $shots screenshots in ui/test-results/screens/M16 (need ≥ 8)" >&2
        status=1
    fi

    echo "== M16 installer config =="
    # The installer itself is built on Windows; here we only prove the
    # NSIS bundle target is committed.
    if ! grep -q '"nsis"' src-tauri/tauri.conf.json; then
        echo "M16: no NSIS bundle target in src-tauri/tauri.conf.json" >&2
        status=1
    fi

    echo "M16 manual: Rami (D4): 6 hero evals on Claude + hero 3 on one other provider"
    echo "M16 manual: Rami (D4): Windows installer built"

    return "$status"
}

results=()
overall_status=0
for milestone in "${selected_milestones[@]}"; do
    if "check_${milestone//./_}"; then
        results+=("$milestone PASS")
    else
        results+=("$milestone FAIL")
        overall_status=1
    fi
done

printf '%s\n' "${results[@]}"
exit "$overall_status"
