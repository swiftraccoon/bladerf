# Plan, capture and measure sweeps

## Sweep a frequency range

Preview a sweep over a half-open range with integer hertz endpoints. The
planner accepts endpoints from 70 MHz through 6 GHz and reports the tuning
centers and raw IQ budget as JSON. `--plan-only` runs without the native
acquisition tool or a radio and creates no output directory.

```sh
target/release/rf-observatory sweep \
  --lower-hz 902000000 --upper-hz 928000000 --plan-only
```

Use the stock hosted image for live reception. Select the antenna-fed receive
connector with `--antenna 1` or `--antenna 2`. Build both tools from the same
checkout. The sweep uses the `capture-sweep` command in the RX-only
`bladerf-lab` adapter. Use `--receiver PATH` to select its executable and
`--gain` to set the manual gain in dB (default 40).

```sh
target/release/rf-observatory sweep \
  --lower-hz 902000000 --upper-hz 928000000 \
  --antenna 1 --output captures/observatory-sweep
```

The planner overlaps tunes so each center guard is covered by another usable
interval where needed. It uses the central ±8 MHz of each tune, excludes the
±100 kHz DC guard, and allows for tuning readback error. Choose endpoints
suited to the receive path in use. The adapter keeps one device open and uses a
fresh receive stream for each sequential dwell. There are gaps between dwells.
Each spectrum summarizes a bounded set of FFT windows that can be sparse. Use
independent decoder evidence to identify protocols.

The default dwell of 40 ms records 3,200,000 raw IQ bytes per tune. Adjust
`--dwell-ms` and check the plan against `--max-iq-bytes` (default 1 GiB).
Logs and reports use additional space. A live sweep creates a fresh directory,
writes `plan.json`, and checks available filesystem space before acquisition.
`acquisition-request.json` records the requested port, gain, and sample count.
`acquisition.log` contains the native output for the entire session. Each
completed tune directory, such as `tune-0001`, contains IQ, validated capture
metadata, and `spectrum.json`. A receiver error preserves completed captures
for validation and analysis. A lack of progress for the dwell duration plus
20 seconds requests receiver shutdown. An interruption preserves evidence
already on disk.
The terminal `sweep.json` is published after every planned tune has been
validated and the observed bands cover the request. If omitted, the output path
defaults under `captures/rf-observatory/`.

Use `--spectrum-output summary` to keep the same sparse window counts and
activity regions in `sweep.json` while omitting the detailed `spectrum.json`
files. Use `--spectrum-output skip` to finish after IQ length and metadata
validation. The receipt records the selected mode and omits spectrum window
counts and activity regions in `skip` mode. IQ and capture metadata remain
available for `triage-sweep`, `triage-series` and `identify-sweep`. The default
`full` mode writes the detailed spectrum at each tune.

The schema-1 plan lists the requested centers and detector geometry. The
schema-1 completion receipt lists the readback centers, observed frequency
bands, and activity regions at each tune. Compare activity against that tune's
own baseline. Overlapping tunes can report the same region separately. The
receipt reports elapsed times for native acquisition, including receiver
startup and shutdown, and for host spectrum analysis.

Use `capture_cadence` in `sweep.json` to compare nominal saved IQ time with
acquisition wall time. Current native adapters write `acquisition-timing.json`
with monotonic host offsets for each dwell. The terminal receipt binds its
SHA-256 and summarizes device setup, dwell phases, and spacing between host
read starts. Older adapters can supply IQ without these phase measurements.
Nominal IQ time comes from the saved sample count and rate. Host timings
describe work around each dwell and carry no first-sample hardware time.

