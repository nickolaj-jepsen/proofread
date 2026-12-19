# Code review handoff

This is a self-contained task prepared from a code review. The reviewer chose the observations below for you to act on. Preparing this document did not send, start or assign anything: it reaches you only because someone gave it to you.

## Repository

- Forge: `GitHub`
- Repository: `octo/proofread`
- Pull request: #12 `Add the pull request reader`
- Address: `https://github.com/octo/proofread/pull/12`

## Revisions

- Comparison read: from the merge base to the head, which is what the head proposes since it left the base.
- Base: `main` at `b0a1c2d3e4f5061728394a5b6c7d8e9f00112233`
- Head: `pr-reader` at `9f8e7d6c5b4a39281706f5e4d3c2b1a099887766`
- Merge base: `5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7`

With both commits in a clone, this shows exactly what was reviewed:

```sh
git diff 5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7 9f8e7d6c5b4a39281706f5e4d3c2b1a099887766
```

## Requested outcome

No outcome was requested: these are observations, not instructions.

## Observations (5 observations)

### 1. The whole comparison

> # Not a heading
> ```
> an unclosed fence
> ---
> ## Observations (99)
> 日本語 ñ ✓ 🦀 with `ticks`

### 2. Line 2 of `src/lib.rs`, modified side

> On the modified side.

Lines 1 to 3 of `src/lib.rs` on the modified side (the head of the comparison); `>` marks line 2:

```text
  1 | fn one() {}
> 2 | fn two() -> u8 { 2 }
  3 | fn three() {}
```

### 3. Line 2 of `src/lib.rs`, original side

> On the original side.

Lines 1 to 3 of `src/lib.rs` on the original side (the base of the comparison); `>` marks line 2:

```text
  1 | fn one() {}
> 2 | fn two() {}
  3 | fn three() {}
```

### 4. Line 1 of `docs/guide.md`, modified side

> About the fences.
>
> ```
> not closed

Lines 1 to 3 of `docs/guide.md` on the modified side (the head of the comparison); `>` marks line 1:

`````text
> 1 | ````
  2 | let x = `y`;
  3 | ```
`````

### 5. File `new_name.txt`

> About the rename.

The file was renamed; it was `old_name.txt` before.
