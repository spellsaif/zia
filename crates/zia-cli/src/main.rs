//! Zia CLI binary entrypoint (`zia`).
//!
//! Enforces `#![forbid(unsafe_code)]` per the Zia PRD memory-safety requirement.

#![forbid(unsafe_code)]

fn main() {
    println!("zia {}", env!("CARGO_PKG_VERSION"));
}
