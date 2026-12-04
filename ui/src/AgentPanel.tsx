/**
 * The docked agent panel (right region, never a floating window): provider/
 * model picker (API keys live in Settings → AI Provider Keys; Claude Code /
 * Codex run through ./agent/cli), the chat stored in the project doc, streaming
 * replies with tool chips, and a Stop button. Opened with Ctrl+K or the
 * transport-bar "Agent" button; collapsed by default.
 *
 * Every send goes through the core: the user's prompt is appended with
 * `add_chat_message`, `runTurn` streams the reply inside one
 * `begin_tx`…`end_tx` undo step, and the finished reply is appended the
 * same way. `get_chat` is the only place the history lives — the panel
 * keeps no chat state of its own.
 */
import type { LanguageModel, ModelMessage } from "ai";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  onMount,
  Show,
  type Accessor,
} from "solid-js";
import { runTurn, type AgentEvent } from "./agent/loop";
import {
  CLI_EFFORTS,
  CLI_MODELS,
  CLI_PREFIX,
  runCliTurn,
  type CliAgentInfo,
  type CliRunner,
} from "./agent/cli";
import { pickCliRunner } from "./cliRunner";
import {
  AUDIO_INPUT_MODEL_HINT,
  createRealModel,
  REAL_PROVIDERS,
  VISION_MODEL_HINT,
  type ProviderInfo,
} from "./agent/realProviders";
import systemPrompt from "./agent/system.md?raw";
import { STUDIO_UI_PROMPT } from "./agent/a2ui";
import AgentStudioReply from "./AgentStudioReply";
import {
  keysVersion,
  loadModelChoice,
  pickKeyStore,
  saveModelChoice,
  type KeyStore,
} from "./keys";
import type { Transport } from "./transport";
import { uiError, type UiError } from "./uiError";
import { ArrowUp, Check, Eraser, Gauge, LoaderCircle, Play, SlidersHorizontal, Square, X } from "lucide-solid";
import toolsJsonData from "./gen/tools.json" with { type: "json" };
import { modelToolDefs, type ToolsJson } from "./agent/tools";
import { BuddyFace } from "./AgentBuddy";
import { agentDid, idsIn, setAgentBusy } from "./agentActivity";

const SCRIPTED_PROVIDER_ID = "scripted";
/** Size of the tool list an API model gets each request (CLI agents read it over MCP). */
const TOOLS_CHARS = JSON.stringify(modelToolDefs(toolsJsonData as ToolsJson)).length;
// shortcut: ~4 characters per token, fine for a gauge; real counts arrive after a turn.
const estTokens = (chars: number) => Math.round(chars / 4);
const fmtTokens = (n: number) =>
  n >= 1000 ? `${(n / 1000).toFixed(n >= 100_000 ? 0 : 1)}k` : String(n);

/** Token use the provider reported for the last turn (see AgentEvent "usage"). */
type TurnUsage = Omit<Extract<AgentEvent, { type: "usage" }>, "type">;
const CHAT_MAX_CHIPS = 50;
const CHAT_CHIP_MAX_CHARS = 160;

/** The scripted module, loaded only in dev so `ai/test` stays out of prod. */
type ScriptedModule = typeof import("./agent/scripted");

interface ScriptedHandle {
  info: ProviderInfo;
  make: (modelId: string) => LanguageModel | null;
}

/** One message of the `get_chat` reply (doc `ChatMsg`), chips included. */
interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  text: string;
  chips: string[];
}

/** A tool chip mid-turn: the call label, then the result label. */
interface TurnChip {
  id: string;
  text: string;
  ok: boolean;
  /** The tool result arrived. */
  done: boolean;
}

/** Keep only well-formed chat messages — the reply is untrusted. */
const parseChat = (value: unknown): ChatMessage[] => {
  const list = (value as { messages?: unknown } | null)?.messages;
  if (!Array.isArray(list)) return [];
  const out: ChatMessage[] = [];
  for (const m of list) {
    if (typeof m !== "object" || m === null) continue;
    const msg = m as Record<string, unknown>;
    if (msg.role !== "user" && msg.role !== "assistant") continue;
    if (typeof msg.text !== "string") continue;
    out.push({
      id: typeof msg.id === "string" ? msg.id : "",
      role: msg.role,
      text: msg.text,
      chips: Array.isArray(msg.chips)
        ? msg.chips.filter((c): c is string => typeof c === "string")
        : [],
    });
  }
  return out;
};

