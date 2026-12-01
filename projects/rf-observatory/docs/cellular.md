# Cellular broadcast decoding

## Identify LTE broadcast synchronization

`identify iq lte` checks one candidate carrier in saved 20 MSps little-endian
SC16 Q11 IQ. Provide the actual acquisition center from the capture sidecar
and leave 1 MHz on either side of the carrier inside the central 80% of the
capture.

```sh
target/release/rf-observatory identify iq lte captures/downlink.sc16q11 \
  --center-hz 749000000 --channel-hz 751000000 --output artifacts/lte.json
```

The report identifies LTE physical cell IDs on FDD and TDD carriers with
normal or extended cyclic prefixes, using the synchronization-symbol
placement for the detected grid. It requires three or more primary and
secondary synchronization matches for the same ID and grid with alternating
subframes 0 and 5 at successive 5 ms intervals.
The [physical-layer specification](https://www.etsi.org/deliver/etsi_ts/136200_136299/136211/18.00.01_60/ts_136211v180001p.pdf)
defines the synchronization signal placement and sequences in section 6.11.

Replay analyzes the first 100 ms by default. `--max-samples` can select up
to 10 million original-rate samples (500 ms), and the report hashes that
prefix. The synchronization search retains up to 4,096 primary candidates
ranked by normalized correlation and reports how many candidates the cap
omitted. Each admitted observation retains the winning coarse carrier-offset
hypothesis in hertz. Reported indices refer to the 1.92 MSps
channel, including its FIR delay. A shorter dwell can report candidates
before enough recurring observations exist to identify a cell.

Reports include `frequency_contexts` for the selected LTE downlink center:
candidate E-UTRA bands from TS 36.101 Table 5.7.3-1, the downlink EARFCN,
and the paired uplink center and EARFCN where a pairing exists. Band 66 can
provide downlink-only channel context above its paired range. Overlapping
bands appear because frequency alone cannot select among them.

Each admitted cell includes synchronization `measurements`: strongest and mean
PSS/SSS scores, coarse carrier-offset range and mean, fitted timing drift in
parts per million, and maximum residual from the fitted timing comb. Drift
combines transmitter and receiver clock error. When observations outside the
primary run form a second valid timing comb for the same PCI and grid, the
report adds `alternate_sync_run`; treat it as possible PCI collision or
multipath evidence, not as a separate confirmed cell. TDD cells also include
`tdd_activity`: relative mean channelized power for subframes 0 through 9
across complete observed frames. It is activity evidence only and does not by
itself identify the TDD UL/DL configuration or decode PRACH.

### Scan an LTE carrier grid

```sh
target/release/rf-observatory identify iq lte-raster captures/downlink.sc16q11 \
  --center-hz 751000000 --lower-hz 744000000 --upper-hz 758000000 \
  --output artifacts/lte-raster.json
```

Both endpoints are inclusive and must be multiples of 100 kHz. Every
carrier uses the same 1 MHz capture margin and the selected prefix of the
same IQ file. The report records one source SHA-256 and lists evidence for
each carrier in frequency order. A shared channelizer reads the source once.

The default prefix is 50 ms. Analysis holds up to 16 million channelized
complex samples in total. If the selected prefix exceeds that limit, shorten
it with `--max-samples` or use a narrower frequency range. All carriers use
the same synchronization and repetition checks as `identify iq lte`.

### Replay LTE across a completed sweep

```sh
target/release/rf-observatory identify series lte captures/downlink-series \
  --lower-hz 744000000 --upper-hz 758000000 \
  --output artifacts/lte-sweep.json
```

Use `identify sweep` for one completed sweep or a standalone pass. Every dwell
uses its actual tuning to select the requested carrier centers inside the
same margin as raster replay. The report lists uncovered carrier ranges and
ranges whose only visits were too short. The selected prefix must contain at
least 206,334 original samples to include three nominal synchronization
occasions on every supported grid. Each replayed dwell carries its IQ prefix
and capture hashes.
A cell reported in two dwells contributes two reports.

`--max-samples-per-dwell` defaults to 1 million original samples (50 ms).
`--max-total-channelized-samples` defaults to 256 million across all replayed
carriers and dwells. The 16 million channelized-sample raster limit also
applies to each dwell. If a plan exceeds either limit, the command fails
before reading IQ samples. For longer captures, narrow the frequency range
or shorten the selected prefix.

### Verify the LTE broadcast channel

Add `--lte-pbch` to any LTE replay command or to `identify sweep combined` with
`--lte-range-hz`. The decoder uses the same channelized samples. For each
FDD or TDD cell it checks subframe 0 for the Physical Broadcast
Channel (PBCH); TDD PSS timing is re-anchored to the preceding subframe 0.
Normal-CP quarters carry 480 coded bits and extended-CP quarters carry 432.
The frame clock from synchronization also schedules checks
throughout the saved prefix when an individual match is weak. At least two
CRC-valid checks from disjoint radio frames must agree on timing and cell
configuration. Each result identifies the observed or inferred start,
transmit antenna ports, system frame number, and public Master Information
Block (MIB) settings. The MIB also reports `sib1_br_scheduled`: a nonzero
`scheduling_info_sib1_br` index means the cell schedules SIB1-BR for
bandwidth-reduced UEs; zero means it does not. This is evidence of the BL/CE
system-information entry point, not a decode of SIB1-BR itself. The count is
per carrier and dwell. Synchronization findings still appear when broadcast
confirmation is unavailable.

With `--lte-sib1`, PBCH-confirmed FDD cells with a 6-resource-block downlink
also attempt SIB1 recovery from subframe 5 of even system frames in the same
prefix: PCFICH, PHICH-excluded PDCCH blind decode for DCI format 1C with
SI-RNTI, QPSK PDSCH demodulation, DL-SCH turbo decoding with CRC-24A, and
UPER parsing. A successful result adds PLMN identities, tracking area code,
28-bit cell identity, cell-barred and reselection flags, q-RxLevMin, frequency
band indicator, scheduling information, and system information value tag.
Wider FDD carriers and TDD carriers are searched directly on the retained
20 MSps samples with fractional-window tone extraction; TDD attempts each
possible PHICH group multiplier for subframe 5 because the UL/DL
configuration is only known after SIB1 decoding.

With `--lte-system-information` (which implies SIB1), root
`schedulingInfoList` entries are searched in their SI windows using the
window placement in [TS 36.331 §5.2.3](https://www.etsi.org/deliver/etsi_ts/136300_136399/136331/15.06.00_60/ts_136331v150600p.pdf).
Each scheduling entry reports a coverage state distinguishing a decoded
message, a window outside the retained dwell, a window with no eligible
downlink subframe, a carrier outside the sampled band, an unsupported
schedule, a decode failure, and exhaustion of the bounded attempt budget.
Distinct CRC-confirmed messages retain SIB2 PCCH/BCCH, access-barring,
random-access, timer and MBSFN fields; SIB3 reselection fields; SIB4/SIB5
neighbour and excluded-cell data; SIB6 UTRA carriers; SIB7 GERAN frequency
groups; and SIB8 CDMA2000 band classes, thresholds and pilot offsets.
Extension SIB open types are skipped without retaining their contents, and
CDMA2000 system-time, registration and long-code fields are traversed only.
A message containing root SIB9, SIB10 or SIB11 is left undecoded because root
alternatives have no length delimiter. Version 1 attempts DCI format 1C only
and, for TDD, full downlink subframes rather than DwPTS. The root schedule is
marked partial when SIB1 signals an undecoded non-critical-extension chain,
which can contain extended scheduling entries.

With `--lte-paging`, PBCH-confirmed FDD cells also blind-search paging
subframes 0, 4, 5, and 9 for P-RNTI DCI format 1C and every subframe for
RA-RNTI values 1-10. When later system information is also requested and
SIB2 supplies PCCH configuration, paging instead uses the paging frames and
subframes derived from `defaultPagingCycle` and `nB`; this can miss paging
for a UE-specific DRX cycle shorter than the broadcast default. The blind
search remains the fallback without SIB2. Reports are count-only: paging
records are aggregated by identity kind and core-network domain, and RAR
entries keep only the preamble index and a 500 m timing-advance distance
bin. Raw IMSI, S-TMSI, temporary C-RNTI, and UL grant values are never
retained. On TDD, the wideband fallback checks full downlink subframes from
the decoded SIB1 assignment, or subframes 0 and 5 if that assignment is
unknown. It considers RA-RNTIs 1–60 and excludes special subframes.
Each cell's `activity_coverage` gives the microseconds actually checked
for paging and random access separately. Repeating a control-channel
hypothesis for one subframe contributes airtime only once.

## Identify NB-IoT synchronization

`identify iq nb-iot` checks one FDD NB-IoT anchor carrier in saved 20 MSps
IQ. Provide the anchor-carrier center; the channelizer is offset by 7.5 kHz
so the twelve 15 kHz tones land on the 1.92 MSps FFT grid.

```sh
target/release/rf-observatory identify iq nb-iot captures/narrowband.sc16q11 \
  --center-hz 751000000 --channel-hz 751000000 --nb-pbch \
  --max-samples 14000000 --output artifacts/nb-iot.json
```

The detector requires at least three NPSS repetitions at successive 10 ms
frame intervals and a matching NSSS four subframes after an NPSS. It reports
the 504-value narrowband cell identity, the NSSS frame number modulo 8,
NPSS timing/score observations, and coarse carrier offsets. With `--nb-pbch`
and a complete aligned eight-frame NPBCH sub-block, it also reports the
CRC-valid antenna-port hypothesis, sub-block index, derived system frame
number at that sub-block, and MIB-NB fields including operation mode. NPBCH
does not carry PLMN or a global cell identity; those require SIB1-NB.

With `--nb-sib1` (which implies `--nb-pbch`), the fixed FDD SIB1-NB NPDSCH
schedule in subframe 4 is searched using the MIB scheduling index. The eight
coded portions are soft-combined across the repetitions present in the
retained dwell, and a successful CRC/UPER decode reports the PLMN list,
tracking area code, 28-bit cell identity, access and cell-selection fields,
band indicators, downlink bitmap, SI scheduling list, SI window, frame
offset, and value tags. Coverage distinguishes a decoded message, no
scheduled subframe in the dwell, incomplete coded portions, a decode
failure, and reserved scheduling values 12–15. SIB1-NB has a 2560 ms period,
so a capture intended to cover a complete period needs more than 51.2
million input samples; for example, use `--max-samples 52000000` with a
sufficiently long recording. Additional transmissions in subframe 3 are not
needed for this search and are ignored in version 1.

## Identify 5G NR broadcast synchronization

Use the SS raster reference frequency and SS/PBCH subcarrier spacing from
[TS 38.104 v16.20.0 §5.4.3](https://www.etsi.org/deliver/etsi_ts/138100_138199/138104/16.20.00_60/ts_138104v162000p.pdf).
Profiles use `SS_REF_HZ:SCS_KHZ` with 15 or 30 kHz spacing. PSS and SSS must
fit in one guarded sideband of the 20 MSps Q11 recording. The receiver
reports a physical cell ID after repeated PSS and SSS matches at a supported
spacing. The result describes downlink synchronization.

```sh
target/release/rf-observatory identify iq nr captures/downlink/wideband.sc16q11 \
  --center-hz 628000000 --profile 631350000:15 --output artifacts/nr.json
target/release/rf-observatory identify series nr captures/downlink-series \
  --profile 631350000:15 --output artifacts/nr-sweep.json
```

Sweep replay accepts up to 16 profiles and records covered, short and replayed
dwells. It reads each eligible IQ prefix once and charges channelized samples
per profile. The default prefix cap is 200 ms, and at least 6 ms must be saved
for the shortest repetition check. A longer recording can include more
repetitions. Use `--nr-profile` with `identify sweep combined`, which checks NR and LTE
independently against `--max-total-channelized-samples`.

### Search the NR synchronization raster

```sh
target/release/rf-observatory identify series nr captures/downlink-series \
  --nr-raster --nr-raster-hz 617000000:652000000 \
  --nr-scs-khz 15 --plan-only
```

The command generates global SS raster positions and reports their GSCNs.
The frequency interval is half-open. Omit it to use the saved capture's
span. Omit the spacing option to check both 15 and 30 kHz. The global raster
can include positions outside a particular operating band's raster.

Preview lists covered visits, visits with short prefixes, and the planned
work without reading IQ payloads. Replace `--plan-only` with `--output` to
replay. Raster replay reads each eligible dwell once and reuses one
channelized buffer across its profiles. The same raster options work with
`identify sweep combined`.

### Verify the NR broadcast channel

Add `--nr-pbch` to `identify iq nr`, `identify sweep nr`, or `identify sweep combined`
with an NR selection. The complete SS/PBCH block must fit in one guarded
sideband. Replay checks up to 64 synchronization observations per profile
and dwell, prioritizing the strongest joint PSS and SSS matches. The
per-profile result records observations examined, observations omitted by
the cap, and blocks that pass the CRC and yield a Master Information Block
(MIB). A profile outside the PBCH sideband keeps its synchronization results.

The decoder checks FR1 blocks with four or eight candidate SSB positions and
reports the frame number, SSB index, common spacing, and broadcast cell
configuration. One validated observation can have multiple interpretations
when the physical channel does not distinguish the candidate counts. The
report counts that observation once.

Saved NR IQ and sweep reports use schema 2. In a checked PBCH result,
`sib1` is a list with at most one decoded SIB1 per physical cell ID.
System information, paging and random-access rows also carry their cell ID.
`activity_exposure` records the checked paging and random-access slot counts
and slot duration for each cell. Combined replay embeds the NR report under
its own versioned header. Build the dashboard and observatory together when
upgrading.

Each NR channel includes `frequency_contexts` with candidate operating bands,
the synchronization reference's global NR-ARFCN, and its GSCN when it lies on
the synchronization raster. Each admitted cell includes the same strongest/mean
sync-score, carrier-offset and timing-drift `measurements` as LTE. Checked
PBCH evidence also aggregates CRC-valid interpretations by physical cell ID,
SSB index and candidate count in `ssb_measurements`. The 64-observation PBCH
cap is allocated round-robin by physical cell ID before strongest-first
selection within each cell. The MIB field `sib1_associated` is false for FR1
`k_ssb` values above 23, which have no associated CORESET#0/Type0 SIB1 search
space on that block. It does not prove that no SIB1 exists elsewhere on the
carrier. When SIB1 is associated, each MIB interpretation also includes
`sib1_search_candidates`: the FR1 CORESET0 resource-block/symbol table entries,
derived frequency range and center, and the first Type0 monitoring slot and
symbol for that SSB index. SCS pairs with two minimum-channel-bandwidth table
families return both candidates. With `--nr-sib1`, candidates continue
through Type0-PDCCH blind decoding, QPSK PDSCH demodulation, LDPC
base-graph-2 decoding with transport CRC, and UPER parsing; at 30 kHz both
Case B and Case C SSB first-symbol patterns are tried. A successful result
adds PLMN identities, tracking area code and RAN area code when present, the
36-bit cell identity, operator-reservation flag, and q-RxLevMin. Transport
blocks above 3824 bits, base-graph-1 coding, and MCS indices above the QPSK
table entries are not attempted yet. With `--nr-paging`, Type0 occasions are
also blind-searched for P-RNTI paging and RA-RNTI Msg2 (recovered from the
DCI CRC mask); paging and RAR reports are count-only, retaining no raw
NG-5G-S-TMSI, fullI-RNTI, temporary C-RNTI, or UL grant values.

With `--nr-system-information` (which implies SIB1), a fail-soft second
SIB1 walk adds `si-SchedulingInfo` and the initial downlink BWP, CORESET,
search-space, BCCH and PCCH configuration when it can be traversed. The
identity result is retained if that tail is absent or unsupported. Scheduled
other SI is searched only on Type0 occasions when the other-SI search space
is absent or explicitly SearchSpace#0, SIB1 uses the default PDSCH
time-domain table, and the scheduled PDSCH cannot overlap any candidate SSB
position. Each scheduling entry distinguishes decoded, window-outside-dwell,
outside-capture-band, unsupported search-space or PDSCH allocation,
SSB-overlap-not-attempted, no-eligible-slot, decode-failed, unsupported
schedule and attempt-limit states. Distinct messages retain SIB2 reselection
fields, SIB3 intra-frequency neighbours/exclusions, SIB4 inter-frequency
carriers and neighbours, and SIB5 E-UTRA carriers and neighbours. Root
SIB6 through SIB9 abort that message rather than being skipped, extension
SIB open types are skipped without retaining contents, and on-demand entries
are attempted opportunistically in their windows but never reported absent
merely because no UE requested them. If SIB1 supplies downlink search-space
configuration, paging and random-access monitoring use only the searches
explicitly assigned to SearchSpace#0. Other configured spaces are outside
this decoder's coverage. Without a decoded configuration the receiver can
blind-search Type0 occasions. Checked airtime is recorded per cell and search.

## GSM BCCH

Identify one GSM BCCH carrier in saved IQ with:

```sh
target/release/rf-observatory identify iq gsm captures/gsm.sc16q11 \
  --center-hz 950000000 --channel-hz 950400000 --arfcn 77 \
  --max-samples 20000000 --output artifacts/gsm.json
```

The receiver channelizes the selected carrier, synchronizes with FCCH and
SCH, and reports BSIC (NCC/BCC), reduced frame number, and reconstructed
TDMA frame number. It then decodes the four-burst BCCH blocks in frames
2–5 of each 51-frame multiframe and selectively parses SI1, SI2, SI2bis,
SI2ter, SI3, and SI4. SI3/SI4 provide the PLMN, location area code, and—
for SI3—the 16-bit cell identity; SI1/SI2 variants provide cell-allocation
and neighbour BCCH ARFCN lists. Other BCCH system-information types are
recognized but their rest-octet contents are not retained. Differential
GMSK demodulation is used in version 1, so strong adjacent-channel or
multipath conditions can prevent the SCH parity or BCCH Fire-code checks
from passing even when a carrier is visible. A one-second capture can
contain an SCH and one BCCH block, but collecting the full rotating SI1–SI4
set generally requires several seconds; the default prefix is one second
and `--max-samples` accepts up to three seconds.

## Maintain a cellular inventory

Individual LTE, NR, NB-IoT and GSM reports describe one dwell or replay. Use
`cellular-inventory update` to fold saved report JSON into a persistent local
inventory and report the changes from that update:

```sh
target/release/rf-observatory cellular-inventory update \
  --state artifacts/cellular-inventory.json \
  --output artifacts/cellular-inventory-update.json \
  artifacts/lte-sweep.json artifacts/nr-sweep.json
```

The command accepts single-carrier, LTE raster, NR, NB-IoT, sweep, series and
combined replay reports. It creates the state when absent, replaces it
atomically after a successful update, and takes an exclusive lock through the
sidecar `<state>.lock`. The update report is a new file; omit `--output` to
print JSON to stdout. State and update reports use schema 2. Rebuild a legacy
inventory from its source reports into a new state file. The earlier aggregate
exposure cannot be separated into checked paging and random-access airtime.
Updates that exceed the 64 MiB state limit preserve the previous file.
`--dry-run` extracts and assesses reports without creating or
changing state.

By default, each report's observation time is its file modification time.
Use `--observed-at-unix-ms` when replaying historical artifacts if that proxy
is wrong. Re-ingesting byte-identical report content is a no-op for cell
counts because source SHA-256 values are retained in the state. A separate
recording of the same cell is a new observation.

The LTE, NR and NB-IoT global keys use a broadcast PLMN and cell identity.
PLMNs announced together provide aliases for the same cell. A tracking-area
change remains part of that cell’s history. A GSM global key also includes
the location area code. Until a global identity is decoded, LTE and NR use
frequency and physical cell ID, NB-IoT uses anchor frequency and narrowband
cell ID, and GSM uses channel frequency and BSIC, including SCH-only results.
Later broadcast identity evidence promotes the matching provisional key to the global key while retaining its history. If a
known frequency/physical identity later carries a different global identity,
the inventory keeps the cells separate and reports that conflict rather than
silently merging them.

Each entry retains first and last observation times, observation and report
counts, frequencies, candidate bands, physical IDs, bounded MIB/SIB1 and
retained later-SI configuration history with SHA-256 hashes, synchronization and differential
clock measurement statistics, and count-only paging/RAR totals. Update
findings cover new and newly linked cells, conflicting previously observed
broadcast fields, physical-ID or frequency changes, reassigned physical
identities, ambiguous synchronization-only matches, alternate LTE sync runs,
large differential clock changes against the same reference, IMSI paging
counts, and paging/RAR rate spikes. Each rate needs 10 seconds of checked
baseline airtime for that cell and search. Subsequent dwells accumulate into
non-overlapping windows of at least one checked second. A spike requires at
least 10 messages, a rate at least ten times the baseline, and an increase
of at least one message per second. Historical inputs contribute to totals
while the latest observation supplies the current identity. The first decode of a
previously unknown MIB or SIB1 field establishes its configuration baseline.

These findings are change evidence, not a stingray or mobile-honeypot
classification. The inventory does not infer disappearance from a report that
did not cover a cell, does not observe UE attachment authentication or
downgrade behavior, and contains no vendor, model or serial-number identity:
cellular broadcasts do not carry those base-station fields. The state contains
longitudinal infrastructure identities and frequency history; keep it in a
private, ignored artifacts path rather than committing it.
