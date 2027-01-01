# Tyller Ghostty core lineage

## Runtime selection

Desktop defaults to the native libghostty-vt 1.1.0 model in
`src-tauri/crates/tyller-vt`. The experimental Adapted setting and supported
native initialization failures select the pinned SIMD or scalar WebAssembly
build in [adapted/UPSTREAM.md](adapted/UPSTREAM.md). Both desktop models
can draw with WebGPU or WebGL. Renderer selection alone does not identify
the model.

The browser runs an Adapted replica per remote pane. It restores a bounded
snapshot and then applies live output. Search can only reach text retained
by that replica. Neither snapshot playback nor local search sends terminal
replies. The app uses shared font preferences and its own theme. The monitor
retains its independent font and host palette.

## Shell capabilities

The default shell environment is `TERM=xterm-256color` and
`COLORTERM=truecolor`. A VT response to XTGETTCAP TN can identify the
underlying core as `xterm-ghostty` independently of that environment.

To opt in, set `TYLLER_TERMINFO=xterm-ghostty` in the shell host environment
before launch. Tyller's Bash, Zsh and Fish hooks only replace
`xterm-256color` when that host's `infocmp xterm-ghostty` succeeds. They
install no database and do not copy entries or preferences to other hosts.
The opt-in does not promise every feature of the Ghostty application.

Prompt tracking consumes OSC 133 markers and accepts OSC 7 directory
metadata between commands. Shells with their own integration, including
[Nushell](https://www.nushell.sh/book/config_reference.html) with
`shell_integration.osc133` and `shell_integration.osc7`, can supply these
directly. Tyller does not inject startup code into unknown shells. Bare
shells and alternate screens retain ordinary terminal input.

## Compatibility history

The files described below are the first Ghostty WebAssembly integration kept
temporarily for compatibility tests and source history. They are not imported
by the active runtime and Vite tree-shakes their WASM artifact
from the production application bundle.

The unused legacy application model and browser input handler have been removed.
The remaining legacy bridge is isolated to compatibility tests. Its types and
key constants are available through the protocol entry point without loading it.

## Legacy ghostty-web fork

Upstream: `https://github.com/coder/ghostty-web`

Pinned upstream commit: `1858a5947767a3e1c9e98dbf53b2ff87fedb2aab`

Pinned Ghostty commit: `5714ed07a1012573261b7b7e3ed2add9c1504496`

The tracked `ghostty-vt.wasm` is built from the pinned Ghostty source with
Zig 0.15.2 in `ReleaseSmall` mode and the maintained patch in
`patches/ghostty-wasm-api.patch`.

- Size: 425994 bytes
- SHA-256: `c71bd0acb45de12d3d3652366ecf524061044894251853723415aceaa9682499`

The fork patch provides the packed render ABI, response handling, scrollback,
mode queries, a bounded semantic event queue, and WebAssembly allocation
helpers. It also explicitly zeroes WASM terminal page allocations. Native Ghostty relies on anonymous memory
mappings for that guarantee, but the freestanding WASM allocator can reuse
dirty memory. Without this fix, empty cells can expose stale codepoints and
cause unbounded glyph-atlas churn.

To verify the source patch against a clean checkout:

```sh
git -C /path/to/ghostty checkout 5714ed07a1012573261b7b7e3ed2add9c1504496
git -C /path/to/ghostty apply --check \
  /path/to/tyller/packages/ghostty-core/patches/ghostty-wasm-api.patch
```

This fork retains the upstream MIT license. Tyller imports only the low-level WASM bridge and input encoder. Rendering, scheduling, PTY transport, and GPU resource ownership live outside this package.

## Unmodified official ABI evaluation

`official/ghostty-vt.wasm` is a separately pinned, unmodified upstream
ReleaseFast artifact used to evaluate the upstream C ABI. It is intentionally
not a silent replacement for the active adapted core. See
`official/UPSTREAM.md` for its checksum and provenance.

The official wrapper uses Ghostty's bulk raw-row RenderState API and one
shared typed WASM callback dispatcher for PTY replies. Keeping both cores
available behind tests lets Tyller track upstream ABI progress without coupling
the renderer or product architecture to an incomplete integration path.

### Static inline images

Both cores render direct Kitty RGB, RGBA, and PNG transfers, including zlib.
The Adapted bridge decodes non-interlaced 8-bit RGB/RGBA PNGs with no
transparency key. Native uses the Rust PNG decoder. Neither reads files,
shared memory or the clipboard for this protocol. Animated PNGs are rejected.
Each screen stores up to 2 MiB, 256 images and 256 placements. A transfer and
its decoded pixels must each fit 2 MiB. Source sides cannot exceed 8192.
A truncated host replay can restore completed images starting in the visible
viewport at cell precision. It cannot restore partial transmissions.
