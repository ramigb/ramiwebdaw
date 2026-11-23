/**
 * PathText — a long path shown on one line with the START elided:
 * the `.path-head` span shrinks to an ellipsis while the `.path-tail`
 * span (the last segment, its leading separator included) always
 * stays fully visible. The element's textContent is the full path and
 * its title tooltip repeats it, so nothing is lost. Used wherever a
 * path can overflow a docked column — settings folder rows, the
 * export result's "Saved to".
 */
import { createMemo, splitProps, type JSX } from "solid-js";

/** Split `path` into [head, tail] on the last "/" or "\" — the tail
 * keeps its separator so "/a/b/fixtures" → ["/a/b", "/fixtures"].
 * A bare name (no separator, or only a leading one) is all tail. */
export const splitPathTail = (path: string): [string, string] => {
  const i = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return i <= 0 ? ["", path] : [path.slice(0, i), path.slice(i)];
};

export default function PathText(
  props: { path: string } & JSX.IntrinsicElements["span"],
) {
  const [local, rest] = splitProps(props, ["path", "class"]);
  const parts = createMemo(() => splitPathTail(local.path));
  return (
    <span
      {...rest}
      class={`path-text${local.class === undefined ? "" : ` ${local.class}`}`}
      title={local.path}
    >
      <span class="path-head">{parts()[0]}</span>
      <span class="path-tail">{parts()[1]}</span>
    </span>
  );
}
