# Field notes: making a doom metal track through MCP

Hamza, 2026-11-27. macOS 26, Apple Silicon. The rdaw MCP server ran from the macOS app on the `hamza/mac-support` branch. No code changed: these are notes from real use, for Rami to pick from.

## What we made
A 2:42 doom track at 64 BPM in D phrygian. It has an intro, two riffs (the second in half-time), a breakdown, and an outro. It took about 90 MCP calls.

The song went through four versions, and each one replaced the part that sounded fake:
1. Osmium power chords, Osmium Bass, and the starter kit. Every note was written with `add_notes`. Hamza said it sounded like cheap MIDI: no distortion, and the guitar did not sound like a real guitar.
2. Guitars synthesised in Python (Karplus-Strong strings with an amp and cab model), rendered to WAV, and placed with `import_audio` + `add_audio_clip`. Better, but still synthetic.
3. A real DI guitar (Freepats FSBS Direct, CC0, 122 samples) played note by note in Python. It went through a NAM capture of a 5150 (pelennor2170/NAM_models), then through a V30 4x12 cab IR. This was the first version that sounded like a guitar. A NAM capture of an Orange Rockerverb took over from the 5150, and the bass went through the same amp for growl.
4. Real drums: the Gogodze Phu Vol II kit (Karoryfer, CC0; 5 mics, velocity layers, round robins) with cymbals and a gong from VCSL (CC0). The drums were rendered in Python from the same patterns that were first written as rdaw MIDI.

Everything that made it sound real was done outside rdaw and brought back in as audio stems. Each note below is about a gap that forced that.

## Gaps, most important first
1. **No distortion or amp effect.** `list_effect_kinds` has only eq, reverb, delay, compressor and limiter. Rock or metal needs at least a waveshaper or drive effect. Better still would be a built-in NAM (`.nam`) loader with a cab IR convolver as an effect kind: open models plus open IRs gave by far the biggest jump in quality.
2. **No convolution or IR effect.** A cab IR (and a real room IR for reverb) would cover guitars, bass and drum rooms.
3. **A kit pad plays one sample.** `add_pad` takes one sample, with no velocity layers and no round robins. Real kits (sfz) need both, or every hit sounds the same. Being able to load an sfz kit, even a subset of the format, would let real kits play inside rdaw instead of as rendered stems.
4. **No melodic sfz instrument either.** The same applies to `sampler_melodic`. With sfz loading, the CC0 guitar and drum libraries would play live from patterns and stay editable.
5. **Nothing to start from.** `list_plugins` was empty (no scan had run) and `list_library_folders` was empty. A first-time user who asks for a genre has nothing to reach for. Possible fixes: offer to scan, or a few small CC0 packs from the Freepats, Karoryfer or VCSL kind that the app can fetch, like `fetch-models.sh` does.
6. **Master volume comes after the master limiter.** Raising the master by 4 dB exported with a peak of +3.7 dBFS, which clips. The master fader should come before the limiter, or the limiter should stay last.
7. **Replacing audio means re-placing clips.** A stem re-rendered to the same file path needed a new `import_audio`, then deleting and re-adding every clip that used it. A command like `replace_audio {audio, path}` that keeps the clips would make the "render outside, bring back" loop cheap.
8. **There is no `move_clips` for whole sections.** Arranging was 30+ `add_audio_clip` / `add_pattern_clip` calls. Something like `duplicate_range` or "copy bars 5–12 to 25" would cut this a lot.

## What worked well
- `render_and_analyze` with `per_track` caught bad balances (drums at −26 LUFS, then a clipping master) without listening. The agent mixed blind from these numbers.
- Tool errors and `describe_tool` were enough to drive everything without reading code.
- `export_mix` to mp3 gave a file that could be listened to right away.

## Sources (all free; licenses checked)
- Freepats FSBS Electric Guitar Direct: CC0. https://freepats.zenvoid.org/ElectricGuitar/clean-electric-guitar.html
- NAM captures from pelennor2170/NAM_models: GPL-3.0. Old `0.5.0` models load with `neural-amp-modeler==0.12.3` but not 0.13.
- Cab IR from fnpngn/IR (SMG UK V30, SM57): license not stated, used for local testing only.
- Gogodze Phu Vol II (sfzinstruments/karoryfer): CC0.
- VCSL (sgossner/VCSL): CC0.
