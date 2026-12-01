# Score a saved decoder replay

Use a controlled transmitter schedule or a synthetic waveform generator to label
known transmissions and silent intervals independently of the decoder. Each
scorecard measures one protocol on one channel in a completed sweep or series.

```sh
rf-observatory identify sweep combined captures/test --ais-channel-hz 161975000 \
  --output reports/replay.json
rf-observatory sweep-scorecard captures/test --reference references/ais.json \
  --replay reports/replay.json --output reports/scorecard.json
```

For a repeated capture, use `identify series combined` and pass `--series` to
`sweep-scorecard`. The reference names the capture receipt's SHA-256, a 1-based
pass number and a tune directory from that pass. Sample indices count original
20 MSps complex samples from the start of that dwell. Each interval includes
its first sample and excludes its end. Choose disjoint windows, each containing
one known transmission or an independently established absence of that protocol.

```json
{
  "schema_version": 1,
  "source_capture_sha256": "<SHA-256 of sweep.json or sweep-series.json>",
  "protocol": "ais",
  "channel_frequency_hz": 161975000,
  "windows": [
    {
      "pass_index": 1,
      "tune_directory": "tune-0001",
      "span": {"first_input_sample": 0, "end_input_sample_exclusive": 800000},
      "expectation": {"kind": "transmission", "identifier": "012345678"}
    },
    {
      "pass_index": 1,
      "tune_directory": "tune-0001",
      "span": {"first_input_sample": 800000, "end_input_sample_exclusive": 1600000},
      "expectation": {"kind": "negative"}
    }
  ]
}
```

| Protocol | Reference identifier matched against the decoder |
| --- | --- |
| `ais` | Nine decimal digits of MMSI, as a string including leading zeros |
| `dmr` | Numeric source ID from voice link control |
| `dect` | Ten lowercase hexadecimal digits of RFPI |
| `halow` | Six colon-separated lowercase hexadecimal BSSID octets |
| `scm`, `scm_plus` | Numeric endpoint ID in the selected wire format |
| `uat` | Full validated basic or long codeword in lowercase hexadecimal |

**Coverage** divides reference transmissions inside the channel's usable RF
passband by all labeled transmissions. **Conditional recovery** divides
recovered transmissions by recovered plus missed transmissions. A recovery
requires a complete, matching frame within its reference window. Windows
outside the guarded passband are uncovered. Unselected decoders, too-short
dwells and windows extending past the replay prefix are skipped. Incomplete
frame retention or a frame crossing a window boundary can leave the result
unknown. Each window records its disposition.

**False identifications per monitored negative receiver-hour** counts validated
frame occurrences in fully scored negative windows and divides by the sum of
those windows' samples converted to hours. Repeated frame occurrences count
separately. A zero denominator produces JSON `null`. Long retune gaps, other
channels and unscored negative windows contribute zero exposure.

The output binds both input documents by SHA-256. The scorer verifies each
referenced decoder prefix against its original IQ digest once, up to
`--max-verify-samples` (200 million samples by default). Reference input accepts
up to 4,096 windows and 1 MiB. Combined replay input accepts up to 16 MiB.
The result characterizes the supplied reference windows. Absolute RF sensitivity
requires a calibrated source level and path loss. Estimating transmissions lost
between dwells requires an independently synchronized time reference.
