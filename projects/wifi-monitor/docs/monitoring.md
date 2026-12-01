# Wi-Fi capture and monitoring

## Capture and inspect

Start with a short capture on one channel, selecting the connector carrying the
receive feed:

```sh
target/release/wifi-monitor capture --channel 1 --band 2g --antenna rx1 --gain 40 --duration 1 --output captures/wifi-session
```

The default engine is `crafter`. Acquisition records SC16 Q11 IQ through
`bladerf-lab` at **20,000,000 complex samples/s**, stops the receiver, then runs
the Rust decoder in a child process. The decoder converts the samples to its
signed CS8 representation with explicit scaling. Source IQ remains available
for later replay even when decoding fails or reaches its timeout.
Before replay, the wrapper checks the native sidecar's encoding, sample count,
receive settings and corresponding IQ file length against the request.

| Option | Default and meaning |
| --- | --- |
| `--engine` | `crafter`; choose `futuresdr` for the optional live legacy receiver |
| `--band` | `2g`; `5g` selects the 5 GHz channel namespace |
| `--channel` | Channel 1 for `2g`, 36 for `5g`; one channel is observed per capture |
| `--antenna` | `rx1`; select `rx1` or `rx2` to match the physical receive connector |
| `--gain` | 40 dB manual receiver gain; this is not measured signal strength |
| `--duration` | 1 second for `crafter`, 15 seconds for `futuresdr`; maximum 10 seconds of IQ or 300 seconds live |
| `--decode-timeout` | 120 seconds of wall time for the offline decoder |
| `--iq-limit-mib` | 256 MiB acquisition budget |

SC16 Q11 uses four bytes per complex sample: one second at 20 MSps is
80,000,000 bytes, about 76.3 MiB. A longer duration needs a matching IQ budget.
Acquisition startup, shutdown, replay and inspection add to elapsed time.
Increasing the buffer or duration does not establish continuous real-time
decoding. Check `capture --help` for the implemented ranges and engine-specific
options.

Use a fresh output directory for each operation. Inspect an existing capture
without opening the radio:

```sh
target/release/wifi-monitor inspect captures/wifi-session/candidates.pcap --output artifacts/wifi-inspect
```

The inspector accepts classic PCAP with raw IEEE 802.11 or radiotap records.
PCAPNG is unsupported. FCS presence must be described by the capture metadata;
unknown or absent FCS is distinct from an independently validated frame.

`packets.jsonl` includes `remote_id_basic_ids` in matching vendor information
elements from independently FCS-validated, complete, unprotected and
unfragmented Wi-Fi beacons. Each observation preserves the advertised ID type,
aircraft type, 20 ID bytes, protocol version and message counter alongside the
frame's BSSID and PCAP timestamp. The optional summary field
`remote_id_basic_id_observations` counts individual decoded Basic ID messages.
The identifiers are unauthenticated broadcast claims. See the
[Remote ID crate](../../../crates/bladerf-remote-id/README.md) for supported layouts.

## Survey selected channels

`survey` records one bounded snapshot per selected channel, sequentially, and
builds an inventory from the recovered frames:

```sh
target/release/wifi-monitor survey --channels 1,6,11 --band 2g --antenna rx1 --gain 40 --duration 1 --output captures/wifi-survey
```

Capture settings have the same meanings and engine-specific limits as for
`capture`. Channel lists contain at most 64 unique channels and are validated
before opening a radio. The default list is `1,6,11` for `2g` and `36,40,44,48`
for `5g`. Choose channels and an RF path appropriate for the experiment.

A survey does not observe all channels simultaneously. Receiver startup,
offline decoding, inspection and movement between channels leave unobserved
periods. The run records wall time separately from the bounded IQ sample
duration; neither frame counts nor the capture schedule establish channel
utilization or absence of other traffic.

## Inventory saved captures

`inventory` revalidates one or more PCAP files without opening a radio. It does
not trust previously generated packet JSONL as evidence:

```sh
target/release/wifi-monitor inventory captures/wifi-session/validated.pcap --output artifacts/wifi-inventory
```

The JSON and Markdown reports summarize observed addresses and their frame
roles, advertised networks, SSID bytes, security/capability information, frame
counts and first/last validated observations within each source. Network rows
retain their evidence: an infrastructure advertisement, an IBSS advertisement
or an explicit BSSID reference in a data frame. A BSSID reference alone does not
confirm an access point. An observed address is not a permanent physical device
identity. Advertised capabilities describe the transmitted information elements,
not a successful decode of every advertised PHY.
Security advertisements retain privacy capability and malformed-element state;
an absent RSN/WPA element alone does not establish an open network.

The JSON inventory groups Remote ID Basic ID variants under the beacon's BSSID
and tracks each variant's frame counts and times per source. The transport
counter remains in packet details and is excluded from inventory grouping.
Existing variant, sighting and metadata limits also apply to these observations.

