//! unitdeck: a terminal deck for the systemd services of your Linux servers.
//!
//! Design stage: what it will do and how is in docs/. The code starts with
//! 0.1, the read-only view of one host (docs/roadmap.md).

fn main() {
    println!(
        "unitdeck {}: design stage, no features yet. See docs/ for the plan.",
        env!("CARGO_PKG_VERSION")
    );
}
