# Broadcast FM and RDS

## Decode broadcast FM metadata

`identify iq rds` replays one station from 20 MSps little-endian SC16 Q11 IQ.
Use the actual acquisition center from the capture sidecar and allow 100 kHz
on either side of the station inside the central 80% of the capture.

```sh
target/release/rf-observatory identify iq rds captures/fm.sc16q11 \
  --center-hz 98500000 --channel-hz 98700000 --output artifacts/rds.json
```

The command decodes the 57 kHz RDS data stream before audio filtering. Each
retained group contains four checkword-validated data words. The first word
is the programme identification code. The report assembles complete Programme
Service and RadioText fields with exact text bytes and a rendering for its
supported basic-character subset. See [IEC 62106-1:2018](https://webstore.iec.ch/en/publication/60236)
and [IEC 62106-2:2021](https://webstore.iec.ch/en/publication/66725).

The source may contain up to 200 million samples. `--max-samples` selects
a prefix, and the report hashes that prefix and retains up to 512 groups.
Decision indices are on the original IQ grid and include receiver processing
delay. Short dwells can contain validated groups before enough segments arrive
to assemble text. The report is written privately to a new file.

### Decode FM stations across a sweep

```sh
target/release/rf-observatory identify series rds captures/observatory-series \
  --channel-hz 93300000 --channel-hz 94500000 --output artifacts/rds-sweep.json
```

Select up to 32 stations by center frequency. Use `identify sweep` for one
completed sweep or pass. Each station needs the same 100 kHz margin as
standalone replay and a prefix at least as long as a nominal RDS group.
The report records covered, short and replayed dwells by station.

Use `--raster-hz 88100000:107900000:200000` to try every station center on
that grid. The first and last frequencies are inclusive. The positive step
must land exactly on the last frequency, with at most 512 candidates.
Use `--rds-raster-hz` with `identify sweep combined` and its `--plan-only` option
to preview the budget. Profiles accept the same grid as the string
`rds_raster_hz` in place of `rds_channel_hz`.

Each eligible IQ prefix is read and hashed once. The command charges the
selected samples once per eligible station against `--max-total-station-samples`.
Framing and text assembly start fresh for each dwell. The report keeps up to
512 groups per station in each dwell and 4,096 across the capture. Text uses
the retained groups, and counts include later validated groups.

## Select several FM stations

Use known station frequencies or investigate the spectrum candidates. The
following frequencies are an example configuration:

```sh
target/release/rf-observatory receive captures/observatory/wideband.sc16q11 --center-mhz 98 --stations 92,96,100,104 --max-samples 10000000 --output artifacts/observatory-receivers
```

`capture` also accepts `--stations` to run reference reception after acquisition.
Select one through four distinct frequencies within the central 16 MHz of the
input window. This guard leaves room near the sampled-band edges; antenna and
analog-filter response still affect reception. The model uses a 32-bit phase
accumulator and a 256-entry Q1.15 sine table. Tuning words select the nearest
representable frequency and are recorded in the output request.

Each channel produces:

| File | Meaning |
| --- | --- |
| `channel-N.iq250.cs16` | Filtered 250 kSps little-endian complex signed-i16 IQ |
| `channel-N.wav` | Mono 50 kHz, signed 16-bit PCM audio |
| `receive.json` | Sample counts, clipping/low-power counters and model differences |
| `request.json` | Input context and selected frequencies for standalone replay |

The CIC output has gain 8000/8192 after its arithmetic shift. The following FIR
removes out-of-channel content before further decimation. The chain is not an
ideal brick-wall channel filter: oscillator quantization, CIC droop and alias
rejection limits remain. Strong nearby signals can affect a weak channel.
The reference report includes representative CIC response values and differences
between integer and floating arithmetic.

FM decoding assumes 75 kHz peak deviation, a 15 kHz audio low-pass, a 30 Hz DC
block and 75 microsecond deemphasis. It applies fixed audio scaling, with no
capture-dependent normalization. Silence, noise or an incorrect tuning can
produce audio without establishing a valid broadcast. Stereo and RDS are not
implemented. Filter startup transients remain in the files; the source records
the individual filter delays.

Reference reception is synchronous and bounded by `--max-samples` and
`--timeout`. It does not claim sustained real-time host throughput. The stored
IQ permits replay without another RF observation.

## Deterministic four-channel demonstration

Generate four independent analytic FM carriers without opening a radio:

```sh
target/release/rf-observatory fixture --duration 0.1 --output artifacts/observatory-fixture
target/release/rf-observatory receive artifacts/observatory-fixture/synthetic.sc16q11 --center-mhz 98 --stations 92,96,100,104 --max-samples 2000000 --output artifacts/observatory-fixture-receivers
```

The carriers contain 500, 1000, 1500 and 2000 Hz audio respectively.
`fixture.json` records the analytic waveform definition and its SHA-256.
This is a controlled software input, separate from a recorded RF signal.
