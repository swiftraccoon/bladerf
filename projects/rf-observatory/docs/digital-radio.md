# DMR, DECT and Wi-Fi HaLow

## Identify DMR voice link control

```sh
target/release/rf-observatory identify sweep dmr captures/radio \
  --channel-hz 444000000 --channel-hz 444012500 --output artifacts/dmr.json
```

Use the participating radio's configured channel centers. Replay accepts
unprotected standard group and individual voice link control headers and
terminators after Slot Type, product-code, and Reed–Solomon checks. Reports
include the configured 24-bit source and destination, destination kind,
color code, sync context, and nominal burst sample bounds. Direct-mode
sync can identify a slot explicitly. Base-station and mobile-station sync
report the station context. Separate bursts count independently.

Use `identify series` for a saved series. The sweep command shares source prefixes
across covered channels. Preview the work with
`identify sweep combined CAPTURE --dmr-channel-hz HZ --share-iq --plan-only`.
Use `identify iq dmr FILE --center-hz HZ --channel-hz HZ
--output REPORT` for one Q11 capture and set `--sample-rate-hz 96000` for
narrow IQ. The 20 MSps path requires the selected channel to clear the
center guard and usable-band edges.

Set `dmr_channel_hz` to an array of centers in a signal profile. A planned
visit reserves at least 30 ms and combines compatible centers in one tune.
For live discovery of event-driven calls, use longer or repeated visits.
[ETSI DMR air interface][dmr-air-interface] [ETSI DMR voice services][dmr-voice]


### Search a DMR channel grid

```sh
target/release/rf-observatory identify sweep dmr-raster captures/radio \
  --lower-hz 432000000 --upper-hz 448000000 --plan-only
```

Both limits are inclusive channel centers. The lower limit anchors the
12.5 kHz spacing, and the upper limit must align to it. Choose the
configured grid for the radios being observed. Each guarded 20 MSps dwell
is read once and feeds all covered channels in a shared FFT filter bank.
The report includes the guarded channel spans, short and uncovered
dwells, and verified voice link control frames.

Preview checks the source and per-channel work budgets before any sample
reads. Replace `--plan-only` with `--output artifacts/dmr-raster.json` to
decode. Use `identify series` for repeated sweeps.

Set `"dmr_raster_hz": "432000000:448000000"` in a [signal
profile](sweeps.md#capture-from-a-signal-profile) to cover that grid and replay it
with `sweep --signal-profile PROFILE --replay`. The planner allows for
tuning readback error and assigns at least 30 ms to each covering visit.
For a saved capture, use that profile with `identify sweep combined` or supply
`--dmr-raster-hz LOWER:UPPER`. The combined plan checks the raster's
source and channelized sample budgets independently.

## Identify DECT cordless bases

```sh
target/release/rf-observatory identify sweep dect captures/cordless \
  --channel-hz 1924992000 --channel-hz 1926720000 --output artifacts/dect.json
```

The decoder requires a conventional fixed-part sync and an ordinary
identity tail with a valid R-CRC. It reports the 40-bit RFPI as ten hex
digits. The identity combines access rights and the radio fixed-part
number. Sample bounds cover the checked S and A fields. Each reception
counts separately, including repeats from one base.

Use `identify iq dect FILE --center-hz HZ --channel-hz HZ --output REPORT`
for one Q11 capture. Supply `--sample-rate-hz 4608000` for narrow IQ.
The wideband path requires 20 MSps and a guarded ±750 kHz span around
each selected center. Set `dect_channel_hz` to an array of centers in a
signal profile, or repeat `--dect-channel-hz` with `identify sweep combined`.

A signal profile reserves at least 200 ms per visit. The five documented
U.S. DECT 6.0 centers are 1921.536, 1923.264, 1924.992, 1926.720 and
1928.448 MHz. Compatible centers can share one dwell and its source IQ.
[DECT physical layer][dect-phy] [DECT identity and R-CRC][dect-mac]
[U.S. Panasonic certificate report][dect-us]


## Identify Wi-Fi HaLow beacons

```sh
target/release/rf-observatory identify sweep halow captures/subghz \
  --channel-hz 866000000 --output artifacts/halow.json
```

Select the configured 2 MHz channel center for the region and access
point. Replay accepts single-user, single-stream BCC S1G_SHORT and
S1G_LONG packets using MCS 0–8. It checks SIG and the MPDU FCS before
admitting a beacon.
The report includes the beacon's 48-bit BSSID, PPDU sample bounds, MCS,
and frame check sequence. FCS-valid MPDUs also contribute to a count.

Use `identify iq halow FILE --center-hz HZ --channel-hz HZ --output REPORT`
for a single Q11 file. Use `--sample-rate-hz` for centered 2 MSps or
usable 3.84 or 4 MSps IQ. The 20 MSps path requires each selected channel
to clear the DC guard and usable-band edges. Set `halow_channel_hz` to
an array of centers in a signal profile, or repeat `--halow-channel-hz`
with `identify sweep combined`. A profile reserves at least 200 ms per visit. Use
`--dwell-ms` on `sweep` to cover multiple configured beacon intervals.
[S1G preamble formats][halow-formats] [Published 2 MHz capture][halow-capture]

[dmr-air-interface]: https://www.etsi.org/deliver/etsi_ts/102300_102399/10236101/02.07.01_60/ts_10236101v020701p.pdf#page=112
[dmr-voice]: https://www.etsi.org/deliver/etsi_ts/102300_102399/10236102/02.03.01_60/ts_10236102v020301p.pdf#page=71
[dect-phy]: https://www.etsi.org/deliver/etsi_en/300100_300199/30017502/02.09.01_60/en_30017502v020901p.pdf#page=23
[dect-mac]: https://www.etsi.org/deliver/etsi_en/300100_300199/30017503/02.09.01_60/en_30017503v020901p.pdf#page=104
[dect-us]: https://fcc.report/FCC-ID/acj96nkxtgf880b/6726957.pdf#page=5
[halow-formats]: https://www.mathworks.com/help/wlan/gs/s1g-ppdu-structure.html
[halow-capture]: https://destevez.net/2025/01/decoding-ieee-802-11ah/
