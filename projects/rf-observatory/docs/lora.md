# LoRa packet replay

## Probe a LoRa channel

Use `probe-lora` to check a known channel, bandwidth and spreading factor in
saved SC16 Q11 IQ. It accepts 2, 4 and 20 MSps input rates, 125, 250 and
500 kHz channel bandwidths, and spreading factors 7 through 12. Supply the
actual center and rate from the acquisition sidecar. The channel and its
bandwidth must fit inside the central 80% of the sampled band.

```sh
target/release/rf-observatory probe-lora captures/lora.sc16q11 \
  --center-hz 907812500 --channel-hz 906875000 --sample-rate-hz 4000000 \
  --bandwidth-hz 250000 --spreading-factor 11 --output artifacts/lora.json
```

The example checks the US Long Fast channel from the [Meshtastic radio settings](https://meshtastic.org/docs/overview/radio-settings/).
Use longer capture intervals to span a preamble and its delimiter.

The detector tests consecutive symbol-length windows for five concentrated
upchirps within one dechirped bin, followed within five windows by a
concentrated downchirp. The peak bin must have at least 24 times the mean
bin power. The downchirp also needs twice the upchirp score in the delimiter
window. This evidence identifies LoRa-like chirp structure. Packet and
application identity require separate decoding and validation.

The report records the analyzed IQ hash, whether the prefix was long enough
for the search, and up to 1,024 candidates. Window indices start at zero on
the analyzed prefix's output grid. Multiply them by `source_samples_per_window`
to relate them to the input grid and account for the reported filter delay.
The indices describe detector windows and the dechirped bins depend on
timing and frequency offset. They provide evidence for selecting a replay
interval. `--max-samples` limits the analyzed prefix.

### Probe LoRa profiles across a sweep

```sh
target/release/rf-observatory probe-lora-sweep captures/observatory-series \
  --series --profile 906875000:250000:11 --profile 908750000:500000:11 \
  --max-total-profile-samples 400000000 --output artifacts/lora-sweep.json
```

Omit `--series` for a single completed sweep or pass. Supply up to 32 distinct
profiles as `CENTER_HZ:BANDWIDTH_HZ:SF`. The actual tuning readback must cover
the full channel inside the central 80% of the 20 MSps capture. A prefix needs
at least six complete detector windows for its profile. The report lists
covered and short dwells and gives saved and replayed time by profile.

Each eligible IQ prefix is read and hashed once. Profiles with the same
channel center and bandwidth share a channelizer. Each spreading factor
runs its own detector. `--max-samples-per-dwell` caps the prefix. The total
budget charges the selected samples once per eligible profile before replay.
The report retains up to 1,024 preamble records across the capture.

### Decode LoRa packets

Build the [LoRa file worker](../../../tools/bladerf-lora-worker/README.md)
and select the target channel, bandwidth, spreading factor and sync word.
The sync word argument is a decimal byte. The example uses 43 for Meshtastic.

```sh
target/release/rf-observatory decode-lora captures/lora.sc16q11 \
  --center-hz 907812500 --channel-hz 906875000 --sample-rate-hz 4000000 \
  --bandwidth-hz 250000 --spreading-factor 11 --sync-word 43 \
  --output artifacts/lora-decode
```

The input file can contain up to 200 million original-rate samples. Decode
analyzes the full file by default. Use `--start-sample` and `--max-samples` to
select an interval with the complete packet. The temporary channelized IQ file
uses eight bytes per sample at four times the selected bandwidth. The worker
reads it in blocks while preserving decoder state, and checks explicit
headers, sync symbols and payload CRCs. The command removes the temporary file
before publishing results.

A Blackman FIR prefilter suppresses aliases when packet replay downsamples
to the intermediate rate. The recorded delay includes each filter stage.

`decode.json` binds the original IQ interval, channelized bytes, worker
executable and `worker.json` by SHA-256. The observatory checks the worker
receipt's geometry, counts, sync symbols, and CRC of each retained payload.
Synchronization indices are relative to the translated input. Use the
recorded filter delay and decimation factor to relate them to original IQ.
The report contains RF packet payload bytes. Store the output privately.
Use `--timeout-seconds` to bound worker execution and `--max-frames` to bound
retention. Failures before publication discard the staged outputs.

### Decode LoRa profiles across a sweep

```sh
target/release/rf-observatory decode-lora-sweep captures/observatory-series \
  --series --profile 906875000:250000:11:43 --profile 908750000:500000:11:43 \
  --max-total-profile-samples 400000000 --output artifacts/lora-packets
```

Supply up to 32 distinct profiles as `CENTER_HZ:BANDWIDTH_HZ:SF:SYNC`. Omit
`--series` for one completed sweep or pass. Each eligible profile is replayed
from the selected dwell prefix. The report distinguishes uncovered and short
dwells. Eligibility includes room for the expected channel and a minimum of
17 nominal symbol periods. The complete packet can take longer. Set
`lora_packet_dwell_ms` in a signal profile to reserve a longer dwell on packet
channels. It accepts 1 through 10,000 ms. Longer protocol minimums still apply.

The command checks its total sample and attempt budgets before reading IQ
payloads. Use `--plan-only` in place of `--output` to preview eligible
attempts, channelizations, and source IQ reads using capture metadata.
`max_buffered_iq_bytes` describes the shared input in memory.
`peak_temporary_iq_bytes` describes the translated IQ on disk.

For saved captures, `decode-lora-sweep --signal-profile signals.json`
selects the file's LoRa packet profiles and records its SHA-256. Use this
command for the packet stage of a saved profile replay.

In each dwell, profiles with the same channel and bandwidth share one
translation of the saved IQ. Dwells that need multiple translations share
up to 40 MB of source IQ in memory. Longer dwells stream the remaining
samples for each translation. Replay stages one translated IQ file at a
time. Each profile gets its own worker attempt and retains its verified
`decode.json` and `worker.json`. Replay removes the translated IQ after
the profiles finish. `decode-sweep.json` binds attempts to their source
dwells and records counts after per-attempt retention limits. The new
private directory is published after verification.

### Identify Meshtastic packet origins

Add `--meshtastic` to `decode-lora` or `decode-lora-sweep` to interpret
clear headers in retained sync-43 packets. For profile-driven capture and
replay, set `"lora_meshtastic": true` alongside the `lora_packet_profile`
array. Mixed sweep profiles share the same channelization where eligible.

The `meshtastic` section of `decode.json` lists compatible headers and counts
incompatible retained frames. Each observation references a zero-based
`worker_record_index` and keeps the worker's translated sample index. The
origin NodeID and packet ID remain the same when a packet is relayed. The
relay and next-hop fields are one-byte hints and can be null. Read
`meshtastic_headers` in the sweep receipt for the count across attempts.
It counts receptions, including repeats, within worker retention limits.

LoRa CRC confirms frame integrity. Compare the reported origin ID with a
known node and a timed transmission to attribute a compatible header.
The [Meshtastic wire layout](https://meshtastic.org/docs/overview/mesh-algo/#layer-1-unreliable-zero-hop-messaging)
defines the fields.

### Identify LoRaWAN join requests

Use `--lorawan-join --sync-word 52` with `decode-lora`. For `decode-lora-sweep`,
use `--lorawan-join` and profiles ending in `:52`. For capture and replay
from a signal profile, set `"lorawan_join": true` and list the configured
device's uplink channels with decimal sync word **52** (`0x34`).
The following nine-profile example covers US915 subband 2 at DR0 (SF10,
125 kHz) and its DR4 uplink (SF8, 500 kHz).

```json
{
  "schema_version": 1,
  "lorawan_join": true,
  "lora_packet_profile": [
    "903900000:125000:10:52", "904100000:125000:10:52",
    "904300000:125000:10:52", "904500000:125000:10:52",
    "904700000:125000:10:52", "904900000:125000:10:52",
    "905100000:125000:10:52", "905300000:125000:10:52",
    "904600000:500000:8:52"
  ]
}
```

Save the profile as `joins.json` and preview the capture and replay budgets.
Profile-driven capture reserves time for a nominal complete join frame. A
one-second dwell gives more opportunity for a timed join on a participating
device. The complete US915 join channel set exceeds the 32-profile limit.

```sh
target/release/rf-observatory sweep --signal-profile joins.json \
  --dwell-ms 1000 --replay --plan-only
```

`decode.json` records compatible retained join requests under `lorawan_join`.
Each record carries the zero-based worker index and translated sample index,
`dev_eui` and `join_eui` as 16-digit hex strings, `dev_nonce`, and wire-order
`mic_hex`. The LoRa payload CRC is verified. The Join Server verifies the
keyed MIC. Compare the reported DevEUI with the configured device and an
accepted join in the network log to corroborate attribution.
The sweep receipt's `lorawan_join_requests` counts retained receptions,
including repeats. [LoRaWAN link layer §6.2.5](https://lora-alliance.org/wp-content/uploads/2021/11/LoRaWAN-Link-Layer-Specification-v1.0.4.pdf#page=45)
[US915 regional parameters §§3.5.2–3.5.3](https://resources.lora-alliance.org/technical-specifications/rp002-1-0-5-lorawan-regional-parameters)
