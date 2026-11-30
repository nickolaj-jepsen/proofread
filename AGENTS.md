# Working in Proofread

Use the pinned development shell. [README.md](README.md) is the source for setup, launch, and full verification commands. For focused checks inside the shell, run `cargo test --locked -p <crate>`; add `--test <target>` to select a file from that crate's `tests/` directory. `proofread`'s integration tests are one target, `integration`, with one module per area in `crates/proofread/tests/integration/`: run an area with `cargo test --locked -p proofread --test integration <module>::` (one binary links far faster than one per file; add a new area as a module there, not as a new file in `tests/`).

| If you change… | Start verification here |
| --- | --- |
| Desktop bootstrap or packaging (`proofread-app`, `flake.nix`) | Launch the app; build the Nix package for wrapper/library changes. |
| Windows, navigation, or persisted UI state (`proofread`) | `proofread` integration modules such as `navigation`, `workspace_layout`, and `restore`. |
| The command palette, the pickers or the commands registry (`proofread` `view/commands.rs`, the picker in `view.rs`) | `proofread` modules `navigation` (palette, sidebar starters), `sample_review` (unavailable commands), `private_findings` (Ctrl+K from a text field), `checkout`, `github_pull_request`. |
| Reading a branch review: file list, change labels, narrow windows (`proofread`) | `proofread` module `reading_workspace`, then `branch_review` and `github_pull_request`. |
| The review header, the title bar's switcher, reviews in progress or "Continue review" (`proofread` `view/switcher`, `review_header`, `review_index`) | `proofread` modules `restore` (the switcher, the sidebar's list, a review that cannot be reopened) and `branch_review` (the header, the sidebar's collapse), then `github_pull_request`. |
| Reviewed marks, collapse, the Automatic rule, the coverage mode and its preferences document (`proofread` `coverage`, `scroll`, `detail`) | `proofread` module `coverage` (both scroll modes), then `reading_workspace` and `plugin_analyzer`. |
| Private findings, finding cards and review drafts (`proofread-review` draft model, `proofread` `drafts`, `findings`, `finding_card`) | `proofread-review` and `proofread` library tests, then `proofread` modules `private_findings` (modules `cards` and `findings_tab`), `plugin_actions` (card menu) and `submission` (where a card or the Findings tab says a finding stands). |
| The Findings tab and `f` (`proofread` `view/findings_tab.rs`, the tab arm in `view/column.rs`) | `proofread` module `private_findings` (module `findings_tab`), then `reading_workspace`, `restore` and `plugin_analyzer`. |
| Finishing a review: the Finish review panel, the verdict, the summary, the ticks, sending a GitHub review (`proofread` `view/finish.rs`, `lib.rs` keys) | `proofread` module `submission`, then `github_pull_request`, `handoff` and `plugin_composition`. |
| Forge threads, replies and the Threads tab (`proofread` `discussion`, `thread_card`, `detail/threads`, `view/discussion`) | `proofread` library tests, then `proofread` module `github_pull_request` (module `threads_in_place` and the reply tests), then `branch_review` and `plugin_composition` for a review with no threads or a provider that does not supply them. |
| Local repository reads or history (`proofread-git`) | `proofread-git` tests, then `proofread` module `local_git` for UI integration. |
| Review contracts, sample data, or text diffs | Test the owning crate (`proofread-review`, `proofread-sample`, or `proofread-text-diff`) and `proofread` module `sample_review`. |
| Extension hosting or plugin fixtures | `proofread-extensions` tests and the relevant `plugin_*` module of `proofread`'s integration target. |
| Plugin contracts, examples or their docs (`docs/plugins/`, `fixtures/`, `plugins/`) | `proofread-extensions` target `contract_docs` (fails when a page and the host disagree), then `proofread` module `plugin_composition`. Update the page in the same change. |
| Bundled plugins (`plugins/`) or forge providers, accounts and host-made requests | `proofread-extensions` tests, then `proofread` module `github_pull_request`. |

For GPUI work, follow the [coding guide](.agents/skills/gpui-kit/SKILL.md) and, for interface changes, the [design guide](.agents/skills/gpui-kit-design-guides/SKILL.md). Reuse the physical-input helpers in `crates/proofread/tests/integration/support/` for interaction tests. Keep shared instructions in version control; a fresh checkout should not need private agent notes.
