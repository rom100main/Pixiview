# Pixiview licensing

This document is the authoritative explanation of how Pixiview and its
components are licensed. It is a plain-language scope map, not the license text
itself. The authoritative license texts are the files named below.

## What is licensed how

| Scope | License |
|---|---|
| Original Pixiview source code | MIT |
| Original Pixiview artwork (application icons) | MIT |
| Drafting* Mono (lowercase `p` glyph in application icon) | OFL-1.1 |
| Pixiview Cargo package metadata | `license = "MIT"` |
| GPUI Kit and its `gpui-pre-*` dependencies | Apache-2.0 |
| Lucide icons (via `gpui-kit-assets`) | ISC, plus MIT for the Feather-derived subset |
| Turso embedded SQLite engine | MIT |
| **Distributed Pixiview executable** | **MIT, with third-party notices** |

## Original Pixiview source is MIT

Pixiview's original source code and original artwork are licensed under the
MIT License. The full text is in [LICENSE](LICENSE). Downstream users may
exercise the MIT grant over original Pixiview code and assets.

## Distributed binaries are conveyed under MIT

Pixiview's release binaries are conveyed under the MIT License. The bundled
third-party components retain their own licenses; their complete notices and
license texts are included in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Third-party components

Third-party components retain their own licenses. The complete, generated
inventory — with license expressions, copyright notices, and full license texts
for Rust dependencies and bundled assets — is in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). The canonical non-Cargo asset
inventory is [assets/licenses.toml](assets/licenses.toml).

## No warranty

Each component is distributed without warranty under the terms of its own
license; see the individual license texts, in particular the disclaimer in
[LICENSE](LICENSE) and the licenses reproduced in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
