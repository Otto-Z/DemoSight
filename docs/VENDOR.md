# Vendored heatel patches

`vendor/heatel` is the pinned upstream checkout of [alexstanovoy/heatel](https://github.com/alexstanovoy/heatel) at commit `c8ade4f26f83cbe2d87d9745a95e21effc8baf54`, with four source-level compatibility changes for CS2 content. The vendored copy is intentionally excluded from the root workspace; the patches are kept separately so an upstream refresh can replay the changes and so every local difference is reviewable.

## Patch order and replay

Apply from the heatel source root in this order:

1. `patches/heatel-vtex-compressed-mips.patch`
2. `patches/heatel-vbib-cs2-vertex-formats.patch`
3. `patches/heatel-material-orm-fallback.patch`
4. `patches/heatel-world-normal-fallback.patch`

The four patches are generated from the real upstream blobs at the pinned commit, not handwritten fixtures. The upstream source was fetched read-only into a temporary directory outside the repository and diffed with `git diff --no-index --no-prefix`; the committed patch files contain the resulting unified diffs. Cargo's generated `Cargo.toml` normalization is not a source patch and is not included.

## What each patch changes

### 1. `heatel-vtex-compressed-mips.patch` — `src/texture/vtex.rs`

- **Change:** the extra-data record for `EXTRA_COMPRESSED_MIPS` now gives the mip reader the remainder of the DATA block instead of truncating the payload to the fixed 12-byte extra header `size`.
- **Why:** CS2 `vtex_c` compressed-mip extra records carry their variable mip-size table immediately after the fixed header. The original Dota-oriented range check rejected real CS2 material textures.
- **Trade-off:** the reader validates the compressed-mip stream itself; malformed data still returns a `heatel` format error.
- **Validation:** `cargo test -p demosight-assets` and the real CS2 texture/material export path exercise this decoder. The patch also adds the original upstream file's trailing newline.

### 2. `heatel-vbib-cs2-vertex-formats.patch` — `src/vbib.rs`

- **Change:** adds `R32_FLOAT` and `R8G8B8A8_UINT` vertex attribute decoding, treats DXGI format 37 in the CS2 vertex stream as normalized `R16G16_UINT` texcoords (`0..65535 -> 0..1`), and removes the duplicate `R16G16_UINT` constant/pattern and unused `R16G16B16A16_UNORM` constant that produced local compiler warnings after the workspace warning gate was enabled.
- **Why:** CS2 agent/map models use those formats for extra scalar attributes, packed colors and UVs. The cleanup is warning-only and does not change the decode results; the duplicate constant had the same numeric value (`37`) as `R16G16_SNORM`.
- **Trade-off:** DXGI 37 is interpreted using CS2's unsigned texcoord convention in this decoder; Dota-style signed-normal uses of the same numeric ID would need a separate format-selection path if a future caller supplies them.
- **Validation:** `cargo test -p demosight-assets`, `cargo clippy --workspace --all-targets -- -D warnings` (heatel is a dependency), and `export_agent_glb`/`MapSceneSummary` real-resource paths.

### 3. `heatel-material-orm-fallback.patch` — `src/material/convert.rs`

- **Change:** when a CS2 material's occlusion/roughness/metallic texture list does not match Dota 2's expected single-texture layout, use the first ORM texture as a data image instead of aborting the whole world export.
- **Why:** CS2 uses multiple packing conventions. Failing the entire material export loses geometry, UVs, base color and transparency even when a usable ORM texture exists.
- **Trade-off:** the PBR packing is an explicitly documented approximation; geometry and base-color materials remain usable, but roughness/metallic channels may not match CS2's exact shader.
- **Validation:** `cargo test -p demosight-assets` and real `de_dust2`/`de_anubis` map material loading.

### 4. `heatel-world-normal-fallback.patch` — `src/world/scene.rs`

- **Change:** if an aggregate CS2 mesh has a normal stream whose length differs from its position stream, fall back to the unlifted positions instead of returning an error and dropping the whole mesh.
- **Why:** CS2 aggregate meshes can carry mismatched normal streams; dropping the static mesh is worse than rendering positions with the normal-based overlay lift disabled.
- **Trade-off:** the overlay lift for that mesh is approximate/disabled; this is a visual approximation, not an exact normal reconstruction. The patch updates the upstream unit test to assert the fallback result rather than the old error.
- **Validation:** `cargo test -p demosight-assets` and real world export diagnostics (`MODEL_SKIPPED`/`WORLD_EXPORTED` remain explicit).

## Replay and integrity check

From a clean upstream checkout at `c8ade4f26f83cbe2d87d9745a95e21effc8baf54`:

```powershell
git apply --check patches\heatel-vtex-compressed-mips.patch
git apply patches\heatel-vtex-compressed-mips.patch
git apply --check patches\heatel-vbib-cs2-vertex-formats.patch
git apply patches\heatel-vbib-cs2-vertex-formats.patch
git apply --check patches\heatel-material-orm-fallback.patch
git apply patches\heatel-material-orm-fallback.patch
git apply --check patches\heatel-world-normal-fallback.patch
git apply patches\heatel-world-normal-fallback.patch
```

The four patches were checked in a temporary copy of the pinned upstream files: all `git apply --check`/`git apply` commands exited 0, and the resulting four files match the current `vendor/heatel` files byte-for-byte (after normalizing the CRLF line endings Git for Windows applies when it checks out the temporary copy). `git apply --reverse --check` on each patch from `vendor/heatel` also exited 0. The generated diff has no functional change to `Cargo.toml`, license files, or other vendored modules.
