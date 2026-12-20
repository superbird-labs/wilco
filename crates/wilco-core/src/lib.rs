//! Wilco core: everything below the UI.
pub mod anthropic;
pub mod apps;
pub mod ask;
#[cfg(unix)]
pub mod browse;
pub mod calls;
pub mod card;
pub mod catalog;
pub mod classify;
#[cfg(target_os = "linux")]
pub mod computer;
pub mod config;
pub mod docs;
pub mod draw;
pub mod ears;
pub mod echo;
pub mod edits;
pub mod engines;
pub mod fit;
pub mod folders;
pub mod gateway;
pub mod gguf;
pub mod glyphs;
pub mod guard;
pub mod hub;
pub mod link;
pub mod listen;
pub mod live;
pub mod machine;
#[cfg(unix)]
mod marks;
pub mod models;
pub mod modelscope;
// the fence Browse and the workshop connect through
#[cfg(unix)]
pub mod net;
pub mod nudge;
pub mod passages;
pub mod plan;
pub mod platform;
#[cfg(target_os = "linux")]
pub mod pointer;
pub mod prune;
pub mod realtime;
pub mod repair;
pub mod roles;
#[cfg(unix)]
pub mod room;
pub mod router;
pub mod scanner;
#[cfg(target_os = "linux")]
pub mod screen;
pub mod sheets;
pub mod sound;
pub mod speak;
pub mod spill;
pub mod status;
pub mod talk;
pub mod toolcheck;
pub mod voices;
pub mod work;
// the workshop runs on Linux; its records are read everywhere (see workshop/mod.rs)
pub mod workshop;
