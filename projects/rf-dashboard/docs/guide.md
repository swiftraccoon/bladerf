# Use the live console

The dashboard runs on the Linux host with the receiver. Open the same console in
several browsers to share one session. Closing a tab leaves the receiver running.
Select **Stop monitoring** to finish acquisition and inspect the decoded records.
Ctrl-C in the server terminal also requests shutdown.

## Select signals and tune RX1

Each checkbox enables a decoder. Select any combination, then choose
**Start monitoring**. Open **Adjust tuning** to change channel frequencies,
LoRa bandwidth, spreading factor, sync word or packet dwell. While receiving,
**Edit scan targets**
lets you change the selection. **Apply changes** drains the current capture
and starts a new session. An unchanged selection keeps the session running.

| Target | Default tuning | Example record contents |
| --- | --- | --- |
| Wi-Fi | 2,437 MHz center | MAC transmitter when present, receiver, SSID or frame body |
| Bluetooth LE | Same 20 MHz window | Advertiser, scanner or initiator when present, advertising fields or link bytes |
| IEEE 802.15.4 | Same 20 MHz window | Source and destination addressing and MAC data |
| APRS | 144.390 MHz | AX.25 source, destination, path and information field |
| AIS | 161.975 MHz | Reporting MMSI, message type and payload |
| TPMS | 315 MHz | Sensor identifier, decoded measurements and flags |
| OOK sensors | 433.920 MHz | Sensor/model identifier and measurements where available |
| LoRa packets | 906.875 MHz, 250 kHz, SF11, sync 43 | CRC-checked payload bytes and compatible Meshtastic routing headers. Sync 52 enables LoRaWAN join fields |
| ADS-B | 1,090 MHz | Aircraft address or announced address, type code and available identification |
| LTE | 751 MHz carrier; optional 729–803 MHz raster | Physical cell ID, carrier, band/EARFCN context, SIB1 PLMN/TAC/cell identity, retained SIB2–SIB8 configuration, and count-only paging/RAR summaries when decoded |
| 5G NR | 631.350 MHz SS reference, 15 kHz spacing; optional 617–652 MHz raster | Physical cell ID, SS reference, band/NR-ARFCN/GSCN context, synchronization periodicity, SIB1 PLMN/TAC/cell identity, retained SIB2–SIB5 configuration, and count-only paging/RAR summaries when decoded |

Cellular raster modes are optional. Enable **LTE raster scan** to search every
100 kHz carrier in an inclusive range, or **5G NR raster scan** to search the
global synchronization raster in a half-open range at 15 kHz, 30 kHz, or both.
Each range may be at most 1 GHz wide. The native planner checks the storage
and replay budgets before switching scans. A rejected range leaves the current
scan running. The LTE planner captures the full occupied downlink around each
candidate carrier. Leaving raster mode off selects the single LTE carrier and
NR profile shown in the table.

The 2.4 GHz decoders share one rolling capture. IEEE 802.15.4 requires a center
between 2,433 and 2,437 MHz. The other targets use sequential sweep dwells.
Selecting both groups alternates four rolling segments with one sweep pass.
RX1 hears one window at a time. As soon as a capture returns RX1, the next
visit can start while the preceding decoder works. Two outstanding visits can
fill the queue and pause acquisition until one finishes.

