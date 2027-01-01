default:
    @just --list

[parallel]
check: format lint test dependencies

format:
    cargo fmt --all -- --check

lint:
    cargo clippy --target-dir target/lint --workspace --all-targets --locked -- -D warnings

test:
    cargo nextest run --workspace --locked

dependencies:
    cargo deny --log-level error check
    cargo shear

commits range="origin/main..HEAD":
    scripts/check-commits {{ range }}

migrations base="origin/main":
    scripts/check-migrations {{ base }}
