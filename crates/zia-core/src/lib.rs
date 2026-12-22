//! Core thread-local runtime embedding `lumen` (and later `compio`).
//!
//! This crate isolates `lumen::embed` behind Zia's own types so upstream engine
//! churn stays contained to a single boundary.

use lumen::bytecode::Tier;
use lumen::Engine;

/// Creates a fresh `lumen` engine configured with Zia's safe default tier (bytecode).
pub fn new_default_engine() -> Engine {
    let mut engine = Engine::new();
    engine.set_tier(Tier::Bytecode);
    engine
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen::Completion;

    #[test]
    fn default_engine_links_and_evaluates_js() {
        let mut engine = new_default_engine();
        let completion = engine.eval("1 + 2", true).expect("script should parse");
        match completion {
            Completion::Value(v) => assert_eq!(v, "3"),
            Completion::Throw { name, message } => {
                panic!("unexpected JS throw: {name}: {message}");
            }
        }
    }
}
