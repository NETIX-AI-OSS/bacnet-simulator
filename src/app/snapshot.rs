use std::sync::Arc;
use std::time::Instant;

use jiff::{tz::TimeZone, Timestamp};
use tokio::sync::Mutex;

use crate::app::metrics::AppMetrics;
use crate::app::AppMeta;
use crate::simulation::Simulation;

#[derive(Debug, Clone)]
pub struct DeviceRow {
    pub device_id: u32,
    pub name: String,
    pub point_count: usize,
}

#[derive(Debug, Clone)]
pub struct PointRow {
    pub label: String,
    pub object_type: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct AppSnapshot {
    pub building_name: String,
    pub config_path: String,
    pub port: u16,
    pub uptime_secs: u64,
    pub device_count: usize,
    pub point_count: usize,
    pub occupancy_pct: f64,
    pub outside_temp_c: f64,
    pub listening: bool,
    pub who_is: u64,
    pub read_property: u64,
    pub read_property_multiple: u64,
    pub last_client: Option<String>,
    pub devices: Vec<DeviceRow>,
    pub log_lines: Vec<String>,
}

pub fn device_points(sim: &Simulation, device_id: u32) -> Vec<PointRow> {
    let Some(device) = sim.devices.iter().find(|d| d.device_id == device_id) else {
        return Vec::new();
    };
    device
        .points
        .iter()
        .map(|p| PointRow {
            label: p.label.clone(),
            object_type: format!("{:?}", p.object_type),
            value: format_point_value(&p.value),
        })
        .collect()
}

fn format_point_value(value: &crate::simulation::profiles::PointValue) -> String {
    use crate::simulation::profiles::PointValue;
    match value {
        PointValue::Real(v) => format!("{v:.2}"),
        PointValue::Boolean(b) => b.to_string(),
        PointValue::Unsigned(u) => u.to_string(),
    }
}

pub async fn build_snapshot(
    meta: &AppMeta,
    simulation: &Arc<Mutex<Simulation>>,
    metrics: &Arc<AppMetrics>,
    log_lines: Vec<String>,
) -> AppSnapshot {
    let sim = simulation.lock().await;
    let now = Timestamp::now().to_zoned_datetime(TimeZone::system());
    let occupancy = sim.engine.get_occupancy(now.clone());
    let outside_temp = sim.engine.get_outside_temp(now);
    let device_count = sim.devices.len();
    let point_count = sim.total_points();
    let devices: Vec<DeviceRow> = sim
        .devices
        .iter()
        .map(|d| DeviceRow {
            device_id: d.device_id,
            name: d.name.clone(),
            point_count: d.points.len(),
        })
        .collect();
    drop(sim);

    let last_client = metrics.last_client().map(|(addr, _)| addr.to_string());

    AppSnapshot {
        building_name: meta.building_name.clone(),
        config_path: meta.config_path.display().to_string(),
        port: meta.port,
        uptime_secs: meta.started_at.elapsed().as_secs(),
        device_count,
        point_count,
        occupancy_pct: occupancy * 100.0,
        outside_temp_c: outside_temp,
        listening: metrics.is_listening(),
        who_is: metrics.who_is_count(),
        read_property: metrics.read_property_count(),
        read_property_multiple: metrics.read_property_multiple_count(),
        last_client,
        devices,
        log_lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::path::PathBuf;

    use crate::config::minimal::{MinimalConfigOptions, PresetSize};
    use crate::config::SimulatorConfig;
    use crate::simulation::profiles::PointValue;

    #[tokio::test]
    async fn snapshot_and_device_points_reflect_simulation_and_metrics() {
        let cfg = SimulatorConfig::from_minimal(&MinimalConfigOptions {
            building_name: "Demo Tower".into(),
            size: PresetSize::Small,
            include_plant: true,
            include_ahus: false,
            include_vavs: false,
            include_meters: false,
            ..Default::default()
        })
        .unwrap();
        let sim = Simulation::new(&cfg).unwrap();
        let first_id = sim.devices[0].device_id;
        let expected_devices = sim.devices.len();
        let expected_points = sim.total_points();

        let rows = device_points(&sim, first_id);
        assert_eq!(rows.len(), sim.devices[0].points.len());
        assert!(device_points(&sim, 999_999).is_empty());

        assert_eq!(format_point_value(&PointValue::Real(21.5)), "21.50");
        assert_eq!(format_point_value(&PointValue::Boolean(true)), "true");
        assert_eq!(format_point_value(&PointValue::Unsigned(3)), "3");

        let sim_arc = Arc::new(Mutex::new(sim));
        let meta = AppMeta {
            building_name: "Demo Tower".into(),
            config_path: PathBuf::from("config.yaml"),
            port: 47808,
            started_at: Instant::now(),
        };
        let metrics = Arc::new(AppMetrics::new());
        metrics.set_listening(true);
        metrics.record_who_is(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 47808));

        let snap = build_snapshot(&meta, &sim_arc, &metrics, vec!["started".into()]).await;
        assert_eq!(snap.building_name, "Demo Tower");
        assert_eq!(snap.device_count, expected_devices);
        assert_eq!(snap.point_count, expected_points);
        assert!(snap.listening);
        assert_eq!(snap.who_is, 1);
        assert_eq!(snap.last_client.as_deref(), Some("127.0.0.1:47808"));
        assert_eq!(snap.log_lines, vec!["started"]);
    }
}
