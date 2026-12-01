# Replay protocols and investigate activity

The source is the first argument after `identify`. For example, replace
`identify-adsb-sweep CAPTURE --series --output REPORT` with
`identify series adsb CAPTURE --output REPORT`. For one recording, use
`identify iq adsb` with its measured center and sample rate.

## Replay multiple protocols from a sweep

```sh
target/release/rf-observatory identify series combined captures/observatory-series \
  --aprs-channel-hz 144390000 --adsb --lora-profile 906875000:250000:11 \
  --lte-range-hz 744000000:758000000 --rds-channel-hz 93300000 \
  --morse-profile nfm:147555000:750:20 --ook-channel-hz 433920000 \
  --output artifacts/replay.json
```

Select at least one analyzer and use `identify sweep` for a single completed
sweep or pass. The report binds each selected result to the same capture
receipt. Each section has the same coverage and evidence fields as its
standalone command. The LoRa section reports preamble candidates for
packet-decoding follow-up.

The analyzers use their standalone budgets by default. Use
`--max-samples-per-dwell` to select a prefix across analyzers. LTE and NR cap
this value at their standalone maxima. Each analyzer consumes its own selected
IQ prefixes. `--max-total-samples` applies independently to APRS, ADS-B,
AIS, DMR, DECT, HaLow, SCM, SCM+, OOK, Efergy, WH51, WS90, TPMS and RS41.
`--max-total-profile-samples` applies independently to LoRa and Morse.
LTE and NR each use the channelized sample budget. RDS uses its station
sample budget.
All selected analyzers check their budgets before any IQ payload reads.
A failed analysis leaves the requested report path unpublished.

The replay report marks capture sources with `sample_continuity_checked`
when every saved dwell carries validated device timestamps.

Replace `--output` and its path with `--plan-only` to print the validated
plan as JSON. It reports eligible and short attempts, the units each
analyzer charges, and the total IQ bytes scheduled for replay. The byte
count includes reads by multiple analyzers of the same dwell. Preview uses
receipt and file metadata and reads no IQ payloads.

Add `--share-iq` to replay in dwell order. AIS, DMR, DECT, HaLow, SCM, SCM+, OOK
and Efergy process a prefix longer than 40 MB together in 64 KiB blocks when
two or more of their routes request the same prefix. The dedicated sweep
commands for AIS, DMR, DECT, HaLow, SCM and SCM+ also use this path. Other routes
can share up to 40 MB of a dwell's prefix and read their remaining samples
separately. Decoder budgets and prefix digests apply individually. The
preview and report give the source bytes read and the maximum buffered IQ
in `shared_iq`.

## Triage a saved sweep

`triage-sweep` reads a completed sequential or targeted sweep offline on
Linux with GNU libc. Run it from the workspace root and choose a fresh output
path.

```sh
target/release/rf-observatory triage-sweep \
  --sweep-directory captures/observatory-sweep \
  --output-directory artifacts/observatory-triage
```

The detector compares 100 kHz cells with their median power within each dwell
and groups neighboring hits at least 6 dB above that baseline. It uses the
inner ±8 MHz around the readback center, excluding the ±100 kHz center guard.
Sequential sweeps retain events that intersect the requested frequency range.
Targeted sweeps use both observed sidebands of each tune. The event search
favors transients and can miss activity present throughout a dwell.
At least three complete FFT windows are needed for a cell to cross the
threshold.

Analysis defaults to the first four million samples (200 ms) per tune and a
200 million-sample budget across the sweep. `--max-samples-per-tune` and
`--max-total-samples` can reduce these limits. Each tune receives an equal share
of the total budget and analysis ends at the last complete FFT window within
its limit. The report gives the analyzed extent and prefix digest per tune.

The default budget is eight clips. Connected events rank by peak excess over
each tune's baseline. Up to two slots go to a separate search for 100–400 kHz
bursts lasting two to ten FFT windows. The mean excess must reach 6 dB in
the target band and exceed each adjacent band's mean excess by at least 3 dB.
Candidates rank by the smaller of those two contrasts. This search can find
a narrow burst inside a wide event. Within a dwell, nearby narrow passes
with substantial overlap in frequency and time share a slot.

Use `--max-clips` to set the total limit from 1 to 32. `--narrow-clips` sets
the number of narrow slots within that limit, leaving at least one slot for
connected events. Unused slots go back to connected events. Set
`--narrow-clips 0` to use peak ranking alone.

Each clip preserves the original 20 MSps IQ at the tune's readback center.
A clip holds up to 245,760 samples (12.288 ms) including filter context.
Longer events are cropped around their strongest window. Each clip comes with
an SC16 Q11 sidecar for offline analysis. Schema 2 `triage.json` records the
detector, original event bounds, clip offsets, and hashes of the receipt,
acquisition sidecars, analyzed IQ prefixes, and clips.

Narrow events with enough filter context and separation from the tune center
also get phase-order and frequency-plateau measurements. The filter can include
nearby activity, so the hints apply to the measured passband. Frame validation
requires a decoder. A sweep gives distinct observations at each tune, with
time gaps between dwells.

### Distribute analysis across a dwell

Add `--time-slices 4` to spread the same sample budget over the dwell.
The default analyzes one prefix. A distributed scan uses evenly spaced
slices of complete FFT windows, including both ends when it can use more
than one slice. A fully covered dwell uses one contiguous interval. The
budget and available sample count can reduce the number of slices.

Each slice has its own detector baseline. Events and exported clips stay
within one analyzed interval, and the gaps are unexamined. Schema 3
records the original sample ranges and SHA-256 of each interval. Follow-up
planning validates that every candidate lies inside its recorded interval.

### Overlap event windows

