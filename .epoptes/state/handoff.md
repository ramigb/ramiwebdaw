# Handoff (cycle 44, in progress)
CURRENT: M14.5 "Usable by a first-time user" (board id M14B; script id M14.5 → check_M14_5, placeholder fails "not built yet").
M15 (C-276..C-283) PAUSED until M14.5 done + Rami's Windows check (C-291). M16 cards C-293..C-298 promoted to todo M16; C-26 must absorb them.
M14.5 cards: C-100 (audition on synth/melodic, engineer) · C-299 Settings dock · C-300 Piano keys/ruler · C-301 Steps pad strip · C-302 Mixer · C-303 Import picker (deps; run alone; then milestones-check M1) · C-304 import seq (core) · C-305 hint+labels+aria · C-306 F5 + raw errors · C-307 stories 1+2 · C-308 stories 3+4 · C-309 check + ux-critic.
Round 1 dispatched: C-100 (engineer) + C-302 (frontend).
File clashes: InstrumentPanel.tsx (C-301 vs C-303), Browser.tsx (C-303 vs C-304), top bar/App (C-299 vs C-305). Never same round.
Sequencing: C-300 after C-100; C-307 after C-301+C-305+C-300; C-308 after C-303+C-304+C-302.
Gotchas: every UI card can break an e2e spec: grep ui/e2e for its selectors, list those specs in OWN + qa. C-290 flaky device_switch test (rerun check.sh once). "Hear it" in WSL = render/meters, not audio out.
