# StorageSniffer

Shows what fills a Windows drive, as folder bars and as blocks sized by the space they take.

This version only reads. It has no code that deletes, moves or changes files.

## What is where

| Folder | What it does |
| --- | --- |
| `crates/scan/src/mft.rs` | Fast scan: reads the NTFS file index from start to end. Needs administrator rights |
| `crates/scan/src/walk.rs` | Fallback scan: lists every folder with several workers |
| `crates/scan/src/win.rs` | Opens drives and folders through Windows, for reading only |
| `crates/scan/src/tree.rs` | Builds the folder tree and adds up sizes |
| `crates/scan/src/layout.rs` | Places the blocks of the map |
| `crates/scan/src/kind.rs` | Marks Windows, programs and the Recycle Bin |
| `crates/cli` | Command line version, for tests and speed comparisons |
| `tests` | Checks against real NTFS drives on Linux and Windows |

## How sizes are counted

- The size shown is the space taken on the drive, "Size on disk" in Windows.
- A file with several names is counted once.
- Links to other folders aren't followed.
- Anything that couldn't be read is listed, never silently left out.

## Try the scanner

In a terminal opened as administrator:

```
cargo run --release -p sniffer-cli -- C: --depth 2
```
