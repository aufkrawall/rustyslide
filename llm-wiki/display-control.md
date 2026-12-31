# Display control

The brightness worker owns DDC and HDR handles, while a separate WMI thread handles laptop panels
because a provider call can hang. WMI writes complete asynchronously; only successful completions
update the cached level, and the UI ignores completions for superseded requests. A completion for
the newest request still applies after a popup reopen, and while a write is in flight a reopen
keeps the requested level against reads taken before the write took effect. Pending panel changes
are keyed by display instance so a late scan does not apply them to unrelated monitors; a panel
that leaves the monitor list mid-write still reports its completion, with the level of a display
that is present so the popup re-syncs. A request that reaches no display and has no pending panel
is reported as unanswered, which releases the popup's pending-write state so later readings win;
so is a deferred request whose panel never materializes or leaves the display topology while its
scan is still pending, unless another display or deferred write answered that revision.

A WMI method's declared output signature decides whether a write result carries a status: some
providers declare `WmiSetBrightness` void despite the documented `ReturnValue`, and a call without
a COM error then counts as success. Only a missing `ReturnValue` property reads as void; any other
inspection failure is reported as an error.

The worker reports each display's achievable percentages to the popup (WMI level lists, DDC
ranges rounded through the write conversion, every percent for HDR). Relative input — keyboard,
wheel, accessibility steps — moves between those supported levels on coarse displays instead of
requesting values that snap back.

Display notifications request a worker refresh, and the worker compares the active topology and
HDR modes before writing. A failed HDR white-level read does not by itself select DDC control.

Mirrored displays may share an `HMONITOR`. For a mixed HDR/WMI and DDC group, physical handles are
matched to unique display names before DDC is selected. Windows' physical-monitor enumeration
exposes a description, not a documented target instance identifier; ambiguous matches are skipped,
logged, and indicated in the popup. This fallback avoids duplicate writes but cannot control an
unidentifiable SDR member of such a group.

Do not change real brightness or invoke monitor-off in automated tests without an explicit request.
HDR, laptop-panel, and mixed-mirror behavior requires physical configurations to verify beyond the
simulated tests.
