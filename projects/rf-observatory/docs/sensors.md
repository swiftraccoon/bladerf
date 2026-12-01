# Weather sensors, TPMS and utility meters

## Identify 433 MHz OOK sensors

```sh
target/release/rf-observatory identify series ook captures/observatory-series \
  --channel-hz 433920000 --output artifacts/ook-sensors.json
```

OOK replay identifies AcuRite Iris, Tower and Atlas, La Crosse TX141TH-Bv2,
Oregon Scientific THGR122N and WGR800-family sensors, and Govee
H5054-compatible leak sensors. The detectors share one IQ read. Frame checks
reject corrupt copies. Repeated copies within one transmission contribute
to one observation.
Each dwell starts fresh and reports its source and IQ digests.
`--max-total-samples` bounds replay before sample reads, and
`--max-transmissions` caps retained details while preserving totals.
Reports count pulse trains skipped after the 1,024-pulse burst limit.
Tower and Atlas share the peak-tracking envelope with Oregon. Its skipped
burst count uses the Oregon field when that detector is enabled and the
AcuRite field for shorter captures.

Use `identify iq ook FILE --center-hz HZ --output REPORT` for a single saved Q11
file and supply `--sample-rate-hz` for rates other than 20 MSps. Centered
250 or 500 kSps inputs are already channelized. Wideband inputs must place the
whole channel on one side of the DC guard. Sample positions are envelope
edges adjusted by the nominal filter delay. Frequency identifies the selected
channel. AcuRite channel values `0`, `1`, and `2` correspond to A, B, and C.
Tower reports a 14-bit sensor ID and groups matching copies across short
gaps. Tower and La Crosse report temperature and available humidity. Iris
reports cup rotations per four seconds and either temperature and humidity
or a rain counter and wind-direction code. Atlas reports wind speed in mph
and the subtype's temperature/humidity, direction/rain or UV/illuminance
readings. Its lightning extension carries strike count and distance code.
Atlas reports a 10-bit sensor ID,
`message_type`, and the copy sequence mask. Atlas can identify all three
message types with or without the lightning extension.
`identifier_scope` distinguishes AcuRite protocol IDs from La Crosse and
Oregon power-cycle session codes. Oregon reports the encoded channel and uses
observed sync and body edges for sample bounds. WGR800 reports its numeric
`sensor_type`.
Translated Oregon IQ uses an interpolated oscillator and a nominal
220 kHz cutoff when that width fits the guarded span.
[Iris frame reference][ook-acurite] · [Tower frame reference][ook-tower] ·
[Atlas frame reference][ook-atlas] · [La Crosse frame reference][ook-lacrosse]

Set `"ook_oregon_scientific": true` alongside `"ook_channel_hz": 433920000`
in a signal profile to reserve a guarded ±220 kHz channel and at least
400 ms per visit. The longer dwell fits a nominal WGR800 repeat train.
For periodic discovery, the AcuRite 06002M sends every 16 seconds. The Atlas
updates wind speed every 10 seconds and most other readings every 30 seconds.
The THGR122N reports about every 40 seconds and the WGR800X about every 14 seconds.
[Tower specifications][ook-tower-spec] · [Atlas specifications][ook-atlas-spec] ·
[Oregon frame reference][ook-oregon]
[THGR122N manual][ook-thgr122n] [WGR800X manual][ook-wgr800x]

Saved OOK replay includes Govee automatically. Its rows include a protocol
sensor ID, integrity check, event, and raw event code and data. A CRC frame
with an all-ones ID reports `id: null` and `identifier_scope: "unattributed"`.
The legacy format requires three matching parity-checked copies. Interference
that obscures pulse timing can split a group.
Set `"ook_govee_h5054": true` with `"ook_channel_hz": 433920000` to plan
at least 250 ms per visit. Use a longer dwell for a timed button or wet
test. [H5054 CRC frames][ook-govee-crc] [H5054 legacy frames][ook-govee-legacy]


## Identify Efergy e2 transmitters

```sh
target/release/rf-observatory identify sweep efergy captures/household \
  --channel-hz 433550000 --output artifacts/efergy.json
```

