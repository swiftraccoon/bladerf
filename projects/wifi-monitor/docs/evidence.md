# Wi-Fi reports and decoder coverage

## Outputs and failure handling

| File | Purpose |
| --- | --- |
| `request.json` | Requested acquisition and decoder settings |
| `capture.json` | Acquisition or live-receiver completion and timestamp information |
| `iq.sc16q11` | Source IQ retained by the default bounded capture workflow |
| `iq.sc16q11.json` | Native capture metadata and actual receive settings |
| `candidates.pcap` | Frames recovered by the selected PHY decoder, retaining their received FCS |
| `candidates.decode.json` | Offline sample counts, decoder limits, PHY counters, exact OFDM rejection accounting and timing basis |
| `validated.pcap` | Frames accepted by the independent FCS and frame-layout checks |
| `packets.jsonl` | Per-record classification, decoded fields and warnings |
| `summary.json` | Aggregate validation and observable-content counts |
| `decoder.log` | Decoder diagnostics |
| `acquisition.log` | Native IQ acquisition diagnostics for the default engine |

Inspection of a saved PCAP produces the analysis files. IQ replay additionally
produces candidates, its decode report and decoder log. Live FutureSDR capture
produces packet candidates and session records, without a continuous IQ file.

### Replay event sidecars

Use `decode-iq --frame-spans` to also save `candidates.frame-spans.json`.
Its schema 1 lists decoder-reported, half-open input sample spans in candidate
PCAP record order. Members of one aggregate share the PHY interval.
Use `decode-iq --ht-signal-events` to save `candidates.ht-signal-events.json`.
It lists sample-relative preamble positions and fields of integrity-checked
HT headers in diagnostic order. The decoder and the 4,096-event report cap can
omit events. The sidecar reports saturation. Check frame FCS independently.
Use `decode-iq --he-su-signal-events` to save `candidates.he-su-signal-events.json`.
It records validated HE20 single-user headers and their sample positions under
the same bounds. Payload decoding coverage is listed below.
Use `decode-iq --ampdu-error-events` to save `candidates.ampdu-error-events.json`.
It records the preamble position and the decoder's delimiter, FCS, truncation
and size-error counts for each aggregate diagnostic. It uses the same bounds.

### Analysis reports

Analysis files are available after successful inspection; an earlier acquisition
or decoder failure can leave only a subset of the session files.
`candidates.decode.json` is schema version 4 with operation
`offline_wifi_iq_decode`; `summary.json` remains schema version 4 with operation
`inspect_wifi_packets`. Consumers can reject incompatible producer reports
before interpreting their counts. In decode schema 4, `ofdm.rejections` is a
closed partition of `ofdm.rejected_frames` with the fields
`signal_or_probe_rejected`, `greenfield_header_unsupported`,
`greenfield_probe_unrecognized`, `mixed_header_unsupported`,
`legacy_fallback_unreservable`, `data_decode_failed`,
`pending_capacity_rejected` and `strong_long_training_not_found`. The last
counter is a strong-path timeout and may coexist with successful
weak-short-period or reference-relaxed recovery of the same waveform. Their
checked sum exactly equals `ofdm.rejected_frames`; a mismatch or integer
overflow fails publication.
They count terminal decoder-hypothesis branches rather than unique physical
frames. Invalid FCS, truncation and output drops retain their separate OFDM
counters, while the DSSS counter shape is unchanged. The bounded diagnostic
counts remain overlapping lower bounds and are not used to reconstruct this
partition.

`ofdm.data_failures` partitions `data_decode_failed` into `legacy`, `ht_bcc`
and `ht_ldpc`. Its checked sum must equal the parent counter; mismatch or
overflow fails before the staged PCAP is installed. These fields identify the
decoder-selected data path after a supported header, not a proven air waveform,
unique missed frame or occupancy event.

Schema 4 retains the closed `ofdm.strong_long_training` subpartition with
`strong_short_periodicity_timeout`, `strong_long_repeat_not_found`,
`strong_long_reference_not_found` and
`strong_long_coordinates_unavailable`. Its checked sum must equal
`ofdm.rejections.strong_long_training_not_found`; a mismatch or overflow also
fails publication before the staged PCAP is installed. Each strong candidate is
classified by the furthest eligible acquisition gate reached before expiry.
The first field means that no eligible long-training evaluation occurred, not
that short periodicity was proved throughout the interval. The coordinate field
is limited to source-position formation after reference acceptance and is not a
generic missing-history bucket. A reference-relaxed lower-priority hypothesis
does not pass the unchanged strong known-reference gate, so its recovery or a
later downstream rejection can coexist with the original strong candidate's
`strong_long_reference_not_found` timeout. These are still decoder-hypothesis
events rather than missed frames, unique transmissions or occupancy evidence.

