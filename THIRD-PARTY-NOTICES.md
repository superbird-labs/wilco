# Third-party notices

Code in Wilco that comes from other projects, with each one's licence notice.

## superworkspace (browser package)

`crates/wilco-core/src/browse/dom.js` is `packages/browser/sw_browser/dom.js` from superworkspace (github.com/madalintat/superworkspace), verbatim below its header. These files port its design or code, each naming the file it ports in its first lines: `cdp.rs` (`sw_browser/cdp.py`), `refs.rs` (`sw_browser/refs.py`), `snapshot.rs` (`sw_browser/snapshot.py`), `page.rs` (`sw_browser/page.py`), `receipt.rs` (`sw_browser/receipts.py`), `session.rs` (`sw_browser/cookies.py`, `sw_browser/storage.py`), `walls.rs` (`service/walls.py`), and `logins.rs` (`service/store.py`, design only), all in `crates/wilco-core/src/browse/`.

superworkspace is the owner's own project, contributed to Wilco under Wilco's MIT licence ([`LICENSE`](LICENSE)), Copyright (c) 2026 superbird labs.

## ego-lite

The ref registry in `crates/wilco-core/src/browse/refs.rs` follows ego-lite's `page-ref-registry.ts`, and the snapshot rules in `snapshot.rs` follow its `native-snapshot-ref-requirement.md`. Its notice, MIT, Copyright (c) 2026 CitroLabs, is in [`crates/wilco-core/src/browse/LICENSE-ego-lite.txt`](crates/wilco-core/src/browse/LICENSE-ego-lite.txt).

## symphonia

Wilco reads recordings in Rust, when ffmpeg is not installed, with symphonia 0.5 (`crates/wilco-core/src/decode.rs`). symphonia is licensed under the Mozilla Public License 2.0, Copyright (c) 2019-2024 The Project Symphonia Developers; its source is at github.com/pdeljanov/Symphonia and Wilco uses it unmodified.

## pdf-extract and lopdf

Wilco reads PDFs in Rust, when poppler is not installed, with pdf-extract 0.12 and lopdf 0.42 (`crates/wilco-core/src/docs.rs`). Both are MIT licensed and used unmodified: pdf-extract, Copyright (c) 2017 Jeff Muizelaar (github.com/jrmuizel/pdf-extract), and lopdf, Copyright (c) 2016 J-F-Liu (github.com/J-F-Liu/lopdf).
