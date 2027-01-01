# Code standards

How files are sized, named and shared. `CONTRIBUTING.md` has the quality bar and code style, `TYLLER.md` the conventions, [testing.md](testing.md) what needs a test; this page does not repeat them.

`pnpm check:standards` checks file size, naming, nested ternaries, native calls in views and engine names in the shared agent code, locally and in CI (`scripts/check-code-standards.mjs`).

Rust code is formatted with `cargo fmt --all` in `src-tauri`, and CI checks it with `cargo fmt --all -- --check`.

## File size

A source file has at most **500 lines** and **5,000 estimated tokens** (UTF-8 bytes divided by four, rounded up). Split along responsibilities. Move a type with its methods or a component with its state, and keep the public entry point stable.

Not counted:

- **Tests**: anything under `tests/`, `test/` or `__tests__/`; `tests.rs` and `*_tests.rs`; `*.test.*` and `*.bench.*`.
- **Inline Rust tests**: a top-level `#[cfg(test)] mod tests { ... }` block (also `mod *_tests` and `#[cfg(all(test, ...))]`), laid out by `cargo fmt`. A nested one is counted.
- **Generated and vendored code**: `web/src/core/bindings.ts`, `web/src/core/*Bindings.ts`, `src-tauri/crates/tyller-vt-sys/src/bindings.rs`, `packages/ghostty-core/lib/official/`.
- **Lookup tables without logic**: `web/src/core/file-icons/fileIcons.ts` and `folderIcons.ts`.

## Control flow and imports

In TypeScript, JSX and Rust, keep each decision at one level. A single `if/else` or ternary is fine. Avoid nested `if/else` blocks and chained ternaries. Return early, name a condition, extract a function or use a lookup, `switch` or `match`. Reviewers check Rust and nested blocks. Biome checks web ternaries with `noNestedTernary`.

Run `pnpm lint:fix` to organize imports. Keep side-effect imports in execution order.

## Coordinator engines

An engine is one entry in `coordinator_bot/registry/mod.rs` that declares what it can do. What only that engine needs lives in its own file. The shared flow asks the entry and never compares a name or `ChatEngine::X`.

The same holds for the other two lists: `agent_adapters/workers.rs` says how an agent runs in a terminal, `agent_usage/agents.rs` how the Usage panel reads it. The sandbox of an engine is data in `coordinator_bot/launch/sandbox.rs`. A change there also changes its digest and `launch/extra/tests/resolved.json`; review that file as the sandbox it describes.

## Naming

| What | Convention | Follow it today |
| --- | --- | --- |
| Rust files and module folders, other files in `src-tauri/` | `snake_case` | all but 1 |
| Crate folders | `kebab-case` | all |
| Folders elsewhere | `kebab-case` | all |
| Components, `.tsx` | `PascalCase` (`main.tsx` for an entry) | 160 of 173 |
| Shared primitives in `web/src/ui/` | `kebab-case` | 39 of 52 |
| Other `.ts`: functions, stores, types | `camelCase` | 455 of 469 |
| `.ts` around one class or type | `PascalCase`, exporting that name | 50 of 58, counted above |
| Hooks | `useName.ts` | all |
| Web tests | the subject's name, then `.test.ts(x)` | all |
| Stylesheets | `kebab-case` | 12 of 15 |
| `scripts/`, `npm/`, `public/` | `kebab-case` | 60 of 64 |
| Python | `snake_case` | 10 of 13 |
| Swift | `PascalCase` (`main.swift` for an entry) | 1 of 2 |

Two files in one folder must not differ only in upper and lower case, also with another extension: Windows and macOS take `TaskLinks.tsx` and `taskLinks.ts` for the same module.

## The baseline

`scripts/code-standards-baseline.json` records per-file line and token overages (as measured totals), nested ternary counts, direct native call counts, engine names in the shared agent code and naming exceptions. It only shrinks:

- A listed file must not grow. When it shrinks, or no longer needs its entry, run `pnpm check:standards --update` and commit the result.
- `--update` never adds an entry or raises a number. A new file has to fit.

## Shared code

Checked in review.

- A function becomes shared when it gets its **second caller**. Before writing a helper, search for it; do not copy one.
- Frontend: code without a view goes in `web/src/core/`, a view primitive in `web/src/ui/`. A hook that belongs to neither goes in `web/src/lib/`.
- Follow the [shared UI control rule](../../TYLLER.md#ui-conventions) for product views.
- Rust: next to its callers' closest common module; in the crate that owns the domain when a second crate needs it. Crates never depend on the `src-tauri` app.

## Module boundaries

Views (`.tsx`) call a function in their feature’s `.ts` module. That module calls `commands.*` through `@/core/commands` or the relevant core bindings. The check counts direct calls on named imports, including aliases. Reviewers check that the function belongs to the feature.

Also checked in review.

- Import another feature from its `index.ts` (`@/features/tabs`), and add what is missing there. Today 50 of 129 imports between features do; the rest reach for a file inside, so do not add to those. One exception: a deep dynamic `import()` that keeps code out of the startup graph.
- `core/` and `ui/` do not import from `features/`. Two files still do: `core/ptyLifecycle.ts` and `ui/toast-stack.tsx`.

## What the tools enforce

| Rule | Tool | In CI |
| --- | --- | --- |
| No warnings in Rust, unused code included | `cargo clippy ... -D warnings` | fails |
| No `@ts-ignore`; `import type` and `export type` for types | `pnpm lint` | fails |
| Sorted web imports | `pnpm lint` (Biome organizeImports) | fails |
| Strict types | `pnpm check-types` | fails |
| Unused files, exports and dependencies | `pnpm knip` | advisory |
