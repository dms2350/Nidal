# Contributing to Nidal

Thanks for your interest! Nidal is young and every bit of help counts: testing it on your hardware, reporting a bug, improving the docs or sending code. Issues and pull requests are welcome in **English or Spanish**.

## Ways to help

- **Try it and tell us.** Install the ISO on a spare machine or in a VM with nested virtualization, and open an issue with what worked and what did not. Reports from real hardware are especially valuable: so far it is tested on QEMU and Hyper-V.
- **Pick an issue.** Look for [`good first issue`](https://github.com/dms2350/Nidal/labels/good%20first%20issue) (small and self-contained) or [`help wanted`](https://github.com/dms2350/Nidal/labels/help%20wanted). Comment on it first so nobody else works on the same thing.
- **Translate.** The web UI is in Spanish; the [English translation](https://github.com/dms2350/Nidal/issues/4) is open.
- **Ask and discuss** in [Discussions](https://github.com/dms2350/Nidal/discussions): ideas, questions and "how do I…" belong there rather than in issues.

## Setting up

You need Linux x86_64 with KVM (WSL2 with Ubuntu 24.04 works), stable Rust and Node.js 24 for the web UI. See [Build from source](README.md#build-from-source) and [Development](README.md#development) in the README.

Before opening a pull request, run:

```bash
cargo fmt --all --check
SQLX_OFFLINE=true cargo clippy --workspace --all-targets -- -D warnings
SQLX_OFFLINE=true cargo test --workspace
(cd web && npm run check && npm test && npm run build)
```

- Changed a SQL query? Run `cargo sqlx prepare --workspace -- --all-targets` and commit `.sqlx/`.
- Changed the API? Regenerate `web/src/lib/api/openapi.json` (`cargo run -p nidal-server -- --print-openapi`) and run `npm run gen:api` in `web/`; CI fails if the types drift.
- Tests that need root or KVM are `#[ignore]`d; CI runs them, plus end-to-end tests with real VMs.

## Pull requests

- Keep them small and focused: one change per pull request is easier to review and to merge.
- Add or update a test for any new behaviour.
- Describe what changed and how you checked it.
- By contributing you agree that your work is licensed under the [AGPL-3.0](LICENSE), like the rest of the project.

## Security

Please do not report security problems in public issues. Use GitHub's [private vulnerability reporting](https://github.com/dms2350/Nidal/security/advisories/new) instead.
