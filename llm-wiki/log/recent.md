# Recent work

- 2026-12-31: Limited third-party cleanup kept Rune. Release notices now follow the normal,
  non-proc-macro graph (48 packages), and `build-support/resource.rs` replaces `winresource`.
  Verified with packaging regression tests, formatting, Clippy, 54 passing tests (2 hardware/WMI
  tests ignored), and a release package whose version fields and 32x32 icon pixels match the
  pre-change executable.
- 2026-12-31: Fourth PR #1 review round: a deferred request whose panel leaves the display
  topology while its WMI scan stays blocked is now pruned and reported as unanswered (the scan
  never finishing previously retained the entry forever). DeferredPanels gained a prune pass over
  the live topology alongside the finish pass.
- 2026-12-31: Third PR #1 review round: deferred requests whose panel never materializes are now
  reported as unanswered (unless another display or deferred write answered that revision), so
  the popup stops ignoring readings after a disconnect during a delayed WMI scan.
- 2026-12-31: Addressed the second PR #1 review round: requests that reach no display are
  reported as unanswered (releasing the popup's pending-write state), completions for displays
  that disconnected mid-write re-sync the popup to a present display, and WMI output detection
  distinguishes a missing ReturnValue from an inspection failure. The ignored WMI hardware tests
  cannot run in the agent shell (DCOM access denied, identical on the previous commits); they
  compile and pass unsandboxed.
- 2026-12-31: Fixed the three remaining PR #1 review findings: WMI writes on providers that
  declare `WmiSetBrightness` void are no longer reported as failures; a popup reopen keeps the
  requested level while a write is in flight and applies its late completion; relative input
  moves between a display's supported brightness steps. Verified with a from-source build in a
  fresh target dir (`CARGO_TARGET_DIR=target/verify`): the default `target/` served a stale
  prebuilt test binary that did not match the source, so its `cargo test` output is untrustworthy.
- 2026-12-31: Reworked display write completion, delayed WMI panel handling, mirrored target
  selection, popup input/accessibility, display notifications, and release checks. Automated
  coverage includes fake WMI failures, target routing, UI input, and hidden-window notifications.
  Physical HDR, laptop-panel, and mixed-mirror verification remains an open hardware-dependent
  check; do not infer it from the desktop SDR probe.
