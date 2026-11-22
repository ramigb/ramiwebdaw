import json
from mcp import Daw
S = 240  # one 16th step
d = Daw(); d("new_project")
d("rename_project", name="First MCP beat")
d("set_tempo", bpm=88)
c = d("get_context")["project"]
drums = c["tracks"][0]["id"]; pat = next(iter(c["patterns"]))
reverb = c["returns"][0]["id"]

# Drums: 2-bar boom bap
d("set_pattern_length", pattern=pat, length_ticks=32*S)
n = lambda key, step, vel=0.85, ln=S: {"key": key, "start": step*S, "len": ln, "vel": vel}
notes  = [n(36, s, 1.0) for s in (0, 7, 10, 16, 23, 26, 30)]
notes += [n(38, s, 0.95) for s in (4, 12, 20, 28)] + [n(39, s, 0.6) for s in (12, 28)]
notes += [n(42, s, 0.7 if s % 4 == 0 else 0.45) for s in range(0, 32, 2) if s != 30]
notes += [n(42, s, 0.3) for s in (15, 31)] + [n(46, 30, 0.55)]
d("add_notes", pattern=pat, notes=notes)
d("delete_clips", clips=[c["tracks"][0]["clips"][0]["id"]])
d("add_pattern_clip", track=drums, pattern=pat, start=0)  # default clip is 1 bar; the pattern is now 2

# 808 following the kick, C minor
b = d("add_track", kind="instrument", instrument_preset="808")["track_id"]
bp = d("create_pattern", track=b, length_ticks=32*S)["pattern_id"]
d("add_notes", pattern=bp, notes=[n(36,0,.9,6*S), n(36,7,.8,3*S), n(39,10,.85,5*S),
                                  n(32,16,.9,6*S), n(32,23,.8,3*S), n(31,26,.85,4*S), n(34,30,.8,2*S)])
d("add_pattern_clip", track=b, pattern=bp, start=0)
d("set_track_volume", track=b, volume_db=-13)

# Soft chords: Cm7 -> Abmaj7, into the reverb
k = d("add_track", kind="instrument", instrument_preset="synth_basic", name="Keys")["track_id"]
kp = d("create_pattern", track=k, length_ticks=32*S)["pattern_id"]
ch = lambda name, o: d("chord_notes", chord=name, octave=o)
cm7, ab = ch("Cm7", 4), ch("Abmaj7", 3)
keys = lambda r: [x["key"] for x in r["notes"]]
print("chords:", cm7, ab)
d("add_notes", pattern=kp, notes=[n(m, 0, .45, 15*S) for m in keys(cm7)] + [n(m, 16, .45, 15*S) for m in keys(ab)])
d("add_pattern_clip", track=k, pattern=kp, start=0)
d("set_track_volume", track=k, volume_db=-10)
d("set_send", track=k, return_id=reverb, level_db=-6)
d("set_send", track=drums, return_id=reverb, level_db=-20)

d("set_track_volume", track=drums, volume_db=-4)
d("set_loop", start=0, end=32*S)
print(json.dumps(d("render_and_analyze", features=["peak_db", "lufs"])))
print(json.dumps(d("render_and_analyze", tracks=[drums], range={"start": 16*S, "end": 32*S}, features=["peak_db"])))  # bar 2 drums must not be silent
print(d("save_project", path="target/first-mcp-beat"))

for name, t in (("drums", drums), ("808", b), ("keys", k)):
    print(name, d("render_and_analyze", tracks=[t], features=["peak_db", "lufs"]))
