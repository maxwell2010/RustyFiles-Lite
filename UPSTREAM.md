# Upstream

RustyFiles Lite builds on [gelenmedya/rustyfiles v1.3.4](https://github.com/gelenmedya/rustyfiles/tree/2b7940947639e814be8354182bf47145d4df56d2/crates/rf-core/src) by Özer Güzel (MIT).

The following modules in `rf-core/src` come from `crates/rf-core/src` at that revision, with their original tests and license.

| Module | Use |
| --- | --- |
| entry, namefilter | Entries, attributes, pattern and extension filters |
| sort, sortkeys | Natural file ordering, column sorting and directory grouping |
| format | Size, local dates and Windows timestamps |
| panecompare | Compare the entries displayed in two panes |
| rename, tr | Validate Windows names and support core messages |

The manifests, core module list, user interface and Windows operations in `src/` belong to this edition. The full upstream application, installer, release scripts and executable files are absent. This is an independent derivative. Upstream maintainers do not provide support for this build.
