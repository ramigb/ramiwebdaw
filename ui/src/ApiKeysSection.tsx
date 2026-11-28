/**
 * Settings → AI provider keys: the one place a provider API key is
 * pasted, saved or cleared. Keys go to the OS keychain (KeyStore) and are
 * never shown again; the agent panel only reads whether one is saved.
 */
import { KeyRound } from "lucide-solid";
import { createEffect, createSignal, For, Show, type Accessor } from "solid-js";
import { REAL_PROVIDERS, type ProviderInfo } from "./agent/realProviders";
import { keysChanged, pickKeyStore, type KeyStore } from "./keys";
import { uiError, type UiError } from "./uiError";

const KEYED = REAL_PROVIDERS.filter((p) => p.needsKey);

export default function ApiKeysSection(props: {
  open: Accessor<boolean>;
  keyStore?: KeyStore;
}) {
  const keyStore = props.keyStore ?? pickKeyStore();
  const [saved, setSaved] = createSignal<Record<string, boolean>>({});
  const [drafts, setDrafts] = createSignal<Record<string, string>>({});
  const [error, setError] = createSignal<UiError | null>(null);

  const refresh = () => {
    for (const p of KEYED) {
      keyStore.get(p.id).then(
        (k) => setSaved((s) => ({ ...s, [p.id]: typeof k === "string" && k !== "" })),
        () => setSaved((s) => ({ ...s, [p.id]: false })),
      );
    }
  };
  createEffect(() => {
    if (props.open()) refresh();
  });

  const save = (p: ProviderInfo) => {
    const key = (drafts()[p.id] ?? "").trim();
    if (key === "") return;
    keyStore.set(p.id, key).then(
      () => {
        setDrafts((d) => ({ ...d, [p.id]: "" }));
        setError(null);
        refresh();
        keysChanged();
      },
      (e) => setError(uiError(`save the ${p.label} key`, e)),
    );
  };
  const clear = (p: ProviderInfo) => {
    keyStore.delete(p.id).then(
      () => {
        refresh();
        keysChanged();
      },
      (e) => setError(uiError(`clear the ${p.label} key`, e)),
    );
  };

  return (
    <section class="settings-card" id="settings-api-keys" aria-label="AI provider keys">
      <header class="settings-card-head">
        <KeyRound class="icon" />
        <h3>AI Provider Keys</h3>
      </header>
      <p class="settings-note">
        For the agent panel. Keys stay in this computer's keychain, never in
        the project, and are never shown again.
      </p>
      <For each={KEYED}>
        {(p) => (
          <span class="settings-field" data-testid={`api-key-row-${p.id}`}>
            <span class="settings-sublabel">
              {p.label} ·{" "}
              <span data-testid={`api-key-state-${p.id}`}>
                {saved()[p.id] === true ? "Key saved" : "No key"}
              </span>
            </span>
            <span class="settings-row">
              <input
                type="password"
                data-testid={`api-key-${p.id}`}
                aria-label={`${p.label} API key`}
                placeholder={saved()[p.id] === true ? "Paste a new key to replace it" : "Paste API key"}
                title={`Paste your ${p.label} API key; Enter saves it to the OS keychain.`}
                value={drafts()[p.id] ?? ""}
                onInput={(e) => {
                  const v = e.currentTarget.value;
                  setDrafts((d) => ({ ...d, [p.id]: v }));
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") save(p);
                }}
              />
              <button
                type="button"
                data-testid={`api-key-save-${p.id}`}
                title={`Save this key for ${p.label}.`}
                onClick={() => save(p)}
              >
                Save
              </button>
              <Show when={saved()[p.id] === true}>
                <button
                  type="button"
                  data-testid={`api-key-clear-${p.id}`}
                  title={`Remove the saved ${p.label} key.`}
                  onClick={() => clear(p)}
                >
                  Clear
                </button>
              </Show>
            </span>
          </span>
        )}
      </For>
      <Show when={error() !== null}>
        <p class="field-error" role="alert" title={error()!.detail}>
          {error()!.text}
        </p>
      </Show>
    </section>
  );
}
