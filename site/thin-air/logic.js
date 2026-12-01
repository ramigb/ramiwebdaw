// Pure test logic (no DOM), shared by index.html and logic.test.cjs.
(function (root) {
  const INSTRUMENTS = [
    { id: "clarinet", name: "Balkan clarinet", file: "balkan_clarinet" },
    { id: "violin", name: "Violin lament", file: "violin" },
    { id: "guitar", name: "Nylon guitar", file: "guitar" },
  ];

  // For each instrument, which slot ("A" or "B") holds the agent-played clip.
  function makeOrder(rand) {
    const order = {};
    for (const inst of INSTRUMENTS) order[inst.id] = rand() < 0.5 ? "A" : "B";
    return order;
  }

  function clipFor(inst, order, slot) {
    return inst.file + (order[inst.id] === slot ? "_agent" : "_flat") + ".mp3";
  }

  // Picks: { id: "A" | "B" }. Score = how many times the agent clip was picked.
  function score(order, picks) {
    let n = 0;
    for (const inst of INSTRUMENTS) if (picks[inst.id] === order[inst.id]) n++;
    return n;
  }

  root.ThinAir = { INSTRUMENTS, makeOrder, clipFor, score };
})(globalThis);
