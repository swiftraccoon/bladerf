# RF dashboard

Run an RX1 scan from a desktop or phone. Select individual signals, watch the
receiver tune, and inspect source identifiers, decoded messages and packet bytes.

## Quick start

Build the [monitor and decoder workers](../digital-monitor/docs/guide.md) from
the workspace root, then launch the console.

```sh
cargo run --locked --release -p rf-dashboard
```

Open [the dashboard](http://127.0.0.1:8787), check the signals of interest
and select **Start monitoring**. **Inspect record** opens the decoder fields
for a retained transmission. **Archive** opens saved decoded data from earlier scans.

The [operator guide](docs/guide.md) covers phone access, target tuning,
receiver activity and retention.
