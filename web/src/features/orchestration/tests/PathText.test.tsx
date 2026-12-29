import { cleanup, render } from "@solidjs/testing-library";
import { getOwner } from "solid-js";
import { afterEach, expect, it } from "vitest";
import { shortenRefs } from "../PathText";

afterEach(cleanup);

const HASH = "2ed720bb4e774e03026141a33b4eae1445f410b6";

it.each([
  [`Pushed ${HASH}.`, "Pushed 2ed720b."],
  ["See /home/dy/code/app/report.md, then /home/dy/code/app/.", "See …/app/report.md, then …/code/app."],
  ["src/lib.rs and /tmp/a stay", "src/lib.rs and /tmp/a stay"],
  ["https://example.com/a/b/c/d/e stays", "https://example.com/a/b/c/d/e stays"],
  [`https://example.com/x?c=1&at=202612290000`, "https://example.com/x?c=1&at=202612290000"],
  ["id 0b5c1a2e-1111-4222-8333-9f8e7d6c5b4a stays", "id 0b5c1a2e-1111-4222-8333-9f8e7d6c5b4a stays"],
])("shortens %s", (text, shown) => {
  const box = document.createElement("div");
  box.textContent = text;
  let end!: () => void;
  render(() => { end = shortenRefs(box, getOwner()); return null; });
  expect(box.textContent).toBe(shown);
  end();
});