const chatChips = (chips: TurnChip[]): string[] =>
  chips
    .slice(0, CHAT_MAX_CHIPS)
    .map((c) => [...c.text].slice(0, CHAT_CHIP_MAX_CHARS).join(""));

export default function AgentPanel(props: {
  transport: Transport;
  open: Accessor<boolean>;
  keyStore?: KeyStore;
  studio?: Accessor<boolean>;
  onToggleStudio?: () => void;
  readOnly?: Accessor<boolean>;
  studioPlayback?: {
    playing: Accessor<boolean>;
    projectName: Accessor<string>;
    onToggle: () => void;
    onOpenDaw: () => void;
  };
  /** Opens Settings at the AI Provider Keys card. */
  onOpenSettings?: () => void;
  /** Runs Claude Code / Codex on this computer; null hides them (browser). */
  cliRunner?: CliRunner | null;
}) {
  const keyStore = props.keyStore ?? pickKeyStore();
  const cliRunner = props.cliRunner !== undefined ? props.cliRunner : pickCliRunner();
  const saved = loadModelChoice();
  // A CLI agent saved in the desktop app means nothing in the browser.
  const savedProvider =
    saved?.provider.startsWith(CLI_PREFIX) === true && cliRunner === null
      ? undefined
      : saved?.provider;

  const [provider, setProvider] = createSignal(
    savedProvider ?? REAL_PROVIDERS[0].id,
  );
  const [cliAgents, setCliAgents] = createSignal<CliAgentInfo[]>([]);
  const [model, setModel] = createSignal(saved?.model ?? "");
  const [baseURL, setBaseURL] = createSignal(saved?.baseURL ?? "");
  const [effort, setEffort] = createSignal(saved?.effort ?? "");
  const [messages, setMessages] = createSignal<ChatMessage[]>([]);
  const [prompt, setPrompt] = createSignal("");
  const [error, setError] = createSignal<UiError | null>(null);
  const [running, setRunning] = createSignal(false);
  const [draftText, setDraftText] = createSignal("");
  const [draftChips, setDraftChips] = createSignal<TurnChip[]>([]);
  const [keySaved, setKeySaved] = createSignal(false);
  const [scripted, setScripted] = createSignal<ScriptedHandle>();
  const [setupOpen, setSetupOpen] = createSignal(false);

  let abort: AbortController | undefined;
  let promptEl: HTMLTextAreaElement | undefined;
  let messagesEl: HTMLDivElement | undefined;

  const cliInfo = (a: CliAgentInfo): ProviderInfo => ({
    id: CLI_PREFIX + a.id,
    label: `${a.label} (your subscription)${a.id === "codex" ? " · experimental" : ""}${a.installed ? "" : " · not installed"}`,
    needsKey: false,
    needsBaseUrl: false,
    suggestedModels: a.models ?? CLI_MODELS[a.id]?.models ?? [],
    defaultModel: a.defaultModel ?? CLI_MODELS[a.id]?.defaultModel,
    // A list the CLI gave us is a real dropdown; otherwise type any id.
    freeModel: a.models === undefined,
  });
  const providers = (): ProviderInfo[] => {
    const s = scripted();
    const base = [...REAL_PROVIDERS, ...cliAgents().map(cliInfo)];
    return s === undefined ? base : [...base, s.info];
  };
  const info = () => providers().find((p) => p.id === provider());
  /** The picked CLI agent, if the provider is one. */
  const cliAgent = () =>
    cliAgents().find((a) => CLI_PREFIX + a.id === provider());

  // The scripted provider is dev-only: the dynamic import inside the
  // `import.meta.env.DEV` guard is dead-code-eliminated in production
  // builds, so `ai/test` never reaches the shipped bundle.
  /** Re-check which CLIs are installed: a CLI installed after the app
   * started must show up without a restart. */
  const refreshCli = () => cliRunner?.list().then(setCliAgents, () => {});
  const onFocus = () => void refreshCli();
  window.addEventListener("focus", onFocus);
  onCleanup(() => window.removeEventListener("focus", onFocus));

  onMount(() => {
    void refreshCli();
    // A provider without a saved model starts on its default.
    if (model() === "") {
      const d = providers().find((p) => p.id === provider())?.defaultModel;
      if (d !== undefined) setModel(d);
    }
    if (!import.meta.env.DEV) return;
    void import("./agent/scripted").then((m: ScriptedModule) => {
      setScripted({
        info: {
          id: SCRIPTED_PROVIDER_ID,
          label: "Scripted (test plans)",
          needsKey: false,
          needsBaseUrl: false,
          suggestedModels: Object.keys(m.SCRIPTED_PLANS),
          defaultModel: "demo",
          // Plans are text-only unless the plan name carries a vision/audio hint.
          vision: (modelId) => VISION_MODEL_HINT.test(modelId),
          audioInput: (modelId) => AUDIO_INPUT_MODEL_HINT.test(modelId),
        },
        make: (modelId) => {
          const plan = m.SCRIPTED_PLANS[modelId];
          return plan === undefined ? null : m.scriptedModel(plan, modelId);
        },
      });
      if (provider() === SCRIPTED_PROVIDER_ID && model() === "") {
        setModel("demo");
      }
    });
  });

  const refreshChat = () => {
    props.transport.query({ query: "get_chat", args: { limit: 200 } }).then(
      (v) => setMessages(parseChat(v)),
      () => {},
    );
  };

  // The chat lives in the doc: reload on open and on every core change.
  createEffect(() => {
    if (props.open()) refreshChat();
  });
  onCleanup(
    props.transport.onChange(() => {
      if (props.open()) refreshChat();
    }),
  );

  // Opened with Ctrl+K → the prompt is the first thing you type into.
  createEffect(() => {
    if (props.open()) promptEl?.focus();
  });

  const refreshKeyState = () => {
    const i = info();
    if (i?.needsKey !== true) {
      setKeySaved(false);
      return;
    }
    keyStore.get(i.id).then(
      (k) => setKeySaved(typeof k === "string" && k !== ""),
      () => setKeySaved(false),
    );
  };
  createEffect(() => {
    provider();
    keysVersion();
    if (props.open()) refreshKeyState();
  });

  // Keep the newest exchange in view as text and chips stream in.
  createEffect(() => {
    messages();
    draftText();
    draftChips();
    if (messagesEl !== undefined) {
      messagesEl.scrollTop = messagesEl.scrollHeight;
    }
  });

  const persist = () =>
    saveModelChoice({
      provider: provider(),
      model: model(),
      ...(baseURL() !== "" ? { baseURL: baseURL() } : {}),
      ...(effort() !== "" ? { effort: effort() } : {}),
    });

  const pickProvider = (id: string) => {
    setProvider(id);
    const i = providers().find((p) => p.id === id);
    setModel(i?.defaultModel ?? i?.suggestedModels[0] ?? model());
    persist();
  };

  /** The model for the current pick; errors land inline, never as alerts. */
  const buildModel = async (): Promise<LanguageModel> => {
    const i = info();
    if (i === undefined) throw new Error("Pick a provider first.");
    if (i.id === SCRIPTED_PROVIDER_ID) {
      const s = scripted();
      if (s === undefined) {
        throw new Error(
          "The scripted provider is still loading — try again in a moment.",
        );
      }
      const made = s.make(model());
      if (made === null) {
        throw new Error(
          `Unknown scripted plan "${model()}". Valid plans: ${s.info.suggestedModels.join(", ")}.`,
        );
      }
      return made;
    }
    const apiKey = i.needsKey
      ? ((await keyStore.get(i.id)) ?? undefined)
      : undefined;
    // Inside Tauri, provider calls go through plugin-http's fetch (Rust
    // backend → no CORS); the dynamic import keeps the plugin out of
    // browser/vitest loads entirely.
    const tauriFetch =
      typeof window !== "undefined" && "__TAURI_INTERNALS__" in window
        ? (await import("@tauri-apps/plugin-http")).fetch
        : undefined;
    return createRealModel({
      provider: i.id,
      model: model() === "" ? undefined : model(),
      apiKey,
      // The URL field is shared and hidden for keyed providers: a stale local URL must never get their key.
      baseURL: i.needsBaseUrl && baseURL() !== "" ? baseURL() : undefined,
      fetch: tauriFetch,
    });
  };

  const [usage, setUsage] = createSignal<TurnUsage | null>(null);
  const [contextOpen, setContextOpen] = createSignal(false);
  const chatChars = () => messages().reduce((n, m) => n + m.text.length, 0);
  const systemChars = () =>
    (props.studio?.() ? systemPrompt + STUDIO_UI_PROMPT : systemPrompt).length;
  /** Estimated tokens the next request starts with (before the project snapshot). */
  const contextEstimate = () =>
    estTokens(systemChars() + chatChars() + (cliAgent() === undefined ? TOOLS_CHARS : 0));

  /** `/clear` and the Clear button: empty the chat so the next turn starts fresh. */
  const clearChat = async () => {
    if (running() || props.readOnly?.()) return;
    setError(null);
    try {
      const r = await props.transport.dispatch({ cmd: "clear_chat", args: {} });
      if (!r.ok) {
        setError(uiError("clear the chat", r.error));
        return;
      }
      setPrompt("");
      setUsage(null);
    } catch (e) {
      setError(uiError("clear the chat", e));
    } finally {
      refreshChat();
    }
  };

  const send = async () => {
    const text = prompt().trim();
    if (text === "" || running() || props.readOnly?.()) return;
    if (text === "/clear") return clearChat();
    const system = props.studio?.() ? systemPrompt + STUDIO_UI_PROMPT : systemPrompt;
    setError(null);
    try {
      if (cliAgent()?.installed === false) await refreshCli();
      const cli = cliAgent();
      if (cli !== undefined && !cli.installed) {
        throw new Error(`${cli.label} isn't installed on this computer. Install it and sign in once in a terminal, then click Check again.`);
      }
      const lm = cli === undefined ? await buildModel() : null;
      // History comes from the doc state BEFORE this prompt — runTurn
      // appends the new user message itself.
      const history: ModelMessage[] = messages()
        .filter((m) => m.text !== "")
        .map((m) => ({ role: m.role, content: m.text }));
      const added = await props.transport.dispatch({
        cmd: "add_chat_message",
        args: { role: "user", text },
      });
      if (!added.ok) {
        setError(uiError("save the message", added.error));
        return;
      }
      setPrompt("");
      const ac = new AbortController();
      abort = ac;
      setRunning(true);
      setAgentBusy(true);
      const callIds = new Map<string, string[]>();
      setDraftText("");
      setDraftChips([]);
      const onEvent = (e: AgentEvent) => {
        if (e.type === "text") {
          setDraftText((t) => t + e.delta);
        } else if (e.type === "tool") {
          setDraftChips((cs) => [
            ...cs,
            { id: e.id, text: e.chip, ok: true, done: false },
          ]);
          callIds.set(e.id, idsIn(e.args));
          agentDid(e.chip, callIds.get(e.id));
        } else if (e.type === "tool_result") {
          setDraftChips((cs) =>
            cs.map((c) =>
              c.id === e.id
                ? { id: e.id, text: e.chip, ok: e.ok, done: true }
                : c,
            ),
          );
          if (e.ok) agentDid(e.chip, callIds.get(e.id));
        } else if (e.type === "error") {
          setError(uiError("run the agent", e.message));
        } else if (e.type === "usage") {
          setUsage(e);
        }
      };
      try {
        const i = info();
        const visionModelId =
          model() === "" ? (i?.defaultModel ?? "") : model();
        if (cli !== undefined && cliRunner !== null) {
          await runCliTurn({
            transport: props.transport,
            runner: cliRunner,
            agent: cli.id,
            label: cli.label,
            model: model() === "" ? undefined : model(),
            effort: effort() === "" ? undefined : effort(),
            system,
            history: history.map((h) => ({ role: h.role, content: String(h.content) })),
            prompt: text,
            signal: ac.signal,
            onEvent,
          });
        } else await runTurn({
          transport: props.transport,
          model: lm!,
          system,
          history,
          prompt: text,
          signal: ac.signal,
          onEvent,
          vision: i?.vision?.(visionModelId) ?? false,
          audioInput: i?.audioInput?.(visionModelId) ?? false,
        });
      } finally {
        abort = undefined;
      }
      // Persist the reply — chips carry the result label (or the call
      // label if no result arrived) truncated to the doc's limits.
      const reply = draftText();
      const chips = chatChips(draftChips());
      if (reply !== "" || chips.length > 0) {
        const done = await props.transport.dispatch({
          cmd: "add_chat_message",
          args: { role: "assistant", text: reply, chips },
        });
        if (!done.ok) setError(uiError("save the reply", done.error));
      }
    } catch (e) {
      setError(uiError("run the agent", e));
    } finally {
      abort = undefined;
      setRunning(false);
      setAgentBusy(false);
      setDraftText("");
      setDraftChips([]);
      refreshChat();
    }
  };

  const suggested = () => info()?.suggestedModels ?? [];
  const modelOptions = () => {
    const opts = suggested();
    return model() !== "" && !opts.includes(model())
      ? [...opts, model()]
      : opts;
  };

  const needsSetup = () =>
    cliAgent()?.installed === false ||
    (info()?.needsKey === true && !keySaved()) ||
    (info()?.needsBaseUrl === true && baseURL() === "");
  const showSetup = () =>
    setupOpen() || needsSetup() || messages().length === 0;
  const status = () =>
    running()
      ? draftChips().length > 0
        ? (draftChips()[draftChips().length - 1].text ?? "Working…")
        : "Thinking…"
      : cliAgent()?.installed === false
        ? "Not installed"
        : needsSetup()
        ? "Needs a key to start"
        : "Ready";

  const EXAMPLES = [
    "Make a lo-fi beat at 85 BPM",
    "Add a bassline that fits the drums",
    "Make the drums groovier",
    "Write a chord progression in this key",
  ];
  const useExample = (text: string) => {
    setPrompt(text);
    promptEl?.focus();
  };

  return (
    <>
      <div class="agent-top">
        <BuddyFace
          state={running() ? (draftChips().length > 0 ? "working" : "thinking") : "idle"}
          size={30}
        />
        <div class="agent-top-text">
          <p class="agent-title">{props.studio?.() ? "Agent Studio" : "Agent"}</p>
          <p class="agent-status" data-testid="agent-status">
            {status()}
          </p>
        </div>
        <Show when={props.onToggleStudio !== undefined}>
          <button
            type="button"
            class="studio-mode-toggle"
            data-testid="studio-mode-toggle"
            aria-pressed={props.studio?.() === true}
            title="Switch between the conversational Agent Studio and full DAW."
            onClick={() => props.onToggleStudio?.()}
          >
            {props.studio?.() ? "Full DAW" : "Agent Studio"}
          </button>
        </Show>
        <button
          type="button"
          class="icon-btn agent-setup-toggle"
          data-testid="agent-setup-toggle"
          aria-label="Model settings"
          aria-expanded={showSetup()}
          title={`Model settings: ${info()?.label ?? provider()}${model() !== "" ? ` · ${model()}` : ""}`}
          onClick={() => setSetupOpen((o) => !(o || showSetup()))}
        >
          <SlidersHorizontal />
        </button>
      </div>
      <Show
        when={showSetup()}
        fallback={
          <button
            type="button"
            class="agent-setup-summary"
            data-testid="agent-setup-summary"
            title="Change the provider, model or API key."
            onClick={() => setSetupOpen(true)}
          >
            {info()?.label ?? provider()}
            <Show when={model() !== ""}> · {model()}</Show>
          </button>
        }
      >
        <div class="agent-head" data-testid="agent-setup">
          <label class="agent-field">
            Provider
            <select
              data-testid="agent-provider"
              title="Which model provider the agent uses. Keys live in the OS keychain, never in the project."
              value={provider()}
              onChange={(e) => pickProvider(e.currentTarget.value)}
            >
              <For each={providers()}>
                {(p) => (
                  <option value={p.id} selected={provider() === p.id}>
                    {p.label}
                  </option>
                )}
              </For>
            </select>
          </label>
          <label class="agent-field">
            Model
            <Show
              when={suggested().length > 0 && info()?.freeModel !== true}
              fallback={
                <>
                  <input
                    data-testid="agent-model"
                    type="text"
                    title="Model id to call (e.g. gpt-5, gemini-3-pro). Paste any id your provider offers."
                    list={suggested().length > 0 ? "agent-model-suggestions" : undefined}
                    value={model()}
                    onInput={(e) => {
                      setModel(e.currentTarget.value);
                      persist();
                    }}
                  />
                  <datalist id="agent-model-suggestions">
                    <For each={suggested()}>{(m) => <option value={m} />}</For>
                  </datalist>
                </>
              }
            >
              <select
                data-testid="agent-model"
                title="Model id or scripted plan to run."
                value={model()}
                onChange={(e) => {
                  setModel(e.currentTarget.value);
                  persist();
                }}
              >
                <For each={modelOptions()}>
                  {(m) => (
                    <option value={m} selected={model() === m}>
                      {m}
                    </option>
                  )}
                </For>
              </select>
            </Show>
          </label>
          <Show when={cliAgent()}>
            <label class="agent-field">
              Effort
              <select
                data-testid="agent-effort"
                title="How hard the agent thinks and how much it does. Higher = more steps, slower, uses more of your plan."
                value={effort()}
                onChange={(e) => {
                  setEffort(e.currentTarget.value);
                  persist();
                }}
              >
                <option value="" selected={effort() === ""}>
                  Default
                </option>
                <For each={CLI_EFFORTS}>
                  {(l) => (
                    <option value={l} selected={effort() === l}>
                      {l}
                    </option>
                  )}
                </For>
              </select>
            </label>
          </Show>
          <Show when={info()?.needsBaseUrl === true}>
            <label class="agent-field">
              Base URL
              <input
                data-testid="agent-base-url"
                type="text"
                title="The server's OpenAI-compatible URL (e.g. http://localhost:1234/v1)."
                value={baseURL()}
                placeholder="http://localhost:1234/v1"
                onInput={(e) => {
                  setBaseURL(e.currentTarget.value);
                  persist();
                }}
              />
            </label>
          </Show>
          <Show when={cliAgent()}>
            {(a) => (
              <p class="agent-key-state" data-testid="agent-cli-note">
                {a().installed
                  ? `Runs ${a().label} on this computer with your own subscription. It edits this project through the app's MCP server.${a().id === "codex" ? " Experimental: Codex can also read files on this computer." : ""}`
                  : `${a().label} isn't installed on this computer. Install it and sign in once in a terminal, then click Check again.`}
                <Show when={!a().installed}>
                  {" "}
                  <button
                    type="button"
                    class="first-run-hint-link"
                    data-testid="agent-cli-recheck"
                    title={`Look for ${a().label} again (no restart needed).`}
                    onClick={() => void refreshCli()}
                  >
                    Check again
                  </button>
                </Show>
              </p>
            )}
          </Show>
          <Show when={info()?.needsKey === true && !keySaved()}>
            <p class="agent-key-state" data-testid="agent-key-state">
              No {info()?.label} key yet.{" "}
              <button
                type="button"
                class="first-run-hint-link"
                data-testid="agent-open-keys"
                title="Open Settings → AI Provider Keys to paste your key."
                onClick={() => props.onOpenSettings?.()}
              >
                Add it in Settings
              </button>
            </p>
          </Show>
        </div>

      </Show>

      <div class="agent-messages" data-testid="agent-messages" ref={messagesEl}>
        <Show when={messages().length === 0 && !running()}>
          <div class="agent-empty" data-testid="agent-empty">
            <BuddyFace state="thinking" size={44} />
            <p class="agent-empty-title">Hi! What are we making?</p>
            <p class="agent-empty-text">
              I can build beats, write parts, tidy the mix and explain what I
              did. Every reply is one undo step, so try anything.
            </p>
            <div class="agent-examples">
              <For each={EXAMPLES}>
                {(ex) => (
                  <button
                    type="button"
                    class="agent-example"
                    data-testid="agent-example"
                    title="Put this in the message box; press Enter to send it."
                    onClick={() => useExample(ex)}
                  >
                    {ex}
                  </button>
                )}
              </For>
            </div>
          </div>
        </Show>
        <For each={messages()}>
          {(m) => (
            <div
              class="agent-message"
              data-testid="agent-message"
              data-role={m.role}
            >
              <Show when={m.role === "assistant"}>
                <span class="agent-avatar" aria-hidden="true">
                  <BuddyFace state="idle" size={20} />
                </span>
              </Show>
              <div class="agent-bubble">
                <Show when={m.text !== ""}>
                  <div class="agent-message-text">
                    <Show when={m.role === "assistant"} fallback={<RichText text={m.text} />}>
                      <AgentStudioReply text={m.text} disabled={running() || props.readOnly?.() === true}
                        onSuggest={useExample} renderText={(text) => <RichText text={text} />} />
                    </Show>
                  </div>
                </Show>
                <Show when={m.chips.length > 0}>
                  <ChipList chips={m.chips.map((text) => ({ text, ok: !text.startsWith("✗"), done: true }))} />
                </Show>
                <Show when={props.studio?.() && !running() && !props.readOnly?.() &&
                  m.role === "assistant" && m === messages().at(-1) && props.studioPlayback}>
                  {(session) => (
                    <div class="studio-inline-player">
                      <button type="button" class="studio-inline-play"
                        aria-label={session().playing() ? "Stop current project" : "Listen to current project"}
                        title="Listen to the current editable project."
                        onClick={session().onToggle}>
                        {session().playing() ? <Square /> : <Play />}
                      </button>
                      <div class="studio-inline-info">
                        <strong>{session().projectName()}</strong>
                        <span>Current editable project</span>
                      </div>
                      <button type="button" title="Open this project in the full DAW."
                        onClick={session().onOpenDaw}>Edit in DAW</button>
                    </div>
                  )}
                </Show>
              </div>
            </div>
          )}
        </For>
        <Show when={running() || draftText() !== "" || draftChips().length > 0}>
          <div
            class="agent-message"
            data-testid="agent-message"
            data-role="assistant"
            data-live="true"
          >
            <span class="agent-avatar" aria-hidden="true">
              <BuddyFace state={draftChips().length > 0 ? "working" : "thinking"} size={20} />
            </span>
            <div class="agent-bubble">
              <Show
                when={draftText() !== ""}
                fallback={
                  <Show when={draftChips().length === 0}>
                    <span class="agent-typing" aria-label="The agent is thinking">
                      <i />
                      <i />
                      <i />
                    </span>
                  </Show>
                }
              >
                <div class="agent-message-text">
                  <AgentStudioReply text={draftText()} streaming disabled
                    onSuggest={useExample} renderText={(text) => <RichText text={text} />} />
                </div>
              </Show>
              <Show when={draftChips().length > 0}>
                <ChipList chips={draftChips()} live />
              </Show>
            </div>
          </div>
        </Show>
      </div>

      <form
        class="agent-composer"
        onSubmit={(e) => {
          e.preventDefault();
          void send();
        }}
      >
        <textarea
          ref={promptEl}
          data-testid="agent-prompt"
          rows={1}
          placeholder={props.studio?.() ? "Describe what you want to hear next…" : "Ask for a beat, a bassline, a mix fix…"}
          disabled={props.readOnly?.() === true}
          title="Ask the agent to change the project. Enter sends; Shift+Enter adds a line."
          value={prompt()}
          onInput={(e) => {
            setPrompt(e.currentTarget.value);
            grow(e.currentTarget);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void send();
            }
          }}
        />
        <Show
          when={running()}
          fallback={
            <button
              type="submit"
              class="agent-send"
              data-testid="agent-send"
              aria-label="Send"
              disabled={prompt().trim() === "" || props.readOnly?.() === true}
              title="Send the prompt to the agent (Enter)."
            >
              <ArrowUp />
            </button>
          }
        >
          <button
            type="button"
            class="agent-send agent-stop"
            data-testid="agent-stop"
            aria-label="Stop"
            title="Stop the current agent turn. Changes it already made stay one undo step."
            onClick={() => abort?.abort()}
          >
            <Square />
          </button>
        </Show>
      </form>
      <p class="agent-hint">{props.readOnly?.() ? "Return to the current session to chat." : "Enter sends · /clear starts fresh · Ctrl+Z undoes a reply"}</p>
      <div class="agent-context" data-testid="agent-context">
        <button
          type="button"
          class="agent-context-toggle"
          data-testid="agent-context-toggle"
          aria-expanded={contextOpen()}
          title="How much the agent has to read each time it answers. Click for details."
          onClick={() => setContextOpen((o) => !o)}
        >
          <Gauge />
          Context {usage()?.contextTokens
            ? `${fmtTokens(usage()!.contextTokens!)} tokens`
            : `~${fmtTokens(contextEstimate())} tokens`}
        </button>
        <button
          type="button"
          class="agent-context-clear"
          data-testid="agent-clear"
          disabled={running() || props.readOnly?.() === true || messages().length === 0}
          title="Delete this chat so the agent starts fresh (same as typing /clear). Your project is not changed."
          onClick={() => void clearChat()}
        >
          <Eraser />
          Clear chat
        </button>
      </div>
      <Show when={contextOpen()}>
        <dl class="agent-context-details" data-testid="agent-context-details">
          <dt>Instructions</dt>
          <dd>~{fmtTokens(estTokens(systemChars()))}</dd>
          <dt>Tools</dt>
          <dd>{cliAgent() === undefined ? `~${fmtTokens(estTokens(TOOLS_CHARS))}` : "via MCP"}</dd>
          <dt>Chat ({messages().length} messages)</dt>
          <dd>~{fmtTokens(estTokens(chatChars()))}</dd>
          <Show when={usage()?.inputTokens ? usage() : undefined}>
            {(u) => (
              <>
                <dt>Last reply read</dt>
                <dd>{u().inputTokens !== undefined ? fmtTokens(u().inputTokens!) : "?"} in{u().cachedTokens ? ` (${fmtTokens(u().cachedTokens!)} cached)` : ""}</dd>
                <dt>Last reply wrote</dt>
                <dd>{u().outputTokens !== undefined ? fmtTokens(u().outputTokens!) : "?"} out</dd>
              </>
            )}
          </Show>
        </dl>
      </Show>
      <Show when={error() !== null}>
        <p
          class="field-error"
          data-testid="agent-error"
          role="alert"
          title={error()!.detail}
        >
          {error()!.text}
        </p>
      </Show>
    </>
  );
}

