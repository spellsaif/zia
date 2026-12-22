//! Core thread-local runtime embedding `lumen` (and later `compio`).
//!
//! This crate isolates `lumen::embed` behind Zia's own types so upstream engine
//! churn stays contained to a single boundary.

use std::fmt;

pub use lumen::bytecode::Tier;
pub use lumen::embed::{Ctx, NativeFn, OpState, Value};
pub use lumen::{Completion, Engine, ParseError};

/// Configuration for a single-thread [`Runtime`] instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeConfig {
    /// Execution tier used by `lumen`. Defaults to [`Tier::Bytecode`] for low RAM
    /// and a smaller attack surface.
    pub tier: Tier,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            tier: Tier::Bytecode,
        }
    }
}

/// Sink for `console.*` output so production writes to stdio and tests capture lines.
pub trait ConsoleSink: 'static {
    fn write_stdout(&mut self, line: &str);
    fn write_stderr(&mut self, line: &str);
}

/// Default [`ConsoleSink`] writing directly to process stdout and stderr.
#[derive(Debug, Default)]
pub struct StdioSink;

impl ConsoleSink for StdioSink {
    fn write_stdout(&mut self, line: &str) {
        println!("{line}");
    }

    fn write_stderr(&mut self, line: &str) {
        eprintln!("{line}");
    }
}

/// Stored inside `OpState` so native `console.*` functions can emit output without globals.
pub struct ConsoleState {
    sink: Box<dyn ConsoleSink>,
}

impl ConsoleState {
    pub fn new(sink: Box<dyn ConsoleSink>) -> Self {
        Self { sink }
    }

    pub fn write_stdout(&mut self, line: &str) {
        self.sink.write_stdout(line);
    }

    pub fn write_stderr(&mut self, line: &str) {
        self.sink.write_stderr(line);
    }
}

/// Structured error returned by [`Runtime::eval_script`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeError {
    /// JavaScript failed to parse.
    Parse { line: u32, message: String },
    /// Script threw an uncaught exception.
    Thrown { message: String },
    /// One or more promises were rejected without a handler.
    UnhandledRejection { messages: Vec<String> },
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse { line, message } => write!(f, "SyntaxError (line {line}): {message}"),
            Self::Thrown { message } => write!(f, "{message}"),
            Self::UnhandledRejection { messages } => {
                for (i, msg) in messages.iter().enumerate() {
                    if i > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "UnhandledPromiseRejection: {msg}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for RuntimeError {}

/// Single-threaded JavaScript runtime owning one `lumen::Engine` isolate.
pub struct Runtime {
    engine: Engine,
    tier: Tier,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    /// Creates a runtime with safe default configuration ([`Tier::Bytecode`], [`StdioSink`]).
    pub fn new() -> Self {
        Self::with_config(RuntimeConfig::default())
    }

    /// Creates a runtime with the supplied [`RuntimeConfig`].
    pub fn with_config(config: RuntimeConfig) -> Self {
        let mut engine = Engine::new();
        engine.set_tier(config.tier);
        engine
            .ctx()
            .op_state()
            .put(ConsoleState::new(Box::new(StdioSink)));
        Self {
            engine,
            tier: config.tier,
        }
    }

    /// Returns the execution tier configured for this runtime.
    pub fn tier(&self) -> Tier {
        self.tier
    }

    /// Replaces the sink used by `console.*` output.
    pub fn set_console_sink(&mut self, sink: Box<dyn ConsoleSink>) {
        self.engine.ctx().op_state().put(ConsoleState::new(sink));
    }

    /// Defines `globalThis.<name>` as a native function.
    pub fn define_global(&mut self, name: &str, len: usize, f: NativeFn) {
        self.engine.define_global(name, len, f);
    }

    /// Defines `globalThis.<name>` as a namespace object containing native methods.
    pub fn define_namespace(&mut self, name: &str, ops: &[(&str, usize, NativeFn)]) {
        self.engine.define_namespace(name, ops);
    }

    /// Evaluates a JavaScript source string, drains microtasks, and checks unhandled rejections.
    pub fn eval_script(&mut self, source: &str) -> Result<String, RuntimeError> {
        let value = match self.engine.eval_value(source) {
            Err(parse_err) => {
                return Err(RuntimeError::Parse {
                    line: parse_err.line,
                    message: parse_err.message,
                });
            }
            Ok(Err(thrown)) => {
                let message = format_value_lossy(self.engine.ctx(), &thrown);
                return Err(RuntimeError::Thrown { message });
            }
            Ok(Ok(value)) => value,
        };

        self.engine.run_microtasks();

        let rejections = self.engine.take_unhandled_rejections();
        if !rejections.is_empty() {
            let ctx = self.engine.ctx();
            let messages = rejections
                .iter()
                .map(|reason| format_value_lossy(ctx, reason))
                .collect();
            return Err(RuntimeError::UnhandledRejection { messages });
        }

        Ok(format_value_lossy(self.engine.ctx(), &value))
    }
}

/// Best-effort string rendering of a JS value for return values and error reporting.
fn format_value_lossy(ctx: &mut Ctx, value: &Value) -> String {
    match ctx.coerce_string(value) {
        Ok(s) => s.to_string(),
        Err(_) => "<unprintable value>".to_string(),
    }
}

/// Creates a fresh `lumen` engine configured with Zia's safe default tier (bytecode).
pub fn new_default_engine() -> Engine {
    let mut engine = Engine::new();
    engine.set_tier(Tier::Bytecode);
    engine
}

#[cfg(test)]
mod tests {
    use super::*;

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
