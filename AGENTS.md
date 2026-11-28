# Working in Proofread

Use the pinned development shell. [README.md](README.md) is the source for setup, launch, and full verification commands. For focused checks inside the shell, run `cargo test --locked -p <crate>`; add `--test <target>` to select a file from that crate's `tests/` directory.

| If you change… | Start verification here |
| --- | --- |
| Desktop bootstrap or packaging (`proofread-app`, `flake.nix`) | Launch the app; build the Nix package for wrapper/library changes. |
| Windows, navigation, or persisted UI state (`proofread`) | `proofread` integration targets such as `navigation`, `workspace_layout`, and `restore`. |
| Reading a branch review: file list, change labels, narrow windows (`proofread`) | `proofread` target `reading_workspace`, then `branch_review` and `github_pull_request`. |
| Private findings and review drafts (`proofread-review` draft model, `proofread` `drafts`, `findings`) | `proofread-review` and `proofread` library tests, then `proofread` target `private_findings`. |
| Local repository reads or history (`proofread-git`) | `proofread-git` tests, then `proofread` target `local_git` for UI integration. |
| Review contracts, sample data, or text diffs | Test the owning crate (`proofread-review`, `proofread-sample`, or `proofread-text-diff`) and `proofread` target `sample_review`. |
| Extension hosting or plugin fixtures | `proofread-extensions` tests and the relevant `plugin_*` integration target in `crates/proofread/tests/`. |
| Plugin contracts, examples or their docs (`docs/plugins/`, `fixtures/`, `plugins/`) | `proofread-extensions` target `contract_docs` (fails when a page and the host disagree), then `proofread` target `plugin_composition`. Update the page in the same change. |
| Bundled plugins (`plugins/`) or forge providers, accounts and host-made requests | `proofread-extensions` tests, then `proofread` target `github_pull_request`. |

For GPUI work, follow the [coding guide](.agents/skills/gpui-kit/SKILL.md) and, for interface changes, the [design guide](.agents/skills/gpui-kit-design-guides/SKILL.md). Reuse the physical-input helpers in `crates/proofread/tests/support/` for interaction tests. Keep shared instructions in version control; a fresh checkout should not need private agent notes.
