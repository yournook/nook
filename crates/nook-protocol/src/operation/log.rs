//! The lines of the file with the operations of one run of an agent, each in JSON.

use std::collections::HashMap;
use std::io::{self, BufRead as _, BufReader, Read};
use std::time::SystemTime;

use nook_agent::{Answer, Operation, OperationEnd};
use serde::{Deserialize, Serialize};

use crate::event::unix_millis;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Line {
    Operation(LoggedOperation),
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
    /// This is `None` if the line is not whole, which a full disk can leave.
    #[must_use]
    pub fn read(line: &[u8]) -> Option<Self> {
        serde_json::from_slice(line).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggedOperation {
    pub run: u32,
    /// In the run, counted from 1.
    pub number: usize,
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// The agent chooses it.
    pub call: Option<String>,
    /// What Nook [keeps](Operation::to_keep) of it.
    pub operation: Operation,
    #[serde(flatten)]
    pub answer: Answer,
    /// How it ended, if the agent said so. It is in a line of its own.
    #[serde(skip)]
    pub end: Option<OperationEnd>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct LoggedOperations {
    /// In the order in which the agent asked.
    pub operations: Vec<LoggedOperation>,
    pub is_cut: bool,
}

/// A line that is not whole is left out.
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
