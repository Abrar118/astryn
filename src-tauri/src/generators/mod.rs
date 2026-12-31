//! Report generators (daily scrum / weekly review): deterministic fact
//! assembly from the SQLite cache plus an optional LLM pass that turns the
//! facts into prose via the local llama.cpp server.

pub mod facts;
pub mod llm;
pub mod sections;
