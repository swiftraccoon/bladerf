# Record and inspect wideband IQ

## Record and inspect a wideband window

```sh
target/release/rf-observatory capture --center-mhz 98 --duration 0.5 --antenna 1 --gain 40 --output captures/observatory
target/release/rf-observatory survey captures/observatory/wideband.sc16q11 --center-mhz 98 --output artifacts/observatory-spectrum
```

Select the receive connector carrying the intended feed. Acquisition uses
20,000,000 complex samples/s and little-endian, interleaved SC16 Q11. Each sample
occupies four bytes; one second is 80,000,000 bytes. Duration is bounded to ten
seconds and must provide at least 8,192 samples for spectrum analysis.

The acquisition sidecar retains actual tuning, rate, bandwidth, gain and start
time. The wrapper validates sample representation, settings and completed byte
length. RF tuning readback can differ slightly because of synthesizer
quantization; the wrapper accepts up to 10 Hz while retaining the readback.
The automatic capture spectrum uses that actual center. When replaying files,
supply their known center explicitly rather than inferring it from a filename.

`spectrum.json` contains an averaged Hann-window spectrum, energy-ranked
candidate centers and `activity_detection`. It is schema version 1 with
operation `offline_rf_spectrum_survey`, allowing consumers to reject an
incompatible producer contract before interpreting its numeric fields. Each FFT
window has its Hann-weighted complex mean removed before analysis. Candidate scoring excludes
every ±80 kHz integration that overlaps the ±100 kHz center guard, where a
zero-IF receiver artifact and the deliberate DC removal make signal inference
unsafe. Use an offset follow-up tuning to investigate that guard rather than
treating it as empty. `survey` also writes the DC-removed bins to
`spectrum.csv`.

Activity detection divides the central ±8 MHz into 160 half-open 100 kHz cells.
It triggers a cell when its average is at least 6 dB above the lower-quartile
frequency baseline or a sampled window is at least 6 dB above that cell's
temporal median, then merges adjacent triggers into
`unclassified_spectral_activity` regions. Cell powers are normalized by their
FFT-bin counts. These relative heuristics can be triggered by analog or digital
signals, noise, interference or receiver artifacts; they do not establish a
protocol identity, calibrated power or an occupied channel.
`strongest_trigger_cell_frequency_hz` is the center of the cell maximizing the
larger of its mean frequency-baseline excess and peak temporal-median excess;
it is not necessarily a carrier or the maximum-power cell.

The spectrum uses bounded windows distributed over a bounded input prefix.
When the inspected prefix is long enough to supply the requested count, one
8,192-sample window represents 0.4096 ms at 20 MSps, the default 128 windows
inspect 52.4288 ms in total and the maximum 512 inspect 209.7152 ms. A shorter
prefix clamps the actual count to the number of complete nonoverlapping windows;
the report retains the actual count and sampled duration. Its sampled-window hit
fraction is incidence within those sparse windows, not RF occupancy or continuous
monitoring. Candidate centers remain 100 kHz-grid suggestions, not confirmed
stations.

For short transients, use `survey --dense` to inspect consecutive complete
FFT windows in the selected file prefix, up to 200 million complex samples
with `--max-samples`. It uses the same activity gates and conflicts with
`--windows`. The dense `spectrum.json` reports its stride, analyzed samples
and omitted tail. Hit fractions still describe the inspected file windows.

Add `--events` to a dense survey to write `events.json`. It bounds connected
6 dB temporal power hits by saved-sample index and frequency at the supplied
center. SHA-256 covers the analyzed prefix, four little-endian bytes per
SC16 Q11 I/Q pair. The report keeps up to 4,096 components ranked by peak
excess and counts omissions. Bounds may enclose tiles without hits.
With `--include-band-edges`, the event grid covers the nominal 20 MHz
sampled band with the same center guard. The spectrum summary still uses its
inner activity grid. Edge events describe relative power in saved IQ.
Use `--overlap-events` for a half-window stride (schema 2).
Use `--active-window-ranges` with either stride to write a schema 3 report.
Its slices cover all windows with a hit, including those outside retained
components. Padding, merging and export limits apply to both selections.
Short components up to 400 kHz wide and two through ten windows long can
also report `narrow_contrast_db`. It averages the per-window difference
between the target and its stronger equal-width neighbor. Each cell's
excess is relative to its temporal median. Both neighbors must lie inside
the survey grid and outside the center guard.
Schema 3 also reports up to 128 candidates in `narrow_search` and counts
all qualifying runs. It searches fixed bands one to four cells wide for
two to ten consecutive windows with at least 6 dB of temporal excess and
3 dB of contrast. This can surface a burst inside a wider component.

`slice-events capture.sc16q11 --events events.json --output slices` accepts
captures up to 200 million samples. It checks capture metadata and verifies
the analyzed bytes against the event report's prefix digest.
It writes full-band IQ and replay sidecars for padded, ten-sample-aligned
ranges. Set context with `--pre-roll-samples` and `--post-roll-samples`.
`--merge-gap-samples` joins ranges across gaps up to that size (default zero).
`--coalesce-to-limit` also joins the smallest remaining gaps until the plan
meets `--max-slices`.
Gap samples count toward `--max-total-samples`. That limit and `--max-slices`
apply after merging, before publication.
`slices.json` records source offsets, omitted events and the clipped alignment
tail. The complete private directory is published together without replacement.

Use `probe-waveform` on a saved 20 MSps clip to inspect phase-order and
binary-FSK-like evidence. Supply the clip-local interval, tuning in hertz and
target band center. The interval needs 400 samples of saved context on each
side. The report binds the clip SHA-256 and records spectral-line and
frequency-plateau measurements. Hints describe candidate modulation only.
Supply `--modulation` and `--symbol-rate-hz` to request unframed BPSK, QPSK
or binary FSK symbols. The report requires consistent transitions at the
supplied rate and leaves constellation rotation or bit polarity unresolved.
Use `--search-symbol-rate` to estimate rates from 8 to 200 ksym/s. An
optional `--modulation` restricts the search. Ambiguous or weak clock
evidence yields a report without symbol decisions. Repeated data can
support a lower observable rate.

Use `probe-bursts` with the saved IQ's `--center-hz` and band bounds
`--lower-hz` and `--upper-hz`. It reads up to 20 million samples and reports
power burst intervals on a 51.2 µs grid. Supply `--baseline-samples` for a
quiet prefix or omit it to use the median power of the complete windows.
Repeat `--also-band-hz LOWER:UPPER` for up to seven disjoint companion bands.
The schema 2 receipt gives each band its own threshold bitmap. The first search
window occupies the low bit of the first hex-encoded byte.

Use `probe-ofdm INPUT --start-sample FIRST --end-sample END --output REPORT`
on original-rate 20 MSps IQ. It checks eight-symbol runs for coherent
cyclic prefixes at a 64-sample useful interval and prefix lengths of 8 or 16.
Use `--useful-samples 256` to test prefix lengths of 16, 32 or 64 over
an interval of at least 2,752 samples.
The report binds the clip SHA-256 and records a qualified geometry or an
abstention. A qualified result describes waveform structure and timing.

The native tool can also produce a conventional PSD plot from the IQ sidecar:

```sh
target/release/bladerf-lab analyze captures/observatory/wideband.sc16q11 --output artifacts/observatory-psd.png
```