Add `--overlap-events` to `triage-sweep` or `triage-series` to step
8,192-sample event windows by 4,096 samples. The extra windows can reveal
short bursts near FFT boundaries. An interval of `n` complete windows uses
`2n - 1` FFTs with overlap and keeps the same sample budget and digest.
The mean-power summary still uses nonoverlapping windows.

The two-to-ten-window narrow rule spans fewer samples with overlap, so
different bursts can qualify. The intermediate windows can also change
which connected events rank highest. The single-sweep schema-4 report
records the stride. Follow-up planning accepts either stride and checks
the recorded sample bounds.

Use `triage-series --both-event-strides` to keep both results from one
IQ read and FFT pass. It writes `series-triage.json` for the contiguous
stride and `series-triage-overlap.json` for the half-window stride.
`--max-activity-per-dwell` also writes `activity.json` and
`activity-overlap.json`. Each stride retains its own ranking and report
limits. Either recurrence report can drive a follow-up sweep.

### Revisit narrow candidates

Pass a `triage.json` receipt to `sweep` to revisit its measured narrow clips.
Preview the exact tuning centers and raw IQ budget before recording.

```sh
target/release/rf-observatory sweep --triage-report artifacts/observatory-triage/triage.json \
  --dwell-ms 200 --plan-only
```

For each candidate, the planner prefers centers 2 MHz below and above its
band midpoint. Both dwells keep the complete candidate band in a usable
sideband for the allowed readback error. Centers differ by at least 500 kHz
from each other and from the source readback. Near tuning limits, a pair may
use the same side. Candidates can reuse centers. The plan lists which clips
fit and rejects an empty plan or one above `--max-iq-bytes`.

Replace `--plan-only` with `--antenna 1 --output captures/triage-follow-up`
when RX1 carries the intended feed. `plan.json` maps clips to the requested
centers and preserves the triage and original sweep digests. The terminal
receipt records the observed centers and links to both source digests.
Compare activity at the same absolute RF frequency in the new dwells.
Band midpoints come from the detector grid and decoder evidence establishes
protocol identity.

### Revisit recurring bands

```sh
target/release/rf-observatory sweep \
  --series-triage-report artifacts/observatory-series-triage/series-triage.json \
  --dwell-ms 100 --passes 2 --plan-only
```

The planner uses the recurring narrow rows and covers their nominal cells
and recorded readback shifts. It pairs offset centers where possible and
reuses a dwell when the same centers cover multiple rows. The preview links
each pair to its original row, lists rows that could not be placed, and
shows the aggregate IQ budget. The plan and capture receipts carry the
report hash and its recorded source series hash.

To revisit both strides in one sweep, supply the contiguous report with
`--series-triage-report` and the matching half-window report with
`--overlap-series-triage-report`. Both must describe the same captured
series. Exact matches in the same source tune share a target and count
each supporting pass once. Targets can also share eligible offset dwells.
The plan records both report hashes and keeps the row references.

Paired source row numbers list the primary rows first and then the overlap
rows. The plan gives the primary row count and `overlap_source_row` keeps
the original row number from the second report.

Use the receive connector carrying the intended feed when running the plan
without `--plan-only`. Compare each band's evidence at both offsets and
across passes to check whether activity returns at the same RF frequency.

### Revisit selected activity

To revisit a one-off transient or mean-power region, use the activity report,
its exact companion triage report, and the completed source series.

```sh
target/release/rf-observatory sweep \
  --series-triage-report artifacts/observatory-series-triage/series-triage.json \
  --series-activity-report artifacts/observatory-series-triage/activity.json \
  --series-activity-source captures/observatory-series \
  --activity-target 1:2:transient:1 --dwell-ms 100 --passes 2 --plan-only
```

Select up to 32 rows. The pass, tune and row in `PASS:TUNE:KIND:ROW` start
at 1. Use `transient` or `mean-power` for the array to index. Match the
overlap activity report with its overlap triage report when using that
stride. Preview checks each selected analyzed IQ interval once and records
its digest. Every selected band must fit at both offset centers. The plan
and capture receipts carry all three source digests.

Replace `--plan-only` with the receive connector and an output directory to
record the new dwells. Compare those dwells with `triage-series` or
`triage-sweep`. The selected rows describe observed power and timing.

### Check saved follow-up dwells

```sh
target/release/rf-observatory analyze-follow-up \
  --capture-directory captures/observatory-follow-up \
  --series-triage-report artifacts/observatory-series-triage/series-triage.json \
  --output-directory artifacts/observatory-follow-up-analysis
```

Use the original triage report and the completed capture directory, including
its saved plan. For a paired capture, supply the same
`--overlap-series-triage-report` here. The command checks the plan and capture
lineage before reading IQ. It measures a fixed band alongside its lower and
upper flanks, the source band shifted to the same offset from the current
tuning center, and the mirror band. Targets sharing a dwell use the same FFT
pass, including overlapping controls.

An isolated run requires at least two consecutive 1,024-sample target
windows at least 6 dB above their median baseline, with all four controls
below their own thresholds throughout the run. The report marks unavailable
controls and records exact run offsets and analyzed IQ prefix hashes. Adjust
`--max-total-samples` and `--max-samples-per-dwell` to bound the inspected
prefixes. Isolation describes relative power in the recorded windows.

Add `--waveform-probes 32` to measure phase symmetry and binary FSK evidence
in up to 32 eligible runs. The command starts with one run per target and
prefers longer runs within each observation. A measurement needs at least
8,192 input samples and 400 context samples on each side within the analyzed
prefix. Long runs are measured around their midpoint within the clip limit.
Each probe records the original and measured sample ranges, the range and
SHA-256 of the IQ used including filter context, and the waveform evidence.
The report counts skips and records how many eligible runs exceeded the probe
limit. Measurements read the existing IQ and can abstain on modulation.
