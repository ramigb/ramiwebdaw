/**
 * Settings → About & credits: who made RamiWebDAW. People first, then
 * the AI agents that built it with them, then every open-source part
 * (read straight from THIRD_PARTY.md so the list has one source).
 * No emails, ever.
 */
import { Bot, Heart, Library, Users } from "lucide-solid";
import { For } from "solid-js";
import thirdParty from "../../THIRD_PARTY.md?raw";

interface Credit {
  name: string;
  role: string;
}

const CONTRIBUTORS: Credit[] = [
  { name: "Hamza Abu Ayyash (7mz410)", role: "macOS support: the Mac app, dmg and test fixes" },
];

const TESTERS: Credit[] = [
  { name: "Hamza Abu Ayyash (7mz410)", role: "First Mac beta tester" },
];

const AGENTS: Credit[] = [
  { name: "Claude (Anthropic)", role: "Co-builder and code reviewer on nearly every commit" },
  { name: "Devin (Cognition)", role: "OpenRouter, GM instruments, the Osmium synth, faster checks, the eraser" },
  { name: "Gemini (Google)", role: "UI rework, master fader, replace audio, duplicate range" },
  { name: "Codex (OpenAI)", role: "Dice v2" },
];

/** Table rows of THIRD_PARTY.md: name and license columns. */
export const thirdPartyRows = (md: string): Credit[] =>
  md
    .split("\n")
    .filter((l) => l.startsWith("|") && !/^\|\s*(Name|-)/.test(l))
    .map((l) => l.split("|").map((c) => c.trim()))
    .filter((c) => c.length >= 5 && c[1] !== "")
    .map((c) => ({ name: c[1].replace(/`/g, ""), role: c[3] }));

function CreditList(props: { items: Credit[]; testid: string }) {
  return (
    <ul class="credits-list" data-testid={props.testid}>
      <For each={props.items}>
        {(c) => (
          <li>
            <span class="credits-name">{c.name}</span>
            <span class="credits-role">{c.role}</span>
          </li>
        )}
      </For>
    </ul>
  );
}

export default function CreditsPage() {
  return (
    <div class="settings-grid credits" data-testid="credits-page">
      <section class="settings-card credits-about" aria-label="About">
        <header class="settings-card-head">
          <Heart class="icon" />
          <h3>About RamiWebDAW</h3>
        </header>
        <p class="credits-text">
          A calm music workstation where you and AI agents make music
          together. Every change can be undone, every idea can branch into
          alternatives, and agents use the same commands you do. Made with
          love by <strong>Rami GB</strong>.
        </p>
        <p class="settings-note">Free software under the GNU AGPL 3.0.</p>
      </section>

      <section class="settings-card" aria-label="People">
        <header class="settings-card-head">
          <Users class="icon" />
          <h3>People</h3>
        </header>
        <span class="settings-sublabel">Creator</span>
        <CreditList testid="credits-creator" items={[{ name: "Rami GB", role: "Idea, design, music and direction" }]} />
        <span class="settings-sublabel">Contributors</span>
        <CreditList testid="credits-contributors" items={CONTRIBUTORS} />
        <span class="settings-sublabel">Beta testers</span>
        <CreditList testid="credits-testers" items={TESTERS} />
      </section>

      <section class="settings-card" aria-label="AI agents">
        <header class="settings-card-head">
          <Bot class="icon credits-ai" />
          <h3>AI Agents</h3>
        </header>
        <CreditList testid="credits-agents" items={AGENTS} />
      </section>

      <section class="settings-card" aria-label="Open source">
        <header class="settings-card-head">
          <Library class="icon" />
          <h3>Open Source</h3>
        </header>
        <p class="settings-note">Built on these projects. Thank you.</p>
        <CreditList testid="credits-libraries" items={thirdPartyRows(thirdParty)} />
      </section>
    </div>
  );
}
