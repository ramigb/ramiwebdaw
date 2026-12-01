# Agent or flat? (blind listening test)

Static page: `index.html` + `logic.js` (order and scoring, tested by `node site/thin-air/logic.test.cjs`).

Each pair is the same score from `docs/ideas/thin-air/` rendered twice through the bundled GM font by
`crates/engine/examples/perform.rs`: once with the agent's performance, once `--flat` (same notes, no gestures,
no ornaments). The example loudness-matches both to −20 LUFS. The shorter clip of a pair is padded with silence so
both are the same length, then both are encoded to MP3 at 192 kbps.

Regenerate (repo root, needs cargo + ffmpeg):

```sh
site/thin-air/render.sh
```

Try it locally:

```sh
python3 -m http.server 8099 --directory site   # then open http://localhost:8099/thin-air/
```

Scores: `balkan_clarinet.json`, `violin.json`, `guitar.json` (the round-1 scores Rami picked blind, 3/3).
