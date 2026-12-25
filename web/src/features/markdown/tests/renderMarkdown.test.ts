import { expect, it, vi } from "vitest";
import { parseMarkdown, parseMarkdownForPreview } from "../markdownContent";
import { renderMarkdown } from "../renderMarkdown";

function show(...lines: string[]) {
  const root = document.createElement("div");
  root.append(
    renderMarkdown(parseMarkdownForPreview(lines.join("\n")), {
      path: "/w/a.md",
      boundary: "/w",
      signal: new AbortController().signal,
    }).fragment,
  );
  return root;
}

it.each(["Note", "Tip", "Important", "Warning", "Caution"])(
  "renders a %s alert with a title, an icon and a name",
  (title) => {
    for (const marker of [title.toUpperCase(), title.toLowerCase()]) {
      const root = show(`> [!${marker}]`, "> Read **this**.");
      const callout = root.querySelector<HTMLElement>('[role="note"]');
      expect(callout?.getAttribute("aria-label")).toBe(title);
      expect(callout?.dataset.callout).toBe(title.toLowerCase());
      const heading = callout?.firstElementChild;
      expect(heading?.textContent).toBe(title);
      expect(heading?.querySelector('svg[aria-hidden="true"]')).toBeTruthy();
      expect(callout?.textContent).not.toContain("[!");
      expect(callout?.querySelector("strong")?.textContent).toBe("this");
      expect(root.querySelector("blockquote")).toBeNull();
    }
  },
);

it("keeps paragraphs, lists, code and quotes inside an alert", () => {
  const callout = show(
    "> [!NOTE]",
    ">",
    "> First",
    ">",
    "> Second",
    "> - one",
    ">   - two",
    ">",
    "> ```sh",
    "> ls",
    "> ```",
    "> > inner",
  ).querySelector('[role="note"]');
  expect(
    Array.from(callout?.querySelectorAll(":scope > p") ?? [], (p) =>
      p.textContent?.trim(),
    ),
  ).toEqual(["Note", "First", "Second"]);
  expect(callout?.querySelector("li li")?.textContent).toBe("two");
  expect(callout?.querySelector(".markdown-code pre")?.textContent).toBe("$ls");
  expect(callout?.querySelector("blockquote")?.textContent?.trim()).toBe(
    "inner",
  );
});

it("accepts a hard break after the marker", () => {
  const callout = show("> [!TIP]  ", "> Text").querySelector('[role="note"]');
  expect(callout?.lastElementChild?.textContent?.trim()).toBe("Text");
  expect(callout?.querySelector("br")).toBeNull();
});

it.each([
  ["plain", ["> Just a quote"]],
  ["marker later in the text", ["> Text", "> [!NOTE]"]],
  ["text on the marker line", ["> [!NOTE] Text"]],
  ["markup on the marker line", ["> [!NOTE]**Text**"]],
  ["HTML break on the marker line", ["> [!NOTE]<br>Text"]],
  ["unknown kind", ["> [!DANGER]", "> Text"]],
  ["no content", ["> [!NOTE]"]],
  ["inside a list", ["- item", "", "  > [!NOTE]", "  > Text"]],
  ["forged mark", ['<blockquote data-callout="tip">Text</blockquote>']],
])("leaves a quote alone: %s", (_, lines) => {
  const root = show(...lines);
  expect(root.querySelector("blockquote")).toBeTruthy();
  expect(root.querySelector('[role="note"]')).toBeNull();
});

it("renders inert task boxes that say their state, nested and loose", () => {
  const root = show(
    "- [x] Done",
    "  - [ ] Nested",
    "- plain",
    "",
    "1. [ ] Loose",
    "",
    "2. [X] Loose too",
  );
  const boxes = Array.from(root.querySelectorAll("input"));
  expect(boxes.map((box) => box.getAttribute("aria-label"))).toEqual([
    "Completed task",
    "Incomplete task",
    "Incomplete task",
    "Completed task",
  ]);
  expect(boxes.every((box) => box.disabled)).toBe(true);
  expect(
    Array.from(root.querySelectorAll<HTMLElement>(".markdown-task"), (task) =>
      Object.hasOwn(task.dataset, "done"),
    ),
  ).toEqual([true, false, false, true]);
  expect(root.querySelectorAll("li")).toHaveLength(5);
});

it("still removes scripts, styles, handlers and classes", () => {
  const root = show(
    "> [!WARNING]",
    '> <b style="color:red" onclick="bad()" class="fixed">x</b>',
    "",
    "<script>bad()</script>",
    "<style>body{display:none}</style>",
    '<p style="position:fixed" class="markdown-callout">y</p>',
    '<iframe src="https://example.com"></iframe>',
  );
  expect(root.querySelector("script, style, iframe, [style], [onclick]")).toBe(
    null,
  );
  expect(root.querySelector("b")?.className).toBe("");
  expect(root.querySelectorAll(".markdown-callout")).toHaveLength(1);
});

it("typesets a math fence", async () => {
  const root = show("```math", "x^2", "```");
  const math = root.querySelector("div.math-display");
  expect(math?.textContent).toBe("x^2");
  await vi.waitFor(() => expect(math?.querySelector(".katex")).toBeTruthy());
});

function fenceLabel(source: string) {
  const { fragment } = renderMarkdown(parseMarkdown(source), {
    path: "/w/readme.md",
    boundary: "/w",
    signal: new AbortController().signal,
  });
  return fragment.querySelector("span.font-mono")?.textContent;
}

it("keeps fence languages that contain punctuation", () => {
  expect(fenceLabel("```js\nconst value = 1;\n```")).toBe("js");
  expect(fenceLabel("```c++\nint main() {}\n```")).toBe("c++");
  expect(fenceLabel("```c#\nclass A {}\n```")).toBe("c#");
  expect(fenceLabel("```objective-c\nid value;\n```")).toBe("objective-c");
});

it("highlights an indented Objective-C directive in a fence", async () => {
  const { fragment } = renderMarkdown(
    parseMarkdown("```objective-c\n  @interface Example\n```"),
    {
      path: "/w/readme.md",
      boundary: "/w",
      signal: new AbortController().signal,
    },
  );
  const pre = fragment.querySelector("pre");
  await vi.waitFor(() => {
    expect(pre?.querySelector(".tok-keyword")?.textContent).toBe("@interface");
  });
});
