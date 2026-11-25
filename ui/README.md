# Native Timeline UI

The Sim-owned adapter in `history.tsx` connects the current authorized run's native
Studio DTOs to the original Axionomy Studio TimelineTree, exchange, ledger and inspector
components. `native/` is unmodified upstream source identified in
`native-source-hashes.json`, with its MIT license. The pinned native Rust projection
uses the same Studio API. This UI runs no engine and makes no direct provider calls.

Run `pnpm install --frozen-lockfile`, `pnpm typecheck`, and `pnpm build` to regenerate
`../crates/veoveo-mcp-sim/assets/history.{js,css}`. Commit generated assets alongside
source changes. The ordinary Rust factory build embeds these self-contained files
and needs no Node runtime. The build verifies every copied native source hash and
explicitly replaces React's `process.env.NODE_ENV` for the browser IIFE.

The primary overview joins only uninterrupted native tip-to-only-child segments
for display. `timeline.ts` resolves each drawn step back to its original canonical
native segment, preserving interior/alternative forks and all named labels.
`All native segments` opens the uncondensed upstream tree. The selected exchange,
point route and media proof are independent of that display choice.
