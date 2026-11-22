/**
 * The one rule for icon-only buttons: a <button> whose visible content
 * is only an icon — an empty textContent — must carry BOTH a non-empty
 * aria-label and a non-empty title, so it says what it is to screen
 * readers and on hover (docs/product.md: every control has a
 * one-sentence tooltip).
 *
 * Shared so the vitest DOM scan (a11y.iconButtons.test.tsx) and the
 * Playwright first-time-user stories check the same rule. Pure DOM —
 * no test-framework imports, so it also runs inside a browser page.
 *
 * Returns the offending buttons' outerHTML, truncated to 120 chars,
 * so a failure message names exactly what to fix.
 */
export const findUnlabeledIconButtons = (root: ParentNode): string[] => {
  const bad: string[] = [];
  root.querySelectorAll("button").forEach((b) => {
    if ((b.textContent ?? "").trim() !== "") return;
    const named = (b.getAttribute("aria-label") ?? "").trim() !== "";
    const titled = (b.getAttribute("title") ?? "").trim() !== "";
    if (named && titled) return;
    const html = b.outerHTML;
    bad.push(html.length > 120 ? `${html.slice(0, 120)}…` : html);
  });
  return bad;
};