Existing outputs are preserved. Decoder errors and timeouts return an error and
retain available evidence; a successful empty capture means that no frames were
recovered by that configuration. It does not establish absence of Wi-Fi traffic.
At a deadline or interrupt, the supervisor signals its child, allows up to five
seconds for shutdown, then kills and reaps a stalled process.
Recognized receive/USB errors, including FutureSDR Seify errors and overruns,
make capture fail after preserving available decoded packets. The diagnostic
scan reads at most 16 MiB of each checked log; a longer log also makes capture
fail because diagnostics were not fully examined. Absence of a recognized
marker does not prove sample continuity.
Ctrl-C during live capture records `interrupted: true`, preserves and inspects
available packets, and returns failure because the requested window was shortened.
Offline candidates are published only after decoding completes; terminating a
worker can leave a private `.wifi-decode-*.partial` staging file.
IQ recording alone does not establish lossless sample continuity. Keep actual
captures, metadata and logs local; the workspace's `captures/` and `artifacts/`
directories are ignored by Git.

## What can be observed

The useful fields depend on which frames were transmitted, successfully
demodulated and independently validated:

| Traffic or field | Available information | Interpretation boundary |
| --- | --- | --- |
| MAC headers | Frame type/subtype, transmitted addresses, address roles, sequence/fragment values and retry/protected flags | Addresses do not reliably identify a person or a permanent device |
| Beacons and probe exchanges | SSID bytes when present, BSSID, beacon interval, capabilities, rates and channel information elements | Empty/hidden SSIDs and optional fields remain explicit |
| RSN/WPA information elements | Advertised group/pairwise ciphers, authentication suites and applicable management-frame-protection flags | Advertisements describe capabilities; they do not supply session keys |
| HT/VHT/HE/EHT capability elements | Preserved raw information-element data and identification | Advertising a newer PHY does not prove that its data waveform was decoded |
| Unprotected data | Preserved payload and LLC/SNAP fields where recognized; EAPOL fields when present | This is not a complete application-protocol or handshake-state decoder |
| Protected data | Visible MAC fields and preserved ciphertext bytes | Payload decryption is not implemented |

For ACK and CTS the address identifies the receiver. A non-DMG CF-End carries
the BSSID in its second address field. These frames omit `transmitter` in the
packet report. PS-Poll carries both the receiver BSSID and a transmitter.

SSID bytes need not be UTF-8. The JSON retains raw information-element bytes and
reports text only when valid. Unknown/vendor-specific elements remain available
without inventing an interpretation.

The schema-4 packet summary counts only EAPOL carried by independently FCS-valid
frames whose unprotected, unfragmented MSDU is eligible for LLC/SNAP parsing. It
reports header/body completeness, packet-type totals, and overlapping Key
Information flag counts for complete EAPOL-Key prefixes. Those aggregates contain
no addresses, identifiers, EAPOL bodies, key material or other payload bytes.
The private `packets.jsonl` output still preserves the decoded EAPOL fields and
body bytes needed to investigate a particular capture. These structural counts
do not establish a complete handshake, identify a participant, authenticate a
sender, prove replay freshness or show that decryption keys are available.

The same summary has a closed `block_ack` aggregate for independently FCS-valid
Block Ack control frames. It partitions every such frame among a truncated BA
Control field, a complete classic 64-bit compressed single-TID body, a truncated or
length-mismatched body of that recognized form, and another BA variant. The
recognized form requires compressed BA type 2, clear reserved BA Control bits,
a zero low nibble in Starting Sequence Control, and exactly 12 bytes following
the Frame Control, Duration, RA and TA fields. The received FCS is excluded from
that length. A nonzero low nibble can signal a newer compressed-bitmap length,
so it remains an other variant instead of being guessed as the classic 8-byte
bitmap.

For complete recognized frames, the aggregate reports fixed TID 0 through 15
counts, the total number of set acknowledgement-bitmap bits, and zero, nonzero
and full-bitmap frame counts. Zero plus nonzero equals the complete recognized
frame count; full-bitmap frames are a subset of nonzero frames, not a third
partition. The aggregate deliberately omits addresses, starting sequence
values, raw bitmaps and payload bytes. The private `packets.jsonl` record exposes
the recognized TID, acknowledgement policy, starting sequence and bitmap
population alongside its existing raw frame payload. These are acknowledgement
structures observed in captured frames; they do not identify a participant,
authenticate the sender, establish traffic completeness or recover acknowledged
payloads.

The same summary retains a closed advertisement aggregate for independently
FCS-valid, unprotected and unfragmented beacons and probe responses whose fixed
fields are complete. Counts describe frames, not distinct networks: duplicate
information elements within one frame count once. It distinguishes complete and
truncated information-element layouts, records per-frame presence of HT, VHT,
HE and EHT capability/operation elements and unknown extension IDs, and reports
RSN, WPA and management-frame-protection structure. Parsed and malformed
security elements can both be true for a frame containing inconsistent duplicate
elements. The aggregate contains no SSID, address, OUI, cipher/authentication
suite, channel or raw element bytes.

