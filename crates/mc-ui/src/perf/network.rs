/* crates/mc-ui/src/perf/network.rs
 *
 * Copyright 2026 Mission Center Developers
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

use super::{GraphPanel, PageView, StatLegend, over};
use egui::Ui;
use mc_core::config::Config;
use mc_core::format::{DataType, to_human_readable_nice};
use mc_core::i18n::n_;
use mc_core::i18n::{i18n, i18n_f, strip_mnemonic};
use mc_core::sidebar::{DeviceType, is_virtual_connection};
use mc_graph::{DatasetGroup, FillingSettings, Graph, RoundingSettings, ScalingSettings};
use mc_magpie::magpie_types::network::{ConnectionKind, ConnectionState};
use mc_magpie::{Connection, Readings};

use super::{DevicePage, SummaryGraph, UpdateEnv};
use crate::cx::{Command, Cx};
const COLOR: egui::Color32 = crate::win10::palette::NETWORK.line;

pub fn page_name(if_id: &str) -> String {
    format!("net-{if_id}")
}

// Station rates have 0.1 Mbps resolution even above 1 Gbps.
fn phy_rate(kbps: Option<u32>) -> String {
    kbps.filter(|&rate| rate > 0)
        .map(|rate| i18n_f("{} Mbps", &[&format!("{:.1}", f64::from(rate) / 1000.)]))
        .unwrap_or_else(|| i18n("N/A"))
}

fn state_label(state: ConnectionState) -> String {
    // translators: see NMDeviceState https://www.networkmanager.dev/docs/api/latest/nm-dbus-types.html#NMDeviceState
    i18n(match state {
        ConnectionState::Unknown => n_("Unknown"),
        ConnectionState::Failed => n_("Failed"),
        ConnectionState::Disconnected => n_("Disconnected"),
        ConnectionState::Disconnecting => n_("Disconnecting"),
        ConnectionState::Connected => n_("Connected"),
        ConnectionState::Connecting => n_("Connecting"),
        ConnectionState::ConfiguringIp => n_("Configuring"),
        ConnectionState::NeedsAuth => n_("Waiting for auth"),
        ConnectionState::Unavailable => n_("Unavailable"),
        ConnectionState::Loading => n_("Loading"),
    })
}

#[derive(Default)]
struct Labels {
    speed_send: String,
    speed_recv: String,
    total_recv: String,
    total_sent: String,
    status: String,
    ssid: String,
    signal: Option<u32>,
    channel: String,
    phy_rx: String,
    phy_tx: String,
    max_bitrate: Option<String>,
    frequency: String,
    hw_address: String,
    ipv4: String,
    ipv6: String,
    max_y: String,
}

pub struct NetworkPage {
    name: String,
    if_id: String,
    kind: ConnectionKind,
    summary: SummaryGraph,
    graph: Graph,
    device_name: String,
    labels: Labels,
    max_duration: String,
}

fn traffic_graph(color: egui::Color32) -> Graph {
    let mut g = Graph::new();
    g.set_base_color(color);
    let mut tx = DatasetGroup::new();
    tx.dataset_settings.fill = FillingSettings::None;
    tx.dataset_settings.dashed = true;
    tx.dataset_settings.scaling_settings = ScalingSettings::ScaleUp;
    tx.dataset_settings.rounding_settings = RoundingSettings::Pow2;
    let mut rx = DatasetGroup::new();
    rx.dataset_settings.scaling_settings = ScalingSettings::ScaleUp;
    rx.dataset_settings.rounding_settings = RoundingSettings::Pow2;
    g.add_dataset(tx);
    g.add_dataset(rx);
    g.connect_datasets(0, 1);
    g.connect_datasets(1, 0);
    g
}

impl NetworkPage {
    pub fn new(connection: &Connection, config: &Config) -> Self {
        let kind = connection.kind();
        let mut summary =
            SummaryGraph::new(COLOR, format!("{} ({})", kind.as_str_name(), connection.id));
        summary.graph = traffic_graph(COLOR);
        summary.graph.set_grid_visible(false);
        summary.graph.set_data_points(60);

        let mut page = Self {
            name: page_name(&connection.id),
            if_id: connection.id.clone(),
            kind,
            summary,
            graph: traffic_graph(COLOR),
            device_name: connection
                .device_name
                .clone()
                .unwrap_or_else(|| i18n("Unknown")),
            labels: Labels::default(),
            max_duration: super::max_duration(config),
        };
        page.set_graph_scaling();
        page
    }

    /// Auto-scaled in bits per second with decimal steps (Mbps).
    fn set_graph_scaling(&mut self) {
        for graph in [&mut self.graph, &mut self.summary.graph] {
            graph.set_all_datasets_scaling(ScalingSettings::ScaleUp);
            graph.set_all_datasets_rounding(RoundingSettings::Pow2Base10);
            graph.set_all_datasets_watermarking_multiplier(8.);
            graph.reset_auto_scaling();
        }
    }

    fn is_wireless(&self) -> bool {
        self.kind == ConnectionKind::Wireless
    }
}

impl DevicePage for NetworkPage {
    fn name(&self) -> &str {
        &self.name
    }

    fn device_type(&self) -> DeviceType {
        DeviceType::Network {
            virtual_adapter: is_virtual_connection(self.kind),
        }
    }

    fn summary(&self) -> &SummaryGraph {
        &self.summary
    }

    fn summary_mut(&mut self) -> &mut SummaryGraph {
        &mut self.summary
    }

    fn update(&mut self, readings: &Readings, env: &UpdateEnv) -> bool {
        let Some(c) = readings
            .network_connections
            .values()
            .find(|c| c.id == self.if_id)
        else {
            return false;
        };
        self.max_duration = env.max_duration.clone();
        self.device_name = c
            .device_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.if_id)
            .to_owned();
        self.summary.info1.clone_from(&self.device_name);
        if self.kind != c.kind() {
            self.kind = c.kind();
            self.summary.heading = format!("{} ({})", self.kind.as_str_name(), self.if_id);
        }
        let h = |v: f32, t: DataType| to_human_readable_nice(v, &t);

        if !env.presentation_only {
            self.graph
                .add_data_point(vec![vec![c.tx_rate_bytes_ps], vec![c.rx_rate_bytes_ps]]);
        }
        let unknown = i18n("Unknown");
        let na = i18n("N/A");
        let wireless = c
            .wireless_connection
            .as_ref()
            .filter(|_| c.state() == ConnectionState::Connected);
        let l = &mut self.labels;
        l.ssid = wireless
            .and_then(|w| w.ssid.clone())
            .unwrap_or_else(|| unknown.clone());
        l.signal = wireless
            .and_then(|w| w.signal_strength_percent)
            .map(|p| p.min(100));
        l.channel = wireless
            .and_then(|w| w.channel)
            .map(|channel| channel.to_string())
            .unwrap_or_else(|| na.clone());
        l.phy_rx = phy_rate(wireless.and_then(|w| w.rx_bitrate_kbps));
        l.phy_tx = phy_rate(wireless.and_then(|w| w.tx_bitrate_kbps));
        l.frequency = wireless
            .and_then(|w| w.frequency_mhz)
            .map(|f| h(f as f32 * 1_000_000., DataType::Hertz))
            .unwrap_or_else(|| unknown.clone());
        // Some APs advertise a legacy maximum below the actual negotiated
        // PHY rate. Do not present that as a ceiling for this connection.
        l.max_bitrate = if self.kind == ConnectionKind::Wireless {
            wireless
                .and_then(|w| {
                    let observed = w.rx_bitrate_kbps.max(w.tx_bitrate_kbps).unwrap_or(0);
                    w.bitrate_kbps.filter(|&v| v > 0 && v >= observed)
                })
                .map(|v| h(v as f32 * 125., DataType::NetworkBytesPerSecond))
        } else {
            c.max_speed_bytes_ps
                .map(|m| h(m as f32, DataType::NetworkBytesPerSecond))
        };
        l.max_y = h(
            self.graph.dataset_max_scale(0),
            DataType::NetworkBytesPerSecond,
        );
        l.speed_send = h(c.tx_rate_bytes_ps, DataType::NetworkBytesPerSecond);
        l.speed_recv = h(c.rx_rate_bytes_ps, DataType::NetworkBytesPerSecond);
        l.total_sent = h(c.tx_total_bytes as f32, DataType::NetworkBytes);
        l.total_recv = h(c.rx_total_bytes as f32, DataType::NetworkBytes);
        l.hw_address = c.hw_address.clone();
        l.ipv4 = c.ipv4_address.clone().unwrap_or_else(|| na.clone());
        l.ipv6 = c.ipv6_address.clone().unwrap_or(na);
        l.status = state_label(c.state());

        if !env.presentation_only {
            self.summary
                .graph
                .add_data_point(vec![vec![c.tx_rate_bytes_ps], vec![c.rx_rate_bytes_ps]]);
        }
        self.summary.opacity = if c.state() == ConnectionState::Unavailable {
            0.6
        } else {
            1.
        };
        if c.state() != ConnectionState::Connected {
            self.summary.info2 = i18n_f("{}", &[c.state().as_str_name()]);
        } else {
            self.summary.info2 = i18n_f("S: {} · R: {}", &[&l.speed_send, &l.speed_recv]);
        }
        true
    }

    fn set_grid_offset(&mut self, offset: u32) -> bool {
        self.graph.set_grid_offset(offset)
    }

    fn win10_view(&mut self, _config: &Config) -> PageView<'_> {
        let l = &self.labels;
        let stats = vec![
            vec![
                (i18n("Send"), l.speed_send.clone()),
                (i18n("Receive"), l.speed_recv.clone()),
            ],
            vec![
                (i18n("Total Sent"), l.total_sent.clone()),
                (i18n("Total Received"), l.total_recv.clone()),
            ],
        ];
        let mut info = Vec::new();
        if self.is_wireless() {
            // Keep the link visible in the first column on narrow windows.
            info.push((i18n("SSID:"), l.ssid.clone()));
            info.push((i18n("Channel:"), l.channel.clone()));
            info.push((i18n("PHY RX:"), l.phy_rx.clone()));
            info.push((i18n("PHY TX:"), l.phy_tx.clone()));
            info.push((
                i18n("Signal strength:"),
                l.signal
                    .map(|p| format!("{p}%"))
                    .unwrap_or_else(|| i18n("N/A")),
            ));
            info.push((i18n("Frequency:"), l.frequency.clone()));
        }
        info.push((i18n("Interface name:"), self.if_id.clone()));
        info.push((i18n("Connection type:"), self.kind.as_str_name().to_owned()));
        info.push((i18n("Connection status:"), l.status.clone()));
        if let Some(max) = &l.max_bitrate {
            info.push((i18n("Maximum Bitrate:"), max.clone()));
        }
        info.push((i18n("Hardware address:"), l.hw_address.clone()));
        info.push((i18n("IPv4 address:"), l.ipv4.clone()));
        info.push((i18n("IPv6 address:"), l.ipv6.clone()));
        let max_y = l.max_y.clone();
        PageView {
            model_tooltip: None,
            title: self.kind.as_str_name().to_owned(),
            model: self.device_name.clone(),
            panels: vec![GraphPanel::single(
                over(n_("Throughput over "), &self.max_duration),
                max_y,
                &mut self.graph,
            )],
            stats,
            stat_legends: vec![((0, 0), StatLegend::Dashed), ((0, 1), StatLegend::Solid)],
            info,
            composition: None,
            swap_compression: None,
        }
    }

    fn win10_menu(&mut self, ui: &mut Ui, cx: &mut Cx) {
        if crate::win10::menu::item(ui, &strip_mnemonic(&i18n("Network Se_ttings")), "", true) {
            cx.send(Command::OpenNetworkSettings(self.is_wireless()));
        }
    }

    fn data_summary(&self) -> String {
        let l = &self.labels;
        let wireless = if self.is_wireless() {
            format!(
                "\n\n    SSID:             {}\n    Channel:          {}\n    PHY RX:           {}\n    PHY TX:           {}\n    Signal strength:  {}\n    Max bitrate:      {}\n    Frequency:        {}",
                l.ssid,
                l.channel,
                l.phy_rx,
                l.phy_tx,
                l.signal
                    .map(|s| format!("{s}%"))
                    .unwrap_or_else(|| i18n("Unknown")),
                l.max_bitrate.clone().unwrap_or_else(|| i18n("Unknown")),
                l.frequency,
            )
        } else {
            String::new()
        };
        format!(
            r#"{}

    {}

    Interface name:   {}
    Connection type:  {}{}
    Hardware address: {}
    IPv4 address:     {}
    IPv6 address:     {}

    Send:            {}
    Receive:         {}"#,
            self.kind.as_str_name(),
            self.device_name,
            self.if_id,
            self.kind.as_str_name(),
            wireless,
            l.hw_address,
            l.ipv4,
            l.ipv6,
            l.speed_send,
            l.speed_recv,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wireless_link_is_independent_of_traffic_and_clears_on_disconnect() {
        let config = Config::default();
        let env = UpdateEnv::new(&config);
        let mut readings = mc_magpie::synthetic_readings(0, 1);
        let c = readings.network_connections.get_mut("wlan0").unwrap();
        c.rx_rate_bytes_ps = 0.;
        c.tx_rate_bytes_ps = 0.;
        let w = c.wireless_connection.as_mut().unwrap();
        w.rx_bitrate_kbps = Some(2_402_000);
        w.tx_bitrate_kbps = Some(1_921_500);
        let mut page = NetworkPage::new(c, &config);
        page.update(&readings, &env);
        assert!(page.labels.max_bitrate.is_none());
        let info = page.win10_view(&config).info;
        for (key, value) in [
            ("Channel:", "36"),
            ("PHY RX:", "2402.0 Mbps"),
            ("PHY TX:", "1921.5 Mbps"),
        ] {
            assert!(info.contains(&(key.into(), value.into())));
            assert!(page.data_summary().contains(value));
        }

        let c = readings.network_connections.get_mut("wlan0").unwrap();
        c.wireless_connection.as_mut().unwrap().tx_bitrate_kbps = None;
        page.update(&readings, &env);
        assert_eq!(page.labels.phy_rx, "2402.0 Mbps");
        assert_eq!(page.labels.phy_tx, "N/A");

        readings.network_connections.get_mut("wlan0").unwrap().state =
            ConnectionState::Disconnected as i32;
        page.update(&readings, &env);
        assert_eq!(page.labels.channel, "N/A");
        assert_eq!(page.labels.phy_rx, "N/A");
    }
}