Use [Digital Monitor](../../digital-monitor/docs/guide.md#identify-channels-in-a-saved-sweep)
to replay supported channels from a completed sweep and identify signals by
validated frame evidence.

### Verify sample continuity within dwells

Add `--check-continuity` to a sweep on Linux GNU with RX1 and FPGA version
0.16.0. Use the native receiver built from this checkout. Each dwell checks
device timestamps at 20 MSps and reads past the saved endpoint to verify its
last boundary. The IQ format and planned byte budget stay the same.

```sh
target/release/rf-observatory sweep --center-hz 907500000 --center-hz 922500000 \
  --dwell-ms 1000 --passes 2 --antenna 1 --check-continuity \
  --spectrum-output skip --output captures/observatory-checked
```

The terminal receipt requires valid timestamp evidence for every dwell.
A failed dwell leaves earlier completed captures available. The evidence uses
the device clock. It applies within each saved dwell, and `sweep-coverage`
reports the separate host read gaps between visits. The host read interval
includes the witness read.

### Revisit priority bands during a wide sweep

```sh
target/release/rf-observatory sweep --lower-hz 100000000 --upper-hz 500000000 \
  --dwell-ms 5 --priority-band 144375000:144405000:250 \
  --revisit-every 16 --plan-only
```

Repeat `--priority-band LOWER_HZ:UPPER_HZ[:MS]` to specify up to 32 bands.
Omit `MS` to use `--dwell-ms`. The planner packs compatible priority bands
into guarded tunings and inserts those visits before each group of at most
`--revisit-every` background visits. Priority bands can lie outside the
background range. The range retains its planned frequency coverage in each
pass. A shared center uses the longer dwell requirement.

The preview lists the full order in `visit_centers_hz` and charges every visit
against the IQ budget and the 500-visit limit per pass. Replacing `--plan-only`
with live capture options records that order. Shorter groups visit priority
bands more often and add acquisition time and IQ. Use `sweep-coverage` with
explicit band bounds and a minimum dwell to measure the resulting gaps.
For [Digital Monitor](../../digital-monitor/docs/guide.md#identify-channels-in-a-saved-sweep),
use `--channel-scope eligible` to consider channels outside the background
range and `--all-visits` to replay each eligible saved dwell. Pass `--series`
with the captures root to include every completed pass.

### Sweep selected bands

```sh
target/release/rf-observatory sweep \
  --band 906750000:907000000:6000 --band 908500000:909000000 \
  --dwell-ms 100 --plan-only
```

Repeat `--band LOWER_HZ:UPPER_HZ[:MS]` for up to 32 half-open bands. Omit `MS`
to use `--dwell-ms`. Each pass gives a band at least its requested time in
one dwell. The planner handles longer requests first and can share that dwell
with shorter requests. Repeated bounds use the longest requested duration.
Each complete band must fit on one side of a tune's center guard with room
for readback error. A band wider than 7,899,980 Hz is too wide for this mode.
Use `--lower-hz` and `--upper-hz` to survey a wider range across tunings.

Replace `--plan-only` with the antenna and output options to record the plan.
`plan.json` and each `sweep.json` record the requested bands separately from
the tuning centers. Band durations that differ from `--dwell-ms` appear in
`requested_band_dwells`. A pass receipt requires each band to meet its
coverage and duration at the observed center. Use `sweep-coverage` to measure
the saved listening time for those bands. [Digital Monitor replay](../../digital-monitor/docs/guide.md#identify-channels-in-a-saved-sweep)
selects in-band channel centers from qualifying visits at the observed tuner
frequency.

### Capture from a signal profile

Save decoder selections in a JSON file such as `signals.json`:

```json
{
  "schema_version": 1,
  "aprs_channel_hz": [144390000],
  "adsb": true,
  "ook_channel_hz": 433920000,
  "wh51_channel_hz": 915000000,
  "ws90_channel_hz": 915000000,
  "tpms_channel_hz": 315000000,
  "lte_range_hz": "744000000:758000000",
  "lte_pbch": true
}
```

```sh
target/release/rf-observatory sweep --signal-profile signals.json --plan-only
target/release/rf-observatory identify sweep combined captures/signals \
  --signal-profile signals.json --share-iq --plan-only
```

For full-band LTE decoding, add `"lte_full_bandwidth": true` alongside
`lte_range_hz` and the requested decoders. The planner fits all 100 resource
blocks of a 20 MHz LTE channel in at least one dwell for each requested carrier.
Replay checks each carrier only in dwells with that coverage. A wider raster
can require additional tunings. Include `--replay` in a plan-only run to check
both capture storage and decoder work limits.

Use replay option names with underscores. Repeatable selections
(`aprs_channel_hz`, `lora_profile`, `lora_packet_profile`, `nr_profile`, `nr_scs_khz`,
`rds_channel_hz`, `morse_profile`) are arrays. A profile selects the NR
raster with an explicit `nr_raster_hz` range and an RDS station grid with
`rds_raster_hz` in `LOWER:UPPER:STEP` form. The capture planner chooses
guarded tunings and raises dwell times to the selected decoders' minimum
input extents. Increase `--dwell-ms` for signals that repeat less often.
Capture and replay receipts record the profile file's SHA-256.
`ook_channel_hz` selects one channel for the supported OOK sensor formats.
The planner reserves at least 60 ms to fit a nominal Atlas frame with the
lightning extension. Use longer visits to observe periodic sensors.

Specify the antenna, gain, pass count and IQ budget on the sweep command
as needed. Replace `--plan-only` with `--antenna` and `--output` to capture.
The profile replaces the frequency selectors on `sweep` and
the analyzer selectors on `identify sweep combined`. Profile paths are relative to
the invocation directory. Use `identify series combined` when replaying a repeated sweep.

Add `--replay` to the sweep to run both stages in one command:

```sh
target/release/rf-observatory sweep --signal-profile signals.json \
  --replay --antenna 1 --output captures/signals
```

Preview with `--plan-only` to see capture bytes and the maximum decoder work
across accepted tuning readbacks. The same replay budget flags apply as on
`identify sweep combined`. The command uses the loaded profile for both stages and
shares overlapping IQ reads during replay. The inline analyzers write
`replay.json` after the completed capture is published. A replay error
leaves that capture available for offline replay.

On RX1, a live sweep with `--replay` publishes `receiver-released.json`
when the native acquisition process exits successfully. Another acquisition
can start while this sweep verifies and decodes its saved files.

Use `lora_packet_profile` entries such as `"906875000:250000:11:43"`
to plan dwells for LoRa packet decoding. The planner allows room for the
acquisition symbols and explicit header. Set a longer `--dwell-ms` for
the full packets and listening time you need. With `--replay`, preview
reports packet attempts, source IQ reads, buffered IQ memory, and peak
temporary space.
`--lora-max-attempts` sets the worker attempt limit, and `--lora-worker`
selects the executable admitted before capture. After capture, the packet
decoder publishes the verified reports under `lora-packets/`. The other
selected analyzers then write `replay.json`.

### Repeat a sweep

Add `--passes N` to revisit the same centers on one open receiver. The series
uses the same ordered centers and dwell settings every pass, with a fresh
stream for each dwell. It accepts up to 16 passes and 2,000 total dwells.
`--plan-only` previews the aggregate IQ budget, which `--max-iq-bytes` limits.

```sh
target/release/rf-observatory sweep \
  --lower-hz 2400000000 --upper-hz 2483500000 --dwell-ms 40 \
  --passes 3 --antenna 1 --output captures/observatory-series
```

Each completed pass has its own `sweep.json` under `pass-0001`, `pass-0002`,
and so on. Point `triage-sweep` and `identify-sweep` at those directories.
The root `sweep-series.json` binds the pass receipts and shared timing file.
Its `same_center_revisit_ns` summarizes spacing between consecutive host reads
at each center, including priority visits within a pass. Per-pass acquisition
times run from the first tune to the last IQ publication. Per-pass elapsed time
adds that span and the pass's host analysis time. Receiver setup and close
are series costs.
A failed batch preserves closed IQ and earlier validated pass receipts. Pass
receipts include acquisition spans when shared timing validates. The series
receipt requires all passes and the shared timing to succeed.

### Measure listening time by band

```sh
target/release/rf-observatory sweep-coverage captures/observatory-series \
  --series --band 2401000000:2403000000 --band 2425500000:2427500000 \
  --min-dwell-ms 40 --output artifacts/listening-time.json
```

Provide up to 32 half-open frequency bands in `LOWER_HZ:UPPER_HZ` form. Set
the bounds to include the bandwidth and guard your decoder needs. For a sweep
planned with `--band`, omit the band arguments to measure those recorded in
the sweep. Omit `--series` for a single sweep or pass. A dwell contributes
when one usable span from its actual tuning contains the entire band. The
spans are within 8 MHz of the observed center and exclude the 100 kHz on
either side of it.
For example, a 20 MHz band has zero eligible dwells in this report even if
several adjacent tunings span it in aggregate.

The report counts covered dwells and passes and gives the total and longest
saved durations in nanoseconds. `--min-dwell-ms` selects the dwells counted
as qualifying, so short visits still appear in the coverage totals. Durations
use the validated sample counts at the nominal 20 MSps. If the receipt binds
native timing, `host_read_window` gives the first read start and last read end
as offsets from native session start. Each band reports leading, trailing and
longest gaps in that window for all covering reads and for qualifying reads.
With no reads in a selection, its longest gap is the entire window and the
leading and trailing fields are omitted. `longest_host_read_gap_ns` measures
the longest gap between covering reads. `sample_continuity_checked` appears
when the completed sweep carries validated device timestamps for every dwell.

Within each covered or qualifying selection, `between_count` counts the gaps
from the end of one selected host read to the start of the next. This excludes
the leading and trailing gaps and includes consecutive reads with zero gap.
With at least one gap, `between_p50_ns` and `between_p95_ns` report the
median and 95th percentile in nanoseconds. Both use the nearest-rank convention
with one-based rank `ceil(percentile × count / 100)`, so the median of an even
number of gaps is the lower middle observation. Zero or one selected read
gives a zero gap count and no percentiles.

Use `--frequency-map` in place of `--band` to measure a whole frequency
range, including regions with no covering dwells.

```sh
target/release/rf-observatory sweep-coverage captures/observatory-series \
  --series --frequency-map --min-dwell-ms 40 --output artifacts/coverage-map.json
```

The map defaults to the sweep's recorded contiguous range, including the
background range of a priority sweep. Pass `--range-hz LOWER:UPPER` for an
explicit half-open range in hertz. Targeted sweeps require this range.
`frequency_map` reports how many hertz had any covering or qualifying dwell
and provides the listening-time fields for each region. Region boundaries
come from the guarded spans of the actual readbacks. This measures coverage
at each frequency. A decoder needs its whole signal band in the same dwell,
and host-read gaps describe acquisition timing.

For known transmissions and negative controls, compare decoder recoveries with
the [receiver scorecard](scorecard.md).

### Compare activity between passes

```sh
target/release/rf-observatory triage-series \
  --series-directory captures/observatory-series \
  --output-directory artifacts/observatory-series-triage
```

The report compares corresponding tuning centers across all passes using the
same bounded prefix of saved IQ. It groups observations on a common 100 kHz
grid and counts each pass once per cell. Mean-power rows track cells at least
6 dB above their frequency baseline. Narrow rows track short adjacent-contrast
bursts. Narrow rows retain the actual frequency and sample bounds of the
selected burst in each contributing dwell. Neighboring rows can share a
source interval. For a sequential sweep, a nominal cell at the edge of the
requested range can extend beyond that range.

By default at least two passes must support a band. Use `--min-passes` to
require more. `--max-bands` limits reported rows per detector, and detector and
report omissions are recorded. Narrow support comes from retained detector
candidates. `--max-samples-per-tune` and `--max-total-samples`
bound the scan. `series-triage.json` records each pass receipt hash, actual
tuning, and analyzed IQ prefix hash. Separate tuning centers remain separate
observations. The rows describe recurring power evidence within the sampled
windows. Protocol identity requires decoder evidence.

Add `--time-slices` to sample across each long dwell. Each pass still
contributes at most one vote per cell. The schema-2 series report uses the
same interval geometry and hashes as [distributed sweep triage](replay.md#distribute-analysis-across-a-dwell).
With [overlapping event windows](replay.md#overlap-event-windows), schema 3 records
the event stride for narrow witnesses.

Add `--max-activity-per-dwell 8` to write `activity.json` alongside
`series-triage.json`. It exposes one-off events and activity spread over
several cells using the same FFT windows and IQ reads. Each dwell keeps up
to the requested number (1–16) of transient events and mean-power regions,
ranked separately by peak excess over their detector baselines.

Transient rows give connected event bounds. Each mean-power row groups
neighboring cells and records the full analyzed interval used for the
average, which can include brief strong signals. Both use half-open bounds
in absolute hertz and original dwell samples. In a sequential sweep, retained
rows intersect the requested range. The report counts all transient candidates,
detector omissions, and eligible rows before the output cap. The sibling
report hash identifies the analyzed intervals and IQ digests. The command
writes relative power measurements without copying IQ.

### Capture selected centers

Pass a [Digital Monitor follow-up plan](../../digital-monitor/docs/guide.md#plan-a-sweep-follow-up)
to capture the requested center frequencies with one dwell per distinct center.
Add `--plan-only` to check the IQ budget before opening the receiver.

```sh
target/release/rf-observatory sweep --follow-up-plan artifacts/follow-up.json \
  --antenna 1 --output captures/observatory-follow-up
```

To choose the centers by hand, repeat `--center-hz HZ` in place of
`--follow-up-plan`. The `--dwell-ms` and `--max-iq-bytes` options apply to both
forms. Each planned tune must complete and pass readback validation. The
resulting schema-1 `sweep.json` uses operation `targeted_rf_sweep` and records
the requested and actual centers for each dwell. Its frequency bounds describe
the span of the requested centers, and its activity regions use each dwell's
observed sidebands. Gaps between tunes can remain. For an
imported plan, `plan.json` records both the source sweep receipt digest and
the follow-up plan digest.

With explicit centers, repeat `--dwell-at CENTER_HZ:MS` to give selected
channels a different listening time. Each override must name one of those
centers. The default and overrides support 1 through 10,000 ms. A repeated
sweep uses the same durations on every pass.

```sh
target/release/rf-observatory sweep --center-hz 909500000 --center-hz 1092000000 \
  --dwell-ms 100 --dwell-at 1092000000:3000 --passes 2 --plan-only
```

The preview charges the exact total IQ bytes across all passes. In a
completed sweep, a tune's `dwell_ms` takes precedence over the default
`dwell_ms` in the same receipt. `sweep-coverage` measures saved time from
each validated IQ extent. Longer dwells also increase the wait before the
receiver returns to other centers.
