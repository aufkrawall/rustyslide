# Display control

The brightness worker owns DDC and HDR handles, while a separate WMI thread handles laptop panels
because a provider call can hang. WMI writes complete asynchronously; only successful completions
update the cached level, and the UI ignores completions for superseded requests. Pending panel
changes are keyed by display instance so a late scan does not apply them to unrelated monitors.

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