Saved PCAP does not necessarily describe its original tuning or clock. The
default `--clock unknown` keeps first/last timestamps scoped to each input
source. Explicit choices are `sample-relative`,
`host-before-rx-enable-plus-sample-offset` and `host-udp-receive`; choose a basis
only when the source's provenance establishes it. Do not combine independent
sample-relative recordings into a historical wall-clock timeline.
Optional `--frequency-mhz` annotates the supplied input context; it does not
retune hardware or establish the original RF settings. Advertised channel
information remains separate from acquisition context.

`--max-records` defaults to 1,000,000 and `--max-input-mib` to 256. These bounds
apply to each input. Exceeding input or inventory-state limits fails that input
without adding partial observations; completed earlier inputs remain in the
report. Duplicate canonical input paths are rejected. Cancellation is checked
between inputs, so an input already being read can finish before interruption
is handled.

## Repeated fixed-channel monitoring

`watch` repeats a bounded capture on one channel. The default is ten cycles:

```sh
target/release/wifi-monitor watch --channel 6 --antenna rx1 --gain 40 --duration 1 --cycles 10 --max-consecutive-failures 3 --keep-sessions 3 --retained-limit-mib 512 --output captures/wifi-watch
```

Choose 1 through 1000 cycles. A cycle is one attempted visit; a failed visit is
recorded and consumes its cycle rather than being silently replaced. The default
channel is 1 for `2g` and 36 for `5g`. Each cycle uses the same capture,
validation and inventory path as a survey. It is a sequence of snapshots;
offline replay and the next acquisition leave observation gaps.

Watch continues with a fresh attempt after an isolated capture or inventory
failure. A successful attempt resets the failure streak. By default it stops
after three consecutive incomplete attempts; choose 1 through 100 with
`--max-consecutive-failures`, where 1 restores stop-on-first-failure behavior.
Interruption still stops immediately; retained-byte enforcement stops after an
oversized active capture or before another capture starts. Continuation does not
repair the failed RF window or establish continuity.

Watch retains at most three successful session directories by default.
It prunes only completed sessions created by this run after their observations
have entered the inventory. The aggregate inventory survives removal of an old
session's raw IQ, packet files and logs. Failed or interrupted sessions remain
available for diagnosis. Older successful sessions can be pruned before the next
capture to reserve space for its estimated IQ size. Failed sessions are not
pruned, so their accumulated evidence can cause the retained-byte threshold to
stop a run before its failure-streak limit.

Both survey and watch default to a 512 MiB retained-session limit. Storage is
checked between captures; this is not a filesystem quota. A single session can
exceed that threshold before the run stops. `--iq-limit-mib` separately bounds
each bounded-IQ acquisition. Retention cannot remove unrelated directories or
make a failed session appear to have completed.

Run outputs are written below a fresh private directory. `run.json` records
configuration and overall progress, and `attempts.jsonl` records capture
attempts, timing, gaps and completion status. `inventory.json` and
`inventory.md` hold accumulated observations. Individual capture files are
under `sessions/000001-ch006/` and subsequent numbered session directories.
An inventory source path can therefore reference a session already pruned by
retention; the recorded observation remains in the aggregate.
Reports contain captured network details and should stay local, alongside the
source captures.

## Interpret run status and timing

`run.json` separates three completion states:

| Field | Meaning |
| --- | --- |
| `finished` | The supervisor reached its final reporting step |
| `plan_completed` | Every planned attempt ran without interruption or a stop condition |
| `successful` | The run finished without a stop condition and every capture and inventory step succeeded |

A completed survey can contain failed attempts. Valid frames from a degraded
capture can still enter the inventory. Check `run.json`, `attempts.jsonl` and
the preserved session diagnostics for capture health; standalone PCAP
validation establishes frame integrity, not successful or complete acquisition.
An isolated watch failure followed by recovery can leave `plan_completed=true`
and `successful=false`; the command returns nonzero so automation cannot mistake
the degraded run for a clean one. `max_consecutive_failures`,
`consecutive_failures_at_end` and `maximum_consecutive_failures_observed` record
the configured policy and observed streaks. A stop at the bound uses
`stop_reason=consecutive_failure_limit_reached`.

`recorded_sample_seconds` comes from checked native IQ metadata. It is `null`
when any contributing attempt lacks that information. The separate
`known_recorded_sample_seconds` field sums only known contributions. Live
receiver wall time does not establish its active sample duration and remains
unknown for this accounting.

Per-channel `wall_seconds_without_recorded_samples_estimate` is a bookkeeping
difference between elapsed wall time and known recorded sample time. It is not
a measurement of actual RF blind time. `between_visit_wall_gaps_seconds` covers
the wall time between attempts on that channel; it excludes unobserved periods
inside an attempt, including startup and offline decoding. Neither value proves
sample continuity or lossless channel coverage.

First/last packet timestamps remain scoped to their input and stated clock
basis. Reports do not merge independent source clocks into a global timeline.
Each inventory/run snapshot is replaced atomically on its own; the set of
JSON, Markdown and journal files is not a multi-file transaction.