These counters are advertisement evidence, not airtime, occupancy or unique
network counts. A capability element does not show that the corresponding PHY
waveform was decoded. RSN, WPA and protection-capability advertisements neither
authenticate their sender nor decrypt traffic or establish that a protected
exchange occurred.

An FCS checks consistency of the captured MAC bytes. It neither authenticates
the sender nor decrypts content. Decryption needs the appropriate keys and
session state; a WPA3 password plus a captured handshake does not by itself
provide the per-connection key. See the
[Wireshark WLAN decryption guide][decryption] for those distinctions.

## Decoder coverage

The application reuses pinned upstream Rust DSP and independently inspects the
resulting packets. These are implementation capabilities, not a claim of complete
recovery or measured sensitivity for every listed waveform.

Both upstream PHYs filter failed FCS checks before publishing frames. The
candidate PCAP therefore contains recovered packet output, rather than every
RF detection or corrupted transmission. Independent inspection verifies the
retained bytes again and classifies unsupported frame layouts separately.

| Engine | Receive implementation | Limits |
| --- | --- | --- |
| `crafter` (default) | Legacy OFDM at 6/9/12/18/24/36/48/54 Mbps; DSSS/CCK at 1/2/5.5/11 Mbps; HT20 MCS 0–7 | Bounded acquisition followed by replay; one data stream; no HT40, VHT, HE or EHT payload decoding |
| `futuresdr` | Live legacy OFDM at 6/9/12/18/24/36/48/54 Mbps | Maximum PSDU 1528 bytes; no DSSS/CCK or HT/VHT/HE/EHT decoding; host/USB throughput can limit recovery |

The default decoder supports long-preamble DSSS/CCK at all four rates and short
preambles at 2/5.5/11 Mbps. At 1 and 2 Mbps, it can use a Barker payload candidate
trained from the PLCP header if the direct decode fails FCS.
HT20 includes BCC/LDPC, mixed and greenfield formats,
supported guard intervals, A-MPDU members, single-data-stream STBC and extension
training. Unsupported combinations remain outside its coverage.

The OFDM-only engine can miss 2.4 GHz beacons sent at 1 Mbps. AP basic-rate
configuration determines the management-frame rate; the
[Meraki basic-rate documentation][basic-rates] gives one common example. A live
OFDM capture containing data but no SSID is therefore possible. The default
DSSS/CCK path addresses that PHY gap, while reception quality and observation
time still affect what is recovered.

The source artifacts are [libcrafter][crafter] and [FutureSDR WLAN][futuresdr].
Nuand's separate [bladeRF WiPHY][wiphy] modem uses different FPGA gateware and
MAC integration; this project does not require it.

## Timing, bandwidth and packet metadata

The channel selects an RF center; 20 MSps selects the decoder's complex sample
clock. Neither is a promise of full-band monitoring or complete reception.
Channels outside the receiver's instantaneous window and traffic sent while it
is stopped are unobserved. Antenna, filtering, distribution, USB and host
processing can further limit useful coverage.
Native IQ acquisition reserves about 8 MiB of receive buffering to absorb brief
host stalls; persistent overruns still require addressing USB or processing load.

Packet captures use radiotap and preserve the actual received FCS. The radiotap
[Flags definition][radiotap-flags] distinguishes an included FCS from a failed
check. Missing rate, channel or signal-power metadata is left unknown rather
than filled with plausible defaults. Session settings and decoded information
elements retain their separate meanings.

Host packet-delivery timestamps are not hardware RF timestamps. The bounded
capture uses the native sidecar's host start time, recorded before RX enable,
plus sample offsets. The activation delay and untimestamped receive stream
prevent precise RF timing. Standalone IQ replay starts at timestamp zero and
encodes sample-relative offsets, not historical wall time. Receiver gain,
correlation and frequency-offset estimates are not calibrated received power
in dBm.

[crafter]: https://github.com/pellegre/libcrafter/tree/f9ef000bc402eebc676f6b4708395aa8ac169450
[futuresdr]: https://github.com/FutureSDR/FutureSDR/tree/42832f5473ec19ce641c58a4792befdc57945ff5/examples/wlan
[wiphy]: https://www.nuand.com/bladerf-wiphy/
[basic-rates]: https://documentation.meraki.com/Wireless/Operate_and_Maintain/User_Guides/Radio_Settings/Minimum_Bitrate_Control
[decryption]: https://www.wireshark.org/docs/wsug_html_chunked/Ch80211Keys.html
[radiotap-flags]: https://radiotap.org/fields/Flags.html