/** Grow the message box with its text, up to about six lines. */
function grow(el: HTMLTextAreaElement) {
  el.style.height = "auto";
  el.style.height = `${Math.min(el.scrollHeight, 140)}px`;
}

/** Model text with **bold**, `code` and "- " bullets, built from text
 * nodes only: model output is never parsed as HTML. */
function RichText(props: { text: string }) {
  const inline = (line: string) =>
    line.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).map((part) =>
      part.startsWith("**") && part.endsWith("**") && part.length > 4 ? (
        <strong>{part.slice(2, -2)}</strong>
      ) : part.startsWith("`") && part.endsWith("`") && part.length > 2 ? (
        <code>{part.slice(1, -1)}</code>
      ) : (
        part
      ),
    );
  return (
    <For each={props.text.split("\n")}>
      {(line) =>
        /^\s*[-*•]\s+/.test(line) ? (
          <div class="agent-li">{inline(line.replace(/^\s*[-*•]\s+/, ""))}</div>
        ) : line.trim() === "" ? (
          <div class="agent-gap" />
        ) : (
          <div>{inline(line)}</div>
        )
      }
    </For>
  );
}

/** What the agent did, as a checklist; long lists fold after four. */
function ChipList(props: {
  chips: { text: string; ok: boolean; done?: boolean }[];
  live?: boolean;
}) {
  const [open, setOpen] = createSignal(false);
  const FOLD = 4;
  // Folded steps stay in the DOM (hidden), so counts and screen readers see them all.
  const folded = (i: number) =>
    !open() && props.chips.length > FOLD + 1 && i < props.chips.length - FOLD;
  return (
    <div class="agent-chips">
      <Show when={!open() && props.chips.length > FOLD + 1}>
        <button
          type="button"
          class="agent-chips-more"
          data-testid="agent-chips-more"
          title="Show every step the agent took."
          onClick={() => setOpen(true)}
        >
          + {props.chips.length - FOLD} earlier steps
        </button>
      </Show>
      <For each={props.chips}>
        {(c, i) => (
          <span
            class="agent-chip"
            classList={{ error: !c.ok, folded: folded(i()) }}
            data-testid="agent-chip"
          >
            <span class="agent-chip-icon" aria-hidden="true">
              {!c.ok ? <X /> : props.live === true && c.done === false ? <LoaderCircle class="busy-spin" /> : <Check />}
            </span>
            {c.text}
          </span>
        )}
      </For>
    </div>
  );
}
