# Contributing

We welcome contributions! Here's how you can get involved:

## Getting Started

1. Fork the repository
2. Create a feature branch (`git checkout -b feat/amazing-feature`)
3. Commit your changes (`git commit -m 'feat: add some amazing feature'`)
4. Push to the branch (`git push origin feat/amazing-feature`)
5. Open a Pull Request

## Project Guidelines

- Your branch name should follow [Conventional Branch](https://conventionalbranch.org/) format
- Follow the strict Clippy lints configured in `Cargo.toml` and `clippy.toml`
- Follow the existing code style
- Write clear, descriptive commit messages following [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) style

## Testing

Before submitting a pull request, please ensure that:

1. The project builds without errors (`cargo build`)
2. Formatting passes (`cargo fmt --check`)
3. Clippy passes with no warnings (`cargo clippy --all-targets -- -D warnings`)
4. All Rust unit tests pass (`cargo test`)
5. License compliance passes (`scripts/licenses/check.sh`)
6. The code follows the project guidelines
7. New functionality includes appropriate tests

## Third-Party Notices

When adding a Rust dependency, update `Cargo.toml` (using `cargo add`) and `Cargo.lock`.
When adding a bundled asset, add it to `assets/licenses.toml` and include its license file.
Do not edit `THIRD-PARTY-NOTICES.md` by hand, regenerate it with:

```bash
scripts/licenses/generate.sh
```

Both license scripts use the `cargo-about` and `cargo-deny` versions pinned in `scripts/tool-versions.env`, and install them into `target/tools` the first time when the pinned version is not already on `PATH`.
Before submitting a pull request, verify the result with:

```bash
scripts/licenses/check.sh
```

## Development Setup

### Prerequisites

- Rust
- Git
- On Linux: run `scripts/install-linux-build-dependencies.sh`

### Installation

1. Clone the repository:
    ```bash
    git clone https://github.com/rom100main/Pixiview.git
    cd Pixiview
    ```

2. Build the project:
    ```bash
    cargo build
    ```

3. Run the project:
    ```bash
    cargo run
    ```

### Development Workflow

1. Make changes to the source code in `src/`.
2. Run formatting and checks:
    ```bash
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    scripts/licenses/check.sh
    ```

## Our stance on AI

We allow PRs made with AI, but you are responsible for your code. This implies that you have reread all your code and that it reaches a good quality. You should always understand what you have done. If you clearly did not read the code or it is fully vibe coded, we allow ourselves to close the PR without reason.

## License

By contributing to this project, you agree that your contributions will be licensed under the MIT License.
