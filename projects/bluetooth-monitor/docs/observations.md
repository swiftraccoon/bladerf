# Bluetooth observations and decoder scope

## What can be observed

Bluetooth LE uses 40 channel centers from 2402 to 2480 MHz. The three primary
advertising channels are logical channels **37 at 2402 MHz**, **38 at 2426 MHz**
and **39 at 2480 MHz**. A receiver observes only signals inside its usable
passband while it is listening. The [Bluetooth LE PHY specification][le-phy]
defines the modulation and channel arrangement; the [Link Layer specification][ll]
defines the packet fields.

| Traffic | Useful information | Boundary |
| --- | --- | --- |
| Legacy advertisements | Advertiser address/type, flags, local names, service UUIDs, manufacturer/service bytes and other AD structures when present | Fields are optional; advertising need not contain a name or identify every service |
| Directed advertisements | Advertiser and target addresses/types | Describes the transmitted addresses, not a permanent device identity |
| Observed scan requests and responses | Scanner/advertiser addresses and extra response AD structures | The monitor receives exchanges initiated by other devices |
| `CONNECT_IND` | Initiator/advertiser addresses, connection access address, CRC initialization, interval/window, latency, timeout, channel map and hop/clock fields | These fields alone do not establish successful connection following |
| Extended advertising | Header/data bytes captured on a supported PHY, including auxiliary pointers or advertising identifiers when decoded | The primary packet can point to additional packets on other channels/PHYs; a complete advertising set is not reconstructed automatically |
| Connected BLE traffic | Access addresses, header fields and opaque payload bytes; independent CRC checks when a previous valid connection request supplies CRC initialization | Receiving a connection request does not guarantee channel following, complete traffic or decryption |
| Classic Bluetooth | Blue Dragon's baseband/header/payload candidates and upstream integrity claims; ICE9 access-code/LAP detections | Classic CRC claims are recorded separately and are not independently validated by this project's Rust parser |

AD structures follow the Bluetooth [data-types specification][ad-types]. Their
raw bytes remain useful even when a vendor-specific payload has no implemented
interpretation. Advertised TX power is a field sent by the remote device; it is
different from received signal amplitude.