Replay identifies the 16-bit transmitter field in checksum-validated e2
Classic FSK frames. Reports include the encoded interval, battery and learning
flags, raw current mantissa and signed exponent, and original sample positions.
The [e2 Classic guide, printed p. 10][efergy-manual] specifies 433.5 MHz and
10 seconds for E2-3.0. The [measured framing reference][efergy-framing] places
its capture near 433.55 MHz. Use the estimate for your transmitter and allow
listening time over several expected periods.

Use `identify iq efergy FILE --center-hz HZ --output REPORT` for one Q11 file.
Set the actual sample rate for 250 or 500 kSps, or 1 or 2 MSps input. For
20 MSps IQ, the ±90 kHz receive band must fit on one side of the DC guard.
Set `"efergy_channel_hz": 433550000` in a signal profile to plan guarded
capture and include Efergy in replay. The 25 ms planning minimum fits frame
timing. Efergy and 433.92 MHz OOK sensors can share a dwell.


## Identify WH51 FSK sensors

```sh
target/release/rf-observatory identify series wh51 captures/observatory-series \
  --channel-hz 915000000 --output artifacts/wh51-sensors.json
```

The decoder uses the alternating WH51 preamble to recover symbol timing
and the two tone levels. A frame must match the family byte, CRC-8 and
byte sum. Reports carry the 24-bit sensor ID and approximate sync-to-end
sample bounds. Complete repeat frames retain their own sample positions.
`--max-frames` caps detail while preserving the validated frame count.
[WH51 frame reference][wh51-frame] describes the supported format.

Set `wh51_channel_hz` in a signal profile to plan guarded dwells and include
WH51 in combined replay. The planner reserves at least 12 ms for framing.
Use repeated or longer visits for sensors with sparse reporting. For one
saved Q11 file, run `identify iq wh51 FILE --center-hz HZ --output REPORT`.
Set `--sample-rate-hz` for 1 or 2 MSps input. At 20 MSps the whole sensor
channel must fit in one guarded receive span.


## Identify WS90 FSK weather stations

```sh
target/release/rf-observatory identify sweep ws90 captures/weather \
  --channel-hz 915000000 --output artifacts/ws90.json
```

WS90 replay checks the sync, family byte, CRC-8 and byte sum of each
32-byte body. Reports include the transmitted 24-bit sensor ID, firmware
byte, battery millivolts, temperature in tenths of a degree Celsius and
the humidity byte as a percentage. Unavailable measurements are `null`.
Approximate original sample bounds
start at the two preamble bytes included in sync. Separate complete
retransmissions count independently. `--max-frames` limits retained details.

Use `identify iq ws90 FILE --center-hz HZ --output REPORT` for a single Q11
file. Supply `--sample-rate-hz` for 1 or 2 MSps captures. For 20 MSps, the
whole sensor channel must fit in one guarded receive span. Use
`identify sweep combined --ws90-channel-hz HZ` for combined replay or set
`ws90_channel_hz` in a signal profile. A profile can cover WS90 and WH51
in the same guarded dwell. The WS90 planning minimum of 20 ms covers
framing. Give periodic sensors longer coverage. The classic WS90 manual
specifies an 8.8-second reporting interval. [Ecowitt specifications][ws90-manual]
[WS90 frame reference][ws90-frame]


## Identify Pacific TPMS sensors

```sh
target/release/rf-observatory identify series tpms captures/observatory-series \
  --channel-hz 315000000 --output artifacts/tpms-sensors.json
```

The decoder checks differential Manchester framing, CRC-8 and complementary
pressure bytes. The `pmv_107j` model reports a 28-bit sensor ID and pressure
in pascals. The `pmv_c210` model reports a 32-bit ID and pressure in
quarter-PSI units. Both report whole degrees Celsius. Records identify the
sensor field within its model and include approximate sync-to-end sample
bounds. `--max-frames` caps details while preserving the validated counts.
Separate retransmissions count as separate frame occurrences.

