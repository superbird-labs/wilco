//! What a Workshop job shows as it runs, sent to the page as `Piece::Shop`.
use serde::{Deserialize, Serialize};

/// `who` is `"model"` or `"you"`.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Saved {
        at: u64,
    },
    Opened {
        path: String,
        text: String,
        from: u32,
    },
    Wrote {
        path: String,
        text: String,
    },
    Edited {
        path: String,
        line: u32,
        old: String,
        new: String,
    },
    Deleted {
        path: String,
        files: usize,
    },
    CmdStart {
        who: String,
        command: String,
        cwd: String,
        net: bool,
        /// Seconds before a model command is stopped (Extend moves it); none for the person's.
        #[serde(skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
    },
    Out {
        who: String,
        text: String,
    },
    CmdEnd {
        who: String,
        exit: Option<i32>,
        ms: u64,
        why: Option<String>,
    },
    Waiting {
        command: String,
    },
    Files {
        changed: Vec<Changed>,
    },
    Ended {
        summary: Summary,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Changed {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
    pub job: bool,
    pub you: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Summary {
    pub files: Vec<Changed>,
    /// Files changed past `files`' end.
    pub more_files: usize,
    /// HEAD or a branch is not where the job found it.
    pub moved: bool,
    pub added: u32,
    pub removed: u32,
    /// (command, exit code, ms)
    pub commands: Vec<(String, Option<i32>, u64)>,
    pub tests: Option<String>,
    pub ms: u64,
    pub steps: usize,
}

/// How much a Workshop job asks before it acts: the person's switch.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Everything,
    #[default]
    Risky,
    Free,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Everything => "Ask for everything",
            Mode::Risky => "Ask for risky",
            Mode::Free => "Free in the sandbox",
        }
    }
    pub fn line(self) -> &'static str {
        match self {
            Mode::Everything => "Asks before every edit and every command.",
            Mode::Risky => "Edits and tests run on their own. Asks before deleting many files, installing, rewriting history, or touching .env and git hooks.",
            Mode::Free => "Runs everything in the sandbox on its own. Asks only for the internet.",
        }
    }
}

/// How a Workshop job ended.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum End {
    Kept,
    Undone,
    Committed { hash: String, message: String },
}
