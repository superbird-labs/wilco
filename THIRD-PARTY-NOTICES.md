# Third-party notices

Code in Wilco that comes from other projects, with each one's licence notice.

## superworkspace (browser package)

`crates/wilco-core/src/browse/dom.js` is `packages/browser/sw_browser/dom.js` from superworkspace (github.com/madalintat/superworkspace), verbatim below its header. These files port its design or code, each naming the file it ports in its first lines: `cdp.rs` (`sw_browser/cdp.py`), `refs.rs` (`sw_browser/refs.py`), `snapshot.rs` (`sw_browser/snapshot.py`), `page.rs` (`sw_browser/page.py`), `receipt.rs` (`sw_browser/receipts.py`), `session.rs` (`sw_browser/cookies.py`, `sw_browser/storage.py`), `walls.rs` (`service/walls.py`), and `logins.rs` (`service/store.py`, design only), all in `crates/wilco-core/src/browse/`.

superworkspace is the owner's own project, contributed to Wilco under Wilco's MIT licence ([`LICENSE`](LICENSE)), Copyright (c) 2026 superbird labs.

## ego-lite

The ref registry in `crates/wilco-core/src/browse/refs.rs` follows ego-lite's `page-ref-registry.ts`, and the snapshot rules in `snapshot.rs` follow its `native-snapshot-ref-requirement.md`. Its notice, MIT, Copyright (c) 2026 CitroLabs, is in [`crates/wilco-core/src/browse/LICENSE-ego-lite.txt`](crates/wilco-core/src/browse/LICENSE-ego-lite.txt).
