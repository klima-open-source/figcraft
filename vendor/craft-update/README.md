# craft-update, patched

`crates/update` of [storytold/craft-libs](https://github.com/storytold/craft-libs) at
`6086036ba1adcaca4dc460da2810a870b02a837a` (MIT OR Apache-2.0), without its tests.

Two changes:

- `App` has a `mac_team`, the Apple Developer team whose signature a macOS update must carry.
  Upstream accepts only ArtCraft's team, so an app signed by anyone else can never update itself on
  a Mac. The default is still ArtCraft's.
- A self-update looks for its file under every name in `App::stems` (`former_ids` too), as the rest
  of the crate does. Upstream looks only for `<id>-…`, and Kligma's files are `kligma-…`.

When the craft-libs revision in the root `Cargo.toml` moves, copy the crate again and make the same
changes, or drop this folder and the `[patch]` if craft-libs has them by then.
