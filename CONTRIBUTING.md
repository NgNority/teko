# Contributing

Changes are welcome. Open a pull request, or fork the project and take it your
own way.

## Pull requests

- Every pull request is reviewed by [@NgNority](https://github.com/NgNority)
  before it is merged.
- For anything large, open an issue first, so that no work is wasted.
- Keep a pull request to one change, and say what it does and how you tried it.
- Your work is shared under the [MIT License](LICENSE), as the rest is.

Before you push, run what CI runs:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Building is described in [docs/technical.md](docs/technical.md).

## Your own details

A check fails a pull request that holds a personal email address or the path of
somebody's home folder, in a file, a commit or the description. Commit with the
no-reply address that GitHub gives you: tick "Keep my email addresses private"
in your [email settings](https://github.com/settings/emails), and set that
address with `git config user.email`. To run the check yourself:

```sh
python3 .github/scripts/check-personal.py
```
