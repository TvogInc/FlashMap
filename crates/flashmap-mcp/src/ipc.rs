use anyhow::Result;
use interprocess::local_socket::{
    GenericNamespaced, ListenerOptions, ToNsName, traits::ListenerExt,
};
use serde::Serialize;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::thread;
use std::time::Instant;

pub const IPC_SOCKET_NAME: &str = "flashmap.sock";
pub const IPC_PIPE_NAME: &str = r"\\.\pipe\flashmap";

#[derive(Debug, Clone, Serialize)]
pub struct TelemetrySnapshot {
    pub server: String,
    pub active_agent_calls: u64,
    pub total_agent_calls: u64,
    pub average_call_ms: f64,
    pub last_call_ms: f64,
    pub tokens_saved: Option<u64>,
    pub tokens_saved_status: String,
    pub tokens_saved_measurements: u64,
    pub source_tokens_compared: u64,
    pub response_tokens_compared: u64,
    pub token_savings_scope: String,
    pub token_savings_error: Option<String>,
    pub index_refreshes: u64,
    pub watcher_status: String,
    pub last_refresh_error: Option<String>,
}

pub struct Telemetry {
    active_agent_calls: AtomicU64,
    total_agent_calls: AtomicU64,
    completed_agent_calls: AtomicU64,
    total_call_nanos: AtomicU64,
    last_call_nanos: AtomicU64,
    tokens_saved_measurements: AtomicU64,
    source_tokens_compared: AtomicU64,
    response_tokens_compared: AtomicU64,
    token_savings_error: Mutex<Option<String>>,
    index_refreshes: AtomicU64,
    watcher_status: RwLock<String>,
    last_refresh_error: Mutex<Option<String>>,
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            active_agent_calls: AtomicU64::default(),
            total_agent_calls: AtomicU64::default(),
            completed_agent_calls: AtomicU64::default(),
            total_call_nanos: AtomicU64::default(),
            last_call_nanos: AtomicU64::default(),
            tokens_saved_measurements: AtomicU64::default(),
            source_tokens_compared: AtomicU64::default(),
            response_tokens_compared: AtomicU64::default(),
            token_savings_error: Mutex::new(None),
            index_refreshes: AtomicU64::default(),
            watcher_status: RwLock::new("disabled".to_owned()),
            last_refresh_error: Mutex::new(None),
        }
    }
}

impl Telemetry {
    pub(crate) fn begin_call(self: &Arc<Self>) -> AgentCallGuard {
        self.active_agent_calls.fetch_add(1, Ordering::Relaxed);
        self.total_agent_calls.fetch_add(1, Ordering::Relaxed);
        AgentCallGuard {
            telemetry: Arc::clone(self),
            started: Instant::now(),
        }
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        let completed = self.completed_agent_calls.load(Ordering::Relaxed);
        let total_nanos = self.total_call_nanos.load(Ordering::Relaxed);
        let measurements = self.tokens_saved_measurements.load(Ordering::Relaxed);
        let source_tokens = self.source_tokens_compared.load(Ordering::Relaxed);
        let response_tokens = self.response_tokens_compared.load(Ordering::Relaxed);
        let token_savings_error = self
            .token_savings_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        TelemetrySnapshot {
            server: "FlashMap".to_owned(),
            active_agent_calls: self.active_agent_calls.load(Ordering::Relaxed),
            total_agent_calls: self.total_agent_calls.load(Ordering::Relaxed),
            average_call_ms: if completed == 0 {
                0.0
            } else {
                total_nanos as f64 / completed as f64 / 1_000_000.0
            },
            last_call_ms: self.last_call_nanos.load(Ordering::Relaxed) as f64 / 1_000_000.0,
            tokens_saved: (measurements > 0).then_some(source_tokens.saturating_sub(response_tokens)),
            tokens_saved_status: match (measurements > 0, token_savings_error.is_some()) {
                (false, false) => "not_measured",
                (false, true) => "measurement_failed",
                (true, false) => "measured",
                (true, true) => "measured_with_errors",
            }
            .to_owned(),
            tokens_saved_measurements: measurements,
            source_tokens_compared: source_tokens,
            response_tokens_compared: response_tokens,
            token_savings_scope: "inspect_compressed_files: exact cl100k_base tokens for selected raw files versus serialized inspection JSON".to_owned(),
            token_savings_error,
            index_refreshes: self.index_refreshes.load(Ordering::Relaxed),
            watcher_status: self
                .watcher_status
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
            last_refresh_error: self
                .last_refresh_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        }
    }

    pub(crate) fn set_watcher_status(&self, status: &str, error: Option<String>) {
        *self
            .watcher_status
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = status.to_owned();
        *self
            .last_refresh_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = error;
    }

    pub(crate) fn record_refresh(&self) {
        self.index_refreshes.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_token_comparison(&self, source_tokens: u64, response_tokens: u64) {
        self.tokens_saved_measurements
            .fetch_add(1, Ordering::Relaxed);
        self.source_tokens_compared
            .fetch_add(source_tokens, Ordering::Relaxed);
        self.response_tokens_compared
            .fetch_add(response_tokens, Ordering::Relaxed);
    }

    pub(crate) fn record_token_savings_error(&self, error: String) {
        *self
            .token_savings_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error);
    }
}

pub(crate) struct AgentCallGuard {
    telemetry: Arc<Telemetry>,
    started: Instant,
}

impl Drop for AgentCallGuard {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        self.telemetry
            .last_call_nanos
            .store(elapsed, Ordering::Relaxed);
        self.telemetry
            .total_call_nanos
            .fetch_add(elapsed, Ordering::Relaxed);
        self.telemetry
            .completed_agent_calls
            .fetch_add(1, Ordering::Relaxed);
        self.telemetry
            .active_agent_calls
            .fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn start_ipc(telemetry: Arc<Telemetry>) -> Result<()> {
    let name = if cfg!(windows) {
        IPC_PIPE_NAME.to_ns_name::<GenericNamespaced>()?
    } else {
        IPC_SOCKET_NAME.to_ns_name::<GenericNamespaced>()?
    };
    let listener = ListenerOptions::new()
        .name(name)
        .try_overwrite(true)
        .create_sync()?;
    thread::spawn(move || {
        for incoming in listener.incoming() {
            match incoming {
                Ok(mut connection) => {
                    let mut request = [0_u8; 1024];
                    if let Err(error) = connection.read(&mut request) {
                        eprintln!("FlashMap IPC read failed: {error}");
                        continue;
                    }
                    let encoded = match serde_json::to_vec(&telemetry.snapshot()) {
                        Ok(encoded) => encoded,
                        Err(error) => {
                            eprintln!("FlashMap IPC telemetry serialization failed: {error}");
                            continue;
                        }
                    };
                    if let Err(error) = connection.write_all(&encoded) {
                        eprintln!("FlashMap IPC write failed: {error}");
                    }
                }
                Err(error) => eprintln!("FlashMap IPC connection failed: {error}"),
            }
        }
    });
    Ok(())
}
