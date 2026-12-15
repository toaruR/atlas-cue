# Agent Session Lens

This directory contains a snapshot of the `lens-core` source from the local Agent Session Lens checkout at `D:\vagrant\harnesses\agent-session-lens` (checkout HEAD `8139915d10562a14df9f233b8b788459855817e4`).

The crate manifest declares its workspace metadata locally and disables automatic binary targets. The [MIT license](LICENSE) is included.

Local change in `src/agy.rs` — pass the native database path to SQLite with `SQLITE_OPEN_READ_ONLY`. This keeps `#` and `%` in folder names literal and preserves WAL visibility.
