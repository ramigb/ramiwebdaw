import { fireEvent, render, waitFor } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import ApiKeysSection from "./ApiKeysSection";
import { MemoryKeyStore } from "./keys";

describe("ApiKeysSection", () => {
  it("saves and clears a key through the KeyStore and never renders it back", async () => {
    const keyStore = new MemoryKeyStore();
    const { getByTestId, queryByTestId } = render(() => (
      <ApiKeysSection open={() => true} keyStore={keyStore} />
    ));
    expect(getByTestId("api-key-state-openrouter").textContent).toBe("No key");
    const input = getByTestId("api-key-openrouter") as HTMLInputElement;
    fireEvent.input(input, { target: { value: "sk-or-secret" } });
    fireEvent.click(getByTestId("api-key-save-openrouter"));
    await waitFor(() => {
      expect(getByTestId("api-key-state-openrouter").textContent).toBe("Key saved");
    });
    await expect(keyStore.get("openrouter")).resolves.toBe("sk-or-secret");
    expect(input.value).toBe("");
    expect(document.body.innerHTML).not.toContain("sk-or-secret");

    fireEvent.click(getByTestId("api-key-clear-openrouter"));
    await waitFor(() => {
      expect(getByTestId("api-key-state-openrouter").textContent).toBe("No key");
    });
    expect(queryByTestId("api-key-clear-openrouter")).toBeNull();
  });
});
