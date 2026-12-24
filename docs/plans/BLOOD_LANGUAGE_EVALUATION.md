# Blood language evaluation

Blood (https://blood-lang.org, `anomalyco/blood`, MIT) is an early pre-alpha
systems language. This note records what it is, what it could contribute to
ApexShot, and a small verified prototype of the part that fits today.

## What Blood is

- Compiles to native code and WebAssembly; no garbage collector, ownership
  checked at compile time without lifetime parameters.
- Typed effects: functions list the services they use (`needs { std.sys.Fs }`)
  and tests replace them with `provide { std.sys.MemFs }`.
- Refinement types (`type Percent = u64 where self <= 100`), property tests
  (`std.Tape`, `verify.property`), model checking (`pkg/verify`), incremental
  checks, `@derive` code generation, and a native UI library.
- Version 0.0.22 (2026-12-24); the repository was created 2026-12-12.

## Maturity and risk

The project states it is early pre-alpha: no backward compatibility before
1.0, the ownership checker has known gaps, and cryptography/TLS are unaudited.
Windows x86-64 is experimental; the compiler, `std`, and CLI work, while the
full test suites and desktop UI passed on an earlier compiler. Native builds
need Clang 16+ and Visual Studio Build Tools, but `blood check` and
`blood test --engine vm` run without Clang.

That makes Blood unsuitable as a runtime dependency, embedded scripting layer,
or shipped component of ApexShot today.

## Where it fits in ApexShot

1. **Dev-time verification of pure logic and state machines (recommended,
   prototyped below).** ApexShot has subtle invariants in state machines and
   pure math. Blood's `verify` package explores every reachable state of a
   small model and shrinks property-test failures to a replayable witness.
   This is a development aid, not shipped code.
2. **Ideas to adopt in Rust now.** The same invariants can be written as Rust
   tests with no new dependency: `RecordingBusyGuard` generation safety, the
   Studio trial saturation, and the auto-zoom window bounds.
3. **Future: scripting or automation surface.** ApexShot has an MCP server
   (`src/cli/mcp.rs`) and no user scripting. If a scripting layer is wanted
   later, Blood's effects/`provide` design is a useful reference; embedding
   the compiler is not advisable before 1.0. A Blood client for the MCP server
   over stdio JSON-RPC would be a low-risk integration to explore then.
4. **Future: WebAssembly for the browser helper.** Blood's WASM output is
   reported 25-27% smaller than Rust's after gzip; the web-scroll-extension is
   plain JavaScript today. Not worth rewriting now.

## Prototype: `tools/blood/apexshot-models/`

- `recording_busy.blood` models `RecordingBusyGuard` from
  `src/recording/control_session.rs`. State tracks the owner, the next guard
  id, and two guard generations (alive and holding capture). Actions are
  acquire, early release, and drop. Invariants: at most one holder; a holder
  is the owner; the owner is alive and holding. The correct model is proved;
  a broken variant with an unconditional drop is violated with a witness.
- `studio_trial.blood` models the Studio trial counter from
  `src/studio_trial.rs`. Actions are export, tamper (a clamped file value),
  and corrupt (reads as zero). The invariant is that `used` never exceeds the
  three free exports. The correct model is proved; an unsaturated export is
  violated.
- `auto_zoom.blood` property-tests the window math from
  `src/recording/editor/auto_zoom.rs`: a window opens before the click (within
  the 1 ms start floor), stays inside the recording, grows to the 100 ms
  minimum, and ignores clicks in the last second.

Results on Windows with Blood 0.0.22 and `--engine vm` (no Clang):
`blood check` passed, `blood test --engine vm` passed 7 of 7, and `blood lint`
reported nothing for the package.

## How to run

Download `blood-0.0.22-windows-x86_64.zip` from the Blood releases page,
extract it, and put its `bin` directory on `PATH`. Then:

```sh
cd tools/blood/apexshot-models
blood check
blood test --engine vm
blood lint
```

Native builds (`blood build`, `blood run`, and `blood test` without
`--engine vm`) need Clang 16+ and Visual Studio Build Tools on Windows.

## Recommendation

- Keep the Blood package as an optional dev-time verification aid; do not add
  it to the shipped app or CI yet.
- Port the two model invariants and the auto-zoom properties into Rust tests so
  they run in normal CI without a Blood toolchain.
- Re-evaluate when Blood reaches 1.0 or when ApexShot needs a scripting
  surface.
