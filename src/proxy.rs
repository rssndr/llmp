use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::mpsc;

use serde::{Deserialize, Serialize};

use crate::record::Record;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyConfig {
    pub listen: SocketAddr,
    pub upstream: SocketAddr,
    pub body_mode: BodyMode,
    pub max_body_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyMode {
    #[default]
    Full,
    Digest,
}

pub trait Sink: Send + Sync + 'static {
    fn record(&self, record: Record);
}

impl<F: Fn(Record) + Send + Sync + 'static> Sink for F {
    fn record(&self, record: Record) {
        self(record)
    }
}

impl Sink for mpsc::Sender<Record> {
    fn record(&self, record: Record) {
        let _ = self.send(record);
    }
}

#[derive(Debug)]
pub struct JsonlSink {
    sender: tokio::sync::mpsc::Sender<Record>,
}

impl JsonlSink {
    pub fn create(path: &Path) -> io::Result<JsonlSink> {
        todo!("W1: open {}", path.display())
    }
}

impl Sink for JsonlSink {
    fn record(&self, record: Record) {
        todo!("W1: queue record {} on {:?}", record.id, self.sender)
    }
}

pub async fn serve(
    config: ProxyConfig,
    sink: impl Sink,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let _ = (sink, shutdown);
    todo!("W1: serve {} -> {}", config.listen, config.upstream)
}

pub fn serve_blocking(config: ProxyConfig, sink: impl Sink) -> io::Result<()> {
    let _ = sink;
    todo!("W1: serve {} -> {}", config.listen, config.upstream)
}