CRC-valid advertisements with complete Ruuvi RAWv2 manufacturer data include a
`ruuvi_raw_v2` object in the corresponding AD field of `packets.jsonl`. Its
`sensor_id` is the MAC carried in the payload. The packet's advertiser address
has its own field. The object also reports temperature in millidegrees Celsius,
relative humidity in ppm (100% equals 1,000,000 ppm), pressure in pascals,
acceleration in milligravity units in X, Y, Z order, battery voltage in
millivolts, advertised transmit power in dBm, and motion and measurement
counters. Unavailable values are null. The `ruuvi_raw_v2_ad_structures` count
in `summary.json` includes repeated advertisements. Compare the payload ID
with a known sensor for attribution. [Ruuvi RAWv2 format](https://docs.ruuvi.com/communication/bluetooth-advertisements/data-format-5-rawv2)

CRC-valid 16-bit service data for UUID `0xFCD2` may include a `bthome_v2`
object. It reports the trigger flag and, for unencrypted data, supported
button, contact, motion, telemetry and device-type fields. Its `objects`
array stores `kind` and `value` in wire order, including repeated entries.
`first_unknown_object_id` marks where interpretation stopped. Encrypted data
keeps its opaque bytes and an `encrypted` encoding label.
An embedded address, when present, is separate from the BLE advertiser.
The packet ID tracks repeated data and the device type identifies a class.
The optional `bthome_v2_ad_structures` summary count includes repeated
structures. [BTHome format](https://bthome.io/format/)
[Reference address extension](https://github.com/Bluetooth-Devices/bthome-ble/commit/1059aa1)

CRC-valid advertisements with complete 16-bit service data for Remote ID
(`0xFFFA`, application code `0x0D`) may include `remote_id_basic_ids` in the AD
field of `packets.jsonl`. Each entry reports the advertised identifier, ID
type, aircraft type, protocol version and message counter. `id_hex` preserves
all 20 identifier bytes. `id_text` is present for printable serial or
registration IDs. The packet's BLE advertiser address has its own field. The
optional `remote_id_basic_id_observations` summary count includes repeated
messages.
Extended packets qualify when their header identifies the start of advertising
data and the AD structure is contained in that packet. The values are sender
claims. [OpenDroneID wire layout](https://github.com/opendroneid/opendroneid-core-c/blob/8384b6a4cbe4a3a7ecfff2fbf71f03d38852e366/libopendroneid/opendroneid.h#L423-L437)

## Decoder scope

The capture layer reuses upstream SDR demodulation. The maintained orchestration
and independent packet inspection are Rust.

| Engine | Source capability | Important limits |
| --- | --- | --- |
| `ice9` | LE 1M candidates and Classic access-code/LAP detection | No LE 2M/Coded demodulation; only even-MHz Classic centers are processed; Classic detections are logged rather than written as complete packet records |
| `blue-dragon` (default) | Upstream Rust decoder targets LE 1M, LE 2M, LE Coded and Classic BR; EDR support is experimental | Enable its continuous coded scan with `--coded-scan`; broader capabilities require suitable bandwidth and signal quality and do not imply complete recovery of every connection |

The selected source artifacts are [ICE9][ice9] and [Blue Dragon][blue-dragon].
Their descriptions are version-qualified implementation capabilities, rather
than a statement that every listed path has been measured on every radio.

ICE9 emits candidates without a CRC check. Blue Dragon is invoked with its own
CRC checking enabled. The Rust inspection step checks BLE CRCs independently of
either decoder: ordinary advertising uses the advertising initialization, and
connected packets use the latest CRC-valid request for their access address
already read from the same file. Its capture timestamp must precede or equal
the packet timestamp. Bad CRCs, unsupported records and unknown CRC state have
separate outcomes. CRC validity checks packet consistency.

BLE link encryption uses [AES-128 CCM][le-security]. Encrypted connected traffic
and encrypted advertising data remain opaque without the applicable keys and
protocol state. This project does not derive keys or decode encrypted application
content. Names, service data and manufacturer data are reported only when those
fields are actually present and decodable.

## Bandwidth, timing and signal metadata

Both engines' `--all-channels` mode requests **96 MSps at 2441 MHz**, using bladeRF
oversample mode and SC8 Q7 samples. It selects software channels across the BLE
band; it does not guarantee flat sensitivity or lossless capture across that
band. The native driver's [oversample bandwidth handling][oversample] explicitly
qualifies bandwidth settings. USB and host processing also determine how many
packets reach the decoder. Inspect diagnostics and compare narrower windows when
checking coverage.

PCAP RF channel indexes are physical frequency indexes. For primary logical
channels 37/38/39, the corresponding indexes are 0/12/39. ICE9 timestamps are
host burst-detection times. Blue Dragon anchors a sample-count timeline to host
time; neither bladeRF path uses hardware sample timestamps. The signal/noise
values are relative receiver measurements, not calibrated dBm. The independent
output preserves those distinctions rather than presenting the values as absolute
RF power or precise over-the-air timing.

Use `--save-iq --iq-limit-mib 512` when further signal analysis is needed.
ICE9 records raw SC8 Q7 IQ samples to `iq.sc8q7`; Blue Dragon records channelized
bursts to `bursts.bdb`. Both recordings have the session's time and soft size
limits. A burst archive and a continuous IQ recording have different
replay and timing properties. Captured samples can support later decoder work,
but recording a waveform does not establish that its protocol was decoded.

Each Blue Dragon burst record is a 2 Msps channelized sample window: either a
squelch-triggered record or a periodic continuous-scan window. Records can
overlap, and the archive does not encode a one-to-one relationship to PCAP
packets. Consequently, `bursts.json` keeps squelch and scan-window counts
separate from decoded-packet counts: neither record counts nor summed record
durations establish a protocol, unique on-air duration, capture continuity or
channel occupancy. Its signal and noise values are relative receiver estimates
rather than calibrated dBm.

Burst-family classification uses those same validated 2 Msps records. An ideal
uniform scalar cancels from its envelope ratios and phase differences, but
quantization, clipping and AGC can still change the retained evidence; stored
scale and receiver metadata are record-relative rather than calibrated power. A
50 us same-or-adjacent-bin connectivity tolerance associates records into
candidate events, while multibin width uses the original half-open intervals.
The 2 Msps channelized bins overlap. A group can therefore contribute incidence
to more than one bin, so those incidence counts are neither unique-signal
counts nor channel occupancy; zero-record family/frequency combinations are
omitted from the sparse report.
Detector timestamps, squelch tails, optional EDR pre-roll, AGC, phase aliasing
at 2 Msps and incomplete channelized records all limit interpretation. In
particular, an FSK-like result does not establish Bluetooth, packet validity,
symbol timing or successful decoding; unsupported or ambiguous records remain
separately counted rather than being forced into a protocol label.

[le-phy]: https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-62/out/en/low-energy-controller/radio-physical-layer-specification.html
[ll]: https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-62/out/en/low-energy-controller/link-layer-specification.html
[ad-types]: https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/CSS_v14/out/en/core-supplementary-features/data-types-specification.html
[le-security]: https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-62/out/en/low-energy-controller/low-energy-link-layer-security.html
[ice9]: https://github.com/mikeryan/ice9-bluetooth-sniffer/tree/788c5bce998a2d15c6b26a7d729ad81a5d28a869
[blue-dragon]: https://github.com/alphafox02/blue-dragon/tree/7bc9ec6b9228852b752f7309e46ecb186b87b2eb
[oversample]: https://github.com/Nuand/bladeRF/blob/fcf9423325ae49f5fdd2e5b52ab68bfc2576ad47/host/libraries/libbladeRF/src/board/bladerf2/bladerf2.c#L1210-L1227
