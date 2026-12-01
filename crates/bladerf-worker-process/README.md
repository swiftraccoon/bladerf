# Worker process supervision

The Profile-2 IPC clients use this library to own a child process group and
join an I/O thread after its pipes close. The RF dashboard polls its receive
workers and can interrupt a Unix leader to let it drain its children.
Callers own their protocol, deadlines and recovery behavior.

From the workspace root, run the host tests and generate the API reference.

```sh
cargo test --locked -p bladerf-worker-process
cargo doc --locked -p bladerf-worker-process --no-deps --open
```