Build the [digital monitor and its decoder workers](../../digital-monitor/docs/guide.md#segmented-rx1-monitoring)
for the rolling targets. Sweep-only sessions use the native receive stack and
the following release binaries.

```sh
cargo build --locked --release -p bladerf-lab -p rf-observatory -p rf-dashboard
```

Selecting LoRa packets also needs the [LoRa file worker](../../../tools/bladerf-lora-worker/README.md).
Adjust the packet dwell for the expected airtime. The default requests 750 ms
on the LoRa channel. A partial packet may yield no record.

## Open the console on a phone

Bind to the radio host’s LAN address on a trusted network. Replace the example
address with the host’s address, then open that same URL on the phone.

```sh
target/release/rf-dashboard --listen 192.168.1.20:8787
```

Enter the pairing code printed in the server terminal. Every paired browser can
start and stop the shared session. The code and browser authorizations expire
when the server restarts. The built-in listener uses plain HTTP. For remote
access use an encrypted tunnel to the loopback listener. When launching outside
the checkout, pass its path with `--workspace`.

## Read a session

**Receiver activity** polls four times a second during acquisition. Sweep markers
show capture centers and planned dwell times in visit order. The decoder channel
can sit away from the center to avoid DC interference. A marker advances after
the worker retunes and marks the dwell captured when it publishes the IQ sidecar. Brief
dwells can finish between browser updates. The display also distinguishes
capture verification and replay. A rolling visit shows the latest published IQ
segment and the latest release with verified decoder results.

**Packet inspector** shows decoded transmissions, source identifiers when
available, message fields and payload bytes. Protocol filters show session
totals. Control frames can have a receiver address only. A physical cell ID
identifies a radio cell locally. Open **Inspect record** for its broadcast
fields. Meshtastic headers identify the origin even across relays. Protected
bodies remain opaque.

To suppress routine traffic, open **Hide transmission types** in the packet
inspector. Check one or more types, such as Wi-Fi beacons, Wi-Fi ACKs or LTE
broadcast MIBs, and select **Apply filters**. MIB-only filters keep cell rows
with decoded system information, paging or random-access responses visible.
Recently seen and already hidden types appear first. Expand a protocol to hide a type before its next reception.
**Show all types** clears the selection. Each browser remembers its choices.
Scan targets, session totals and the archive continue to cover every enabled
decoder. The packet list holds still while you edit and returns to its previous
update mode when you finish.

Quiet reads leave the latest findings visible. The live table samples up to
32 rows per report across the last 32 reports with data. **Pause packet
updates** holds the page while acquisition continues. **Archive** lets you
browse and download the complete saved observations, including records from
previous sessions. These survive restarts and are collected with the browser
closed.

## Storage and recovery

Each nonempty visit or continuous rolling segment writes a private gzip JSON
Lines file under `artifacts/rf-dashboard/archive/`. Records include the
decoder fields, frequency, capture context and publication time. OOK protocols
can report several validated copies in one transmission. Quiet reads produce
no archive file. The monitor releases processed IQ and removes completed visit
directories after verifying their decoded records.

The default archive budget is 256 MiB including up to 32 MiB of staging space,
with up to 4,096 files. Capture stops when the archive fills. Choose a larger
budget with `--archive-mib`, or select `--when-full rotate` to evict the oldest
files. The monitor reserves 4 GiB of free space for capture and processing.
Sweep IQ is capped at 320 MiB per visit. Rolling capture uses up to eight raw
slots of 80 MB plus decoder working space.

A failed archive write preserves the source and reports its session directory.
After freeing space or correcting the failure, run the command below with the reported directory name. Recovery
checks the session lock and native receipts before removing completed scratch.
Incomplete captures remain available for offline inspection.

```sh
target/release/rf-dashboard --archive-mib 512 --recover-session session-XXXXXX
```

Use the [sweep CLI](../../rf-observatory/docs/sweeps.md) for durable raw IQ,
frequency rasters and additional decoders. The console currently exposes the
targets listed above. CLI-only targets include Morse, FM RDS, DMR, DECT,
Wi-Fi HaLow, UAT, SCM/SCM+, Efergy, WH51, WS90 and RS41.

The Wi-Fi checkbox uses the rolling decoder. The separate HE20/VHT20
single-user payload receivers operate on [saved Wi-Fi IQ](../../wifi-monitor/docs/replay.md).
Bluetooth LE Coded replay, Bluetooth Classic candidate inspection and optional
IEEE 802.15.4 soft-decision experiments also have separate CLI workflows.
