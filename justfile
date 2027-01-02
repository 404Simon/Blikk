default:
    @just --list

dev:
    scripts/dev

profile program *arguments:
    cargo build --workspace --profile profiling
    samply record target/profiling/{{ program }} {{ arguments }}

[parallel]
check: format lint test dependencies

format:
    cargo fmt --all -- --check

lint:
    cargo clippy --target-dir target/lint --workspace --all-targets --locked -- -D warnings

test:
    cargo nextest run --workspace --locked

test-windows-drive:
    scripts/test-windows-drive

test-phone:
    scripts/test-phone

dependencies:
    cargo deny --log-level error check
    cargo shear

commits range="origin/main..HEAD":
    scripts/check-commits {{ range }}

migrations base="origin/main":
    scripts/check-migrations {{ base }}
