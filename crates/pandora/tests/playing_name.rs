use rdaw_pandora::compile;

#[test]
fn playing_global_compiles() {
    assert!(compile(r#"name "A"; fn process(in_l, in_r) { out_l = in_l * playing; }"#).is_ok());
}

/// Programs saved before `playing` existed may use the name themselves.
#[test]
fn own_playing_still_compiles() {
    for src in [
        r#"name "B"; state playing = 0.0; fn process(in_l, in_r) { out_l = in_l; }"#,
        r#"name "C"; fn process(in_l, in_r) { let playing = 1.0; out_l = in_l * playing; }"#,
        r#"name "D"; param playing = 0.5 [0.0..1.0]; fn process(in_l, in_r) { out_l = in_l; }"#,
        r#"name "E"; state playing[4]; fn process(in_l, in_r) { out_l = in_l; }"#,
        r#"name "F"; fn playing(x) { return x; } fn process(in_l, in_r) { out_l = playing(in_l); }"#,
    ] {
        assert!(compile(src).is_ok(), "{src}: {:?}", compile(src).err());
    }
}
