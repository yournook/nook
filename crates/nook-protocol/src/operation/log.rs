//! The lines of the file with the operations of one run of an agent.
//!
//! Each line is JSON.

use std::collections::HashMap;
use std::io::{self, BufRead as _, BufReader, Read};
use std::time::SystemTime;

use nook_agent::{Answer, Operation, OperationEnd};
use serde::{Deserialize, Serialize};

use crate::event::unix_millis;

/// A line of the file.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Line {
    Operation(LoggedOperation),
    /// How the operation with this `call` ended.
    Ended {
        run: u32,
        #[serde(rename = "at_ms", with = "unix_millis")]
        at: SystemTime,
        call: String,
        end: OperationEnd,
    },
    /// There were more operations than fit. Nothing follows.
    Cut {
        message: String,
    },
}

impl Line {
    /// Reads a line, or `None` if it is not whole, which a full disk can leave.
    #[must_use]
    pub fn read(line: &[u8]) -> Option<Self> {
        serde_json::from_slice(line).ok()
    }
}

/// An operation that the agent asked about, and what became of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggedOperation {
    /// The run of the task, counted from 1.
    pub run: u32,
    /// Its place among the operations of the run, counted from 1.
    pub number: usize,
    /// When the agent asked.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// The ID that the agent gives the operation.
    pub call: Option<String>,
    /// What Nook [keeps](Operation::to_keep) of it.
    pub operation: Operation,
    #[serde(flatten)]
    pub answer: Answer,
    /// How it ended, if the agent said so. It is in a line of its own.
    #[serde(skip)]
    pub end: Option<OperationEnd>,
}

/// What a file has in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LoggedOperations {
    /// In the order in which the agent asked.
    pub operations: Vec<LoggedOperation>,
    /// Whether there were more than fit.
    pub is_cut: bool,
}

/// Reads the operations in `file`. A line that is not whole is left out.
///
/// # Errors
///
/// Fails if `file` cannot be read.
pub fn read(file: impl Read) -> io::Result<LoggedOperations> {
    let mut logged = LoggedOperations::default();
    let mut calls = HashMap::new();
    for line in BufReader::new(file).split(b'\n') {
        match Line::read(&line?) {
            Some(Line::Operation(operation)) => {
                if let Some(call) = &operation.call {
                    calls.insert(call.clone(), logged.operations.len());
                }
                logged.operations.push(operation);
            }
            Some(Line::Ended { call, end, .. }) => {
                if let Some(&index) = calls.get(&call) {
                    logged.operations[index].end = Some(end);
                }
            }
            Some(Line::Cut { .. }) => logged.is_cut = true,
            None => {}
        }
    }
    Ok(logged)
}