The default channel is 315 MHz. Select `--channel-hz 433920000` for a
433.92 MHz capture. For a single saved Q11 file, run
`identify iq tpms FILE --center-hz HZ --output REPORT` and supply the actual
`--sample-rate-hz` for 250 kSps, 500 kSps, 1 MSps or 2 MSps input.
Set `tpms_channel_hz` in a signal profile to plan guarded dwells and replay.
The 16 ms planning minimum covers framing. Increase listening time for
sensors that report infrequently.

[PMV-107J framing](https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/tpms_pmv107j.c)
and [PMV-C210 framing](https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/tpms_toyota.c)
describe the supported wire formats.

## Identify Vaisala RS41 radiosondes

```sh
target/release/rf-observatory identify series rs41 captures/observatory-series \
  --channel-hz 402500000 --output artifacts/rs41.json
```

Use the actual carrier for the sounding. The RS41-SG uses 4,800 bit/s GFSK
in the 400.15–406 MHz band. The decoder looks for synchronization at either
polarity, dewhitens standard and extended frames, and checks both interleaved
Reed–Solomon words and the STATUS CRC. It reports the STATUS `serial`,
`frame_number`, byte corrections, and nominal frame sample bounds adjusted
for filter delay. `--max-frames` limits retained details.

For one saved Q11 file use `identify iq rs41 FILE --center-hz HZ --channel-hz HZ`
with `--output REPORT`. Set `--sample-rate-hz 96000` for narrow IQ. The default
20 MSps input places the whole selected channel outside the center guard.
Use `identify sweep combined --rs41-channel-hz HZ` for combined replay or set
`rs41_channel_hz` in a signal profile. Profile-driven capture reserves
900 ms for frame duration. Longer dwells provide more overlap with the
one-second measurement cycle. [Vaisala RS41-SG datasheet, p. 2](https://docs.vaisala.com/api/khub/documents/LD~wzzCT3_XBTpdY2K~jJw/content#page=2)
[Published RS41 frame analysis](https://github.com/rs1729/RS/blob/ce448555d34da5ca01f1a526e838c4f7be464481/rs41/rs41.txt#L198-L290)

### Search the RS41 band in a saved sweep

```sh
target/release/rf-observatory identify sweep rs41-raster captures/weather \
  --plan-only
target/release/rf-observatory identify sweep rs41-raster captures/weather \
  --output artifacts/weather-raster.json
```

The command searches the **469 centers** on the 12.5 kHz grid from
400.15 to 406 MHz. It independently checks each eligible channel for RS41
sync and frame integrity. A shared filter bank reads each selected 20 MSps
dwell once and translates the covered channels to 50 kSps. Use `identify series`
for a sweep series, or set `--lower-hz` and `--upper-hz` to aligned inclusive
limits for a smaller search.

The plan reports covered, short, and replayed channels and charges channel
samples before replay. Set `--max-channelized-samples` and
`--max-samples-per-dwell` to bound work. A frame seen by overlapping filters
is merged when the serial, frame number, start time, and carrier estimates
agree. The report preserves the individual channel counts and the selected
frame's estimated carrier frequency.

Set `"rs41_raster_hz": "400150000:406000000"` in a
[signal profile](sweeps.md#capture-from-a-signal-profile) to plan guarded visits and
decode with `sweep --signal-profile PROFILE --replay`. Each covering visit
is at least 900 ms. The profile checks source and channelized sample
budgets independently. Replay a saved sweep with that profile or with
`identify sweep combined --rs41-raster-hz LOWER:UPPER`.

## Identify legacy Itron SCM endpoints

```sh
target/release/rf-observatory identify sweep scm captures/subghz \
  --channel-hz 912194000 --channel-hz 912602000 --output artifacts/scm.json
```

Choose the signal carriers from the capture. The legacy SCM examples use
nominal carriers estimated near 912.194 and 912.602 MHz. Each observation
includes a BCH-checked 26-bit endpoint ID, four-bit type, two tamper codes,
received check field and original sample bounds. The fields describe
the transmitting endpoint.

Use `identify iq scm FILE --center-hz HZ --channel-hz HZ --output REPORT`
for one SC16 Q11 file. Set `scm_channel_hz` in a signal profile or repeat
`--scm-channel-hz` with `identify sweep combined`. The profile reserves at least 12 ms
per visit for framing. Listen across the configured transmission interval
and the intended carriers to measure reception.
[Legacy SCM wire layout][scm-wire] [Legacy SCM IQ examples][scm-iq]

## Identify Itron SCM+ endpoints

```sh
target/release/rf-observatory identify sweep scm-plus captures/subghz \
  --channel-hz 912800000 --channel-hz 913000000 --output artifacts/scm-plus.json
```

Select each observed carrier. The public IQ examples have signals near
912.800, 913.000, and 913.600 MHz. The report includes the CRC-checked
32-bit endpoint ID, type byte, received CRC, and original sample bounds.

Use `identify iq scm-plus FILE --center-hz HZ --channel-hz HZ --output REPORT`
for one SC16 Q11 file. Replay accepts guarded 20 MSps or narrow IQ at
250 kSps, 500 kSps, 1 MSps, 2 MSps, 2.4 MSps, or 2,359,296 samples per
second. The same rates apply to legacy SCM.
Set `scm_plus_channel_hz` to an array of carriers in a signal profile or
repeat `--scm-plus-channel-hz` with `identify sweep combined`. The profile reserves
at least 16 ms per visit to fit one frame. Capture time also depends on
the module's transmission mode. The Itron 100W+ guide lists SCM+ periods
of 10, 30, or 60 seconds.
[Public IQ examples][scm-plus-iq] [Itron transmission modes][scm-plus-modes]

[ook-acurite]: https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/acurite.c#L544-L619
[ook-tower]: https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/acurite.c#L837-L923
[ook-atlas]: https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/acurite.c#L643-L817
[ook-tower-spec]: https://www.acurite.com/products/indoor-outdoor-temperature-humidity-sensor
[ook-atlas-spec]: https://www.acurite.com/products/acurite-atlas-weather-sensor
[ook-lacrosse]: https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/lacrosse_tx141x.c#L26-L58
[ook-oregon]: https://www.osengr.org/Articles/OS-RF-Protocols-IV.pdf#page=28
[ook-thgr122n]: https://asset.conrad.com/media10/add/160267/c1/-/gl/000646461ML02/mode-demploi-646461-capteur-thermohygrometrique-oregon-scientific-6937.pdf#page=1
[ook-wgr800x]: https://fccid.io/m/213f062da6b16efa9dcefe76fa047e7fdc16b86e3b45573adde9df0560ffeaa1.pdf#page=4
[ook-govee-crc]: https://github.com/merbanan/rtl_433/issues/2265#issuecomment-1345377273
[ook-govee-legacy]: https://github.com/merbanan/rtl_433/issues/1518#issuecomment-770428323
[efergy-manual]: https://efergy.com/wp-content/uploads/2019/06/Efergy_E2_Installation_Guide.pdf#page=2
[efergy-framing]: https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/efergy_e2_classic.c#L10-L94
[wh51-frame]: https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/fineoffset.c#L637-L715
[ws90-manual]: https://oss.ecowitt.net/uploads/20241106/WS90%20Manual.pdf#page=13
[ws90-frame]: https://github.com/merbanan/rtl_433/blob/39542a090627861a649718f1ed302b4573120311/src/devices/fineoffset_ws90.c#L66-L137
[scm-wire]: https://patents.google.com/patent/US20080068213A1/en#description
[scm-iq]: https://github.com/merbanan/rtl_433_tests/tree/1bd5af52f389f0150bda566437e7d5e17e11fc7f/tests/ert/scm/01
[scm-plus-iq]: https://github.com/merbanan/rtl_433_tests/tree/1bd5af52f389f0150bda566437e7d5e17e11fc7f/tests/scmplus/01
[scm-plus-modes]: https://fccid.io/m/aa8e69637971564a25b52098a97a562f03a987565451b755ae2ec49eaf52f70a.pdf#page=11
