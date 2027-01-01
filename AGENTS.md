## Documentation language

Write all project documentation in English.

## Pull requests

All changes to `main` must go through a pull request, including changes by repository administrators. Work on a separate branch, push it, and open a pull request targeting `main`. Never push directly to `main`.

Leave pull requests open for a human to merge manually. Agents must never merge pull requests or enable auto-merge.

## Blank lines in Rust

Leave exactly one blank line between a closing brace (`}`) and the next independent block at the same indentation level. This applies to `impl` blocks, functions, structs, `if` statements, `match` expressions, and similar constructs. If the next block has attributes or documentation comments, place the blank line before them. Keep connected constructs such as `} else {` together.

## Formatting after edits

After editing any Rust source file (`*.rs`) or `Cargo.toml`, run both commands below in order from the repository root before finishing the task.

```sh
cargo +nightly fmt
tombi format
```

## Minimum Rust version checks

After editing code (including Rust and WGSL) or `Cargo.toml`, run both checks from the repository root after any required formatting. Read `package.rust-version` from the current `Cargo.toml` each time. Append `.0` if the version omits the patch number.

```sh
msrv=$(python3 -c 'import tomllib; v = tomllib.load(open("Cargo.toml", "rb"))["package"]["rust-version"]; print(v + ".0" if v.count(".") == 1 else v)')
cargo "+$msrv" check --locked --all-targets
cargo "+$msrv" test --locked
```

If the requested toolchain is unavailable or a check fails, report which step failed. Do not substitute the default toolchain.
