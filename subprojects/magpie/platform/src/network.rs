/* src/network.rs
 *
 * Copyright 2025 Mission Center Developers
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::profile::{self, Domain, Phase, QueueTicket, Span};
use parking_lot::Mutex;
use rayon::ThreadPool;

pub type ConnectionKind = types::network::ConnectionKind;
pub type ConnectionState = types::network::ConnectionState;
pub type WirelessConnection = types::network::WirelessConnection;
pub type Connection = types::network::Connection;

pub type ConnectionList = types::network::connections_response::ConnectionList;
pub type ConnectionResponseKind = types::network::connections_response::Response;
pub type ConnectionsRequest = types::network::ConnectionsRequest;
pub type ConnectionsResponse = types::network::ConnectionsResponse;
pub type ConnectionsResponseError = types::network::ConnectionsResponseError;

/// Fast kernel sampling has no dependency on a desktop metadata provider.
/// It is called by the IPC reader, not the optional provider's worker.
pub trait NetworkSampler: Default + Send {
    fn sample(&mut self, metadata: &HashMap<String, Connection>) -> HashMap<String, Connection>;
}

pub trait NetworkCache {
    type Sampler: NetworkSampler;

    fn new() -> Self
    where
        Self: Sized;
    fn refresh(&mut self);
    fn cached_entries(&self) -> &HashMap<String, Connection>;
}

const METADATA_TTL: Duration = Duration::from_secs(5);

struct MetadataSnapshot {
    observed_at: Instant,
    connections: HashMap<String, Connection>,
}

pub struct NetworkHandler<NC>
where
    NC: NetworkCache,
{
    network: Mutex<NC>,
    sampler: Mutex<NC::Sampler>,
    metadata: Mutex<Option<MetadataSnapshot>>,
    refreshing: AtomicBool,
}

impl<NC> Default for NetworkHandler<NC>
where
    NC: NetworkCache + Send,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<NC> NetworkHandler<NC>
where
    NC: NetworkCache + Send,
{
    pub fn new() -> Self {
        let _profile = Span::new(Phase::Init(Domain::Network));
        Self {
            network: Mutex::new(NC::new()),
            sampler: Mutex::new(NC::Sampler::default()),
            metadata: Mutex::new(None),
            refreshing: AtomicBool::new(false),
        }
    }

    pub fn refresh(&self) {
        let refresh = Span::new(Phase::Refresh(Domain::Network));
        let mut network = self.network.lock();
        let observed_at = Instant::now();
        network.refresh();
        drop(refresh);
        let mut publish = Span::new(Phase::Publish(Domain::Network));
        publish.items(network.cached_entries().len());
        *self.metadata.lock() = Some(MetadataSnapshot {
            observed_at,
            connections: network.cached_entries().clone(),
        });
    }

    pub fn snapshot(&self) -> HashMap<String, Connection> {
        // Clone metadata under its own short lock. Never acquire the provider
        // mutex here: a stalled D-Bus request must not freeze kernel counters.
        let metadata = self
            .metadata
            .lock()
            .as_ref()
            .filter(|snapshot| snapshot.observed_at.elapsed() <= METADATA_TTL)
            .map(|snapshot| snapshot.connections.clone())
            .unwrap_or_default();
        self.sampler.lock().sample(&metadata)
    }

    pub fn refresh_async(&'static self, thread_pool: &ThreadPool) {
        if self.refreshing.fetch_or(true, Ordering::AcqRel) {
            profile::coalesced(Phase::Refresh(Domain::Network));
            return;
        }

        let queued = QueueTicket::new(Domain::Network);
        thread_pool.spawn(move || {
            queued.arrived();
            let start = std::time::Instant::now();

            self.refresh();
            self.refreshing.store(false, Ordering::Release);

            log::debug!(
                "PERF: Refreshed network connections in {:?}",
                start.elapsed()
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc, Barrier};

    #[derive(Default)]
    struct KernelSampler(u64);

    impl NetworkSampler for KernelSampler {
        fn sample(
            &mut self,
            metadata: &HashMap<String, Connection>,
        ) -> HashMap<String, Connection> {
            self.0 += 1;
            let mut connection = metadata.get("eth1").cloned().unwrap_or_default();
            connection.id = "eth1".into();
            connection.tx_total_bytes = self.0;
            HashMap::from([("eth1".into(), connection)])
        }
    }

    struct Provider {
        entries: HashMap<String, Connection>,
        entered: Arc<Barrier>,
        release: Arc<Barrier>,
    }

    impl NetworkCache for Provider {
        type Sampler = KernelSampler;
        fn new() -> Self {
            Self {
                entries: HashMap::from([(
                    "eth1".into(),
                    Connection {
                        id: "eth1".into(),
                        device_name: Some("provider metadata".into()),
                        ..Default::default()
                    },
                )]),
                entered: Arc::new(Barrier::new(2)),
                release: Arc::new(Barrier::new(2)),
            }
        }
        fn refresh(&mut self) {
            self.entered.wait();
            self.release.wait();
        }
        fn cached_entries(&self) -> &HashMap<String, Connection> {
            &self.entries
        }
    }

    #[test]
    fn fresh_kernel_snapshots_continue_while_provider_is_blocked() {
        let handler = Arc::new(NetworkHandler::<Provider>::new());
        let (entered, release) = {
            let p = handler.network.lock();
            (p.entered.clone(), p.release.clone())
        };
        let worker = {
            let handler = handler.clone();
            std::thread::spawn(move || handler.refresh())
        };
        entered.wait();
        let (tx, rx) = mpsc::channel();
        let sampler = {
            let handler = handler.clone();
            std::thread::spawn(move || {
                let one = handler.snapshot()["eth1"].clone();
                let two = handler.snapshot()["eth1"].clone();
                tx.send((one, two)).unwrap();
            })
        };
        let snapshots = rx.recv_timeout(Duration::from_secs(1));
        // Release before asserting, even on regression, so the test cannot deadlock.
        release.wait();
        worker.join().unwrap();
        sampler.join().unwrap();
        let (one, two) = snapshots.expect("kernel sampling blocked by optional provider");
        assert_eq!((one.tx_total_bytes, two.tx_total_bytes), (1, 2));
        assert!(one.device_name.is_none());
        let after = handler.snapshot();
        assert_eq!(after["eth1"].tx_total_bytes, 3);
        assert_eq!(
            after["eth1"].device_name.as_deref(),
            Some("provider metadata")
        );
        {
            let mut metadata = handler.metadata.lock();
            metadata.as_mut().unwrap().observed_at =
                Instant::now() - METADATA_TTL - Duration::from_secs(1);
        }
        let expired = handler.snapshot();
        assert_eq!(expired["eth1"].tx_total_bytes, 4);
        assert!(expired["eth1"].device_name.is_none());
    }
}
