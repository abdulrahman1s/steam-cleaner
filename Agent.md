# Agent Notes

This project is a Rust CLI for cleaning Steam game folders by comparing installed files with a trusted manifest allow-list.

## Commands

- `cargo fmt --check`
- `cargo clippy --locked --all-targets -- -D warnings`
- `cargo test --locked`
- `cargo run -- --dry-run`

## Safety Rules

- Never delete files unless the cleaner has a non-empty allow-list from usable manifests.
- Do not follow symlinks while scanning game directories.
- Keep destructive behavior behind either an interactive confirmation prompt or `--yes`.
- Treat Steam `appmanifest_*.acf` files as metadata only. They do not contain complete file lists.
- If local depot manifests have encrypted filenames, refuse to clean and ask for decrypted manifests or plaintext path lists.

## Implementation Notes

- Steam discovery starts from common Steam roots, then expands through `steamapps/libraryfolders.vdf`.
- Game metadata comes from `steamapps/appmanifest_*.acf`.
- File allow-lists come from local depot manifests or explicit plaintext manifest files.
- Paths are normalized to forward-slash relative paths before comparison.
