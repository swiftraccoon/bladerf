# Aircraft and maritime broadcasts

## Identify AIS stations

```sh
target/release/rf-observatory identify sweep ais captures/marine \
  --channel-hz 161975000 --channel-hz 162025000 --output artifacts/ais.json
```

AIS replay validates the frame check after GMSK, NRZI and bit-stuff decoding.
It also uses the GMSK training sequence to align a phase-tracking decoder
for weak bursts. Both decoding paths require the same frame check.
Reports for message types 1–28 preserve the nine-digit source MMSI, message
type, repeat indicator, payload hex and approximate sample bounds. Types 12
and 14 also preserve the decoded six-bit safety text. Type 18 reports
the Class B unit kind. Type 24 reports the part and available equipment
fields from Part B. [ITU-R M.1371-6, Annexes 2 and 7][ais-spec]

Set `"ais_channel_hz": [161975000, 162025000]` in a signal profile to plan
both VHF channels together. The 60 ms planning floor fits two nominal slots.
Use longer listening windows to observe periodic traffic. The dedicated sweep
command and `identify sweep combined --share-iq` read a common dwell prefix once and
charge decoder work for each covered channel.
[U.S. VHF channels][ais-channels]

Use `identify iq ais FILE --center-hz HZ --channel-hz HZ --output REPORT` for
one saved Q11 channel. Add `--sample-rate-hz 96000` for narrow IQ. At 20 MSps,
the channel must fit in one guarded receive span.


## Decode 1090 MHz extended squitters

```sh
target/release/rf-observatory identify iq adsb captures/1090.sc16q11 \
  --center-hz 1089750000 --sample-rate-hz 4000000 --output artifacts/adsb.json
```

Use the actual center and rate from the capture sidecar. Replay accepts 4 or
20 MSps SC16 Q11 IQ and requires a 1.3 MHz margin around 1090 MHz inside the
central 80% of the capture. The decoder uses the pulse timing and full
24-bit parity check for DF17 and DF18 extended squitters. It also checks
the carrier estimate from the filtered pulses. The estimate can understate
large frequency offsets. See [ICAO Annex 10, Volume IV](https://www.bazl.admin.ch/dam/en/sd-web/SLpAhvMKSY6k/icao_annex_10_aeronauticaltelecommunicationsvolumeiv-surveillanc.pdf),
sections 3.1.2.2 and 3.1.2.3.

The private report retains up to 4,096 frame records and counts any further
validated frames. Identification squitters also report their callsign when all eight characters decode.
It stores exact frame bytes, the raw address field and
preamble positions on the 4 MSps channel grid. To map a position `n` to the
source, use `(n + 1) * input_samples_per_channel_sample - 1` and subtract
the reported filter delay. `--max-samples` selects the original-rate prefix,
which the report binds by SHA-256.

## Replay extended squitters from a sweep

```sh
target/release/rf-observatory identify series adsb captures/observatory-series \
  --max-total-samples 400000000 --output artifacts/adsb-sweep.json
```

Use `identify sweep adsb` for a single completed sweep or pass. The report uses actual
20 MSps tuning readbacks to find dwells that fit the same 1090 MHz margin.
It flags overlap with the spectrum DC guard. Replay includes the saved IQ
in that guard, where receiver DC can affect sensitivity.

The report distinguishes uncovered dwells, covered prefixes shorter than
122 µs, and replayed prefixes. It counts saved and analyzed listening time
and binds each replay to the pass, IQ prefix and acquisition sidecar. Use
`--max-samples-per-dwell` to shorten each prefix. The command rejects a plan
above `--max-total-samples` before it reads IQ. It retains up to 4,096 frame
records across the report and counts later validated occurrences separately.

## Decode 978 MHz UAT ADS-B

```sh
target/release/rf-observatory identify iq uat captures/uat.sc16q11 \
  --center-hz 978000000 --sample-rate-hz 4000000 --output artifacts/uat.json
```

Use the capture's actual center and rate. Replay accepts 4 or 20 MSps
SC16 Q11 IQ. The channel needs a 1.3 MHz margin inside the usable band.
For 20 MSps, a center of 974 MHz places it outside the DC guard.

The decoder checks the 36-bit ADS-B sync and uses Reed–Solomon correction
for Basic and Long frames. The report includes corrected wire bytes with
parity, corrected symbol count, message length, payload type, and the 24-bit
`address_field` with its `address_qualifier`. Use the qualifier to interpret
the address namespace. When nearby alignments produce identical corrected
bytes, the report keeps the alignment that required the fewest corrections.
Approximate sample bounds cover synchronization and the validated codeword
on the original IQ grid. `--max-samples` bounds the
prefix and `--max-frames` caps retained detail. The report binds the prefix
by SHA-256. [ICAO UAT implementation manual, appendices E and G](https://www.icao.int/safety/acp/ACPWGF/ACP-WG-W-1/ACP-WGW01-Report%20on%20A.I.1-Appendix%20D%20-%20UAT%20Imp%20Manual.pdf)

```sh
target/release/rf-observatory identify sweep uat captures/aviation \
  --output artifacts/uat-sweep.json
```

Use `identify series` for a repeated sweep. A signal profile can select both aviation
bands with `"uat": true` and `"adsb": true`. The UAT planner reserves room for
one nominal Long frame. Use longer dwells to observe periodic traffic.
`identify sweep combined --uat --share-iq` can share the prefix with other analyzers.

[ais-spec]: https://www.itu.int/epublications/fr/publication/recommendation-itu-r-m-1371-6-02-2026-technical-characteristics-for-vhf-automatic-identification-system-using-time-division-multiple-access-in-the-maritime-mobile-se/en
[ais-channels]: https://navcen.uscg.gov/us-vhf-channel-information
