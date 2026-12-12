pub mod minimal;

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::simulation::profiles::ProfileSpec;

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct BuildingConfig {
    pub name: String,
    /// Physical location of the building (informational only; not used at runtime).
    #[serde(default)]
    pub location: Option<String>,
    /// IANA timezone identifier (informational only; SeasonalityEngine uses system-local time).
    #[serde(default)]
    pub timezone: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct TimeValue {
    pub time: String,
    pub value: f64,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct WeeklySchedule {
    pub weekday_occupancy: Vec<TimeValue>,
    pub weekend_occupancy: Vec<TimeValue>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct SeasonalityConfig {
    pub weekly_schedule: WeeklySchedule,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct IdPolicy {
    pub device_id_base: u32,
    pub per_template_block: u32,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct TemplatePointSpec {
    pub label: String,
    pub object_type: String,
    #[serde(default)]
    pub units: Option<String>,
    pub profile: ProfileSpec,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct AssetTemplate {
    /// Human-readable description of this template (informational only; not propagated to BACnet properties).
    #[serde(default)]
    pub description: String,
    pub points: Vec<TemplatePointSpec>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct AssetInstanceSpec {
    pub template: String,
    pub name_prefix: String,
    /// Zone label for this instance block (informational only; not propagated to DeviceSpec).
    #[serde(default)]
    pub zone: Option<String>,
    pub count: u32,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct SimulatorConfig {
    pub building: BuildingConfig,
    pub seasonality: SeasonalityConfig,
    pub id_policy: IdPolicy,
    pub templates: HashMap<String, AssetTemplate>,
    pub instances: Vec<AssetInstanceSpec>,
}

#[derive(Debug, Clone)]
pub struct PointSpec {
    pub label: String,
    pub object_type: String,
    pub units: Option<String>,
    pub instance: u32,
    pub profile: ProfileSpec,
}

#[derive(Debug, Clone)]
pub struct DeviceSpec {
    pub device_id: u32,
    pub name: String,
    pub points: Vec<PointSpec>,
}

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Yaml(serde_yaml_bw::Error),
    UnknownTemplate(String),
    CountExceedsBlock {
        template: String,
        count: u32,
        block: u32,
    },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "io error: {}", e),
            ConfigError::Yaml(e) => write!(f, "yaml error: {}", e),
            ConfigError::UnknownTemplate(t) => write!(f, "unknown template: {}", t),
            ConfigError::CountExceedsBlock {
                template,
                count,
                block,
            } => write!(
                f,
                "instance count {} for template '{}' exceeds per_template_block {}",
                count, template, block
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Bundled sample configuration (same content as the repo `config.yaml`).
pub const DEFAULT_CONFIG: &str = include_str!("../config.yaml");

impl SimulatorConfig {
    /// Write the bundled sample config to `path` when it does not already exist.
    pub fn ensure_config_file(path: &Path) -> Result<bool, ConfigError> {
        if path.exists() {
            return Ok(false);
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(ConfigError::Io)?;
            }
        }
        std::fs::write(path, DEFAULT_CONFIG).map_err(ConfigError::Io)?;
        Ok(true)
    }

    pub fn load_from_file(path: &str) -> Result<Self, ConfigError> {
        let f = std::fs::File::open(path).map_err(ConfigError::Io)?;
        let config: SimulatorConfig = serde_yaml_bw::from_reader(f).map_err(ConfigError::Yaml)?;
        Ok(config)
    }

    pub fn load_default_embedded() -> Result<Self, ConfigError> {
        serde_yaml_bw::from_str(DEFAULT_CONFIG).map_err(ConfigError::Yaml)
    }

    pub fn write_config(path: &Path, config: &SimulatorConfig) -> Result<(), ConfigError> {
        let yaml = serde_yaml_bw::to_string(config).map_err(ConfigError::Yaml)?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(ConfigError::Io)?;
            }
        }
        std::fs::write(path, yaml).map_err(ConfigError::Io)
    }

    pub fn write_default_config(path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(ConfigError::Io)?;
            }
        }
        std::fs::write(path, DEFAULT_CONFIG).map_err(ConfigError::Io)
    }

    pub fn expand(&self) -> Result<Vec<DeviceSpec>, ConfigError> {
        let mut devices = Vec::new();
        let block = self.id_policy.per_template_block.max(1);

        // Counter shared across devices keeps object ids globally unique
        let mut instance_counters: HashMap<String, u32> = HashMap::new();

        for (block_idx, inst) in self.instances.iter().enumerate() {
            let template = self
                .templates
                .get(&inst.template)
                .ok_or_else(|| ConfigError::UnknownTemplate(inst.template.clone()))?;

            if inst.count > block {
                return Err(ConfigError::CountExceedsBlock {
                    template: inst.template.clone(),
                    count: inst.count,
                    block,
                });
            }

            let block_start = self.id_policy.device_id_base + (block_idx as u32 + 1) * block;

            for n in 0..inst.count {
                let device_id = block_start + n;
                let name = format!("{}-{:03}", inst.name_prefix, n + 1);

                let mut points = Vec::with_capacity(template.points.len());
                for tp in &template.points {
                    let counter = instance_counters.entry(tp.object_type.clone()).or_insert(0);
                    *counter += 1;
                    points.push(PointSpec {
                        label: tp.label.clone(),
                        object_type: tp.object_type.clone(),
                        units: tp.units.clone(),
                        instance: *counter,
                        profile: tp.profile.clone(),
                    });
                }

                devices.push(DeviceSpec {
                    device_id,
                    name,
                    points,
                });
            }
        }

        Ok(devices)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn tp(label: &str, object_type: &str, profile: ProfileSpec) -> TemplatePointSpec {
        TemplatePointSpec {
            label: label.into(),
            object_type: object_type.into(),
            units: None,
            profile,
        }
    }

    fn sample_config() -> SimulatorConfig {
        let templates = HashMap::from([(
            "tpl_a".to_string(),
            AssetTemplate {
                description: "test".into(),
                points: vec![
                    tp("p1", "analog_input", ProfileSpec::Constant { value: 1.0 }),
                    tp("p2", "analog_input", ProfileSpec::Constant { value: 2.0 }),
                    tp("p3", "binary_input", ProfileSpec::ConstantBool { value: true }),
                ],
            },
        )]);
        SimulatorConfig {
            building: BuildingConfig { name: "T".into(), location: None, timezone: None },
            seasonality: SeasonalityConfig {
                weekly_schedule: WeeklySchedule { weekday_occupancy: vec![], weekend_occupancy: vec![] },
            },
            id_policy: IdPolicy { device_id_base: 10000, per_template_block: 100 },
            templates,
            instances: vec![AssetInstanceSpec { template: "tpl_a".into(), name_prefix: "A".into(), zone: None, count: 3 }],
        }
    }

    #[test]
    fn expansion_assigns_unique_device_and_global_object_ids() {
        let devs = sample_config().expand().unwrap();
        let ids: Vec<u32> = devs.iter().map(|d| d.device_id).collect();
        let names: Vec<&str> = devs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(ids, vec![10100, 10101, 10102]);
        assert_eq!(names, vec!["A-001", "A-002", "A-003"]);

        // Object instance counters increment globally across devices per object_type
        let instances_of = |dev: &DeviceSpec, ty: &str| -> Vec<u32> {
            dev.points.iter().filter(|p| p.object_type == ty).map(|p| p.instance).collect()
        };
        assert_eq!(instances_of(&devs[0], "analog_input"), vec![1, 2]);
        assert_eq!(instances_of(&devs[1], "analog_input"), vec![3, 4]);
        assert_eq!(instances_of(&devs[1], "binary_input"), vec![2]);
    }

    #[test]
    fn expansion_and_loading_report_structured_errors() {
        let mut over = sample_config();
        over.instances[0].count = 101;
        let err = over.expand().unwrap_err();
        assert!(matches!(err, ConfigError::CountExceedsBlock { count: 101, block: 100, .. }));
        assert!(err.to_string().contains("exceeds per_template_block"));

        let mut unknown = sample_config();
        unknown.instances[0].template = "nope".into();
        let err = unknown.expand().unwrap_err();
        assert!(matches!(err, ConfigError::UnknownTemplate(_)));
        assert!(err.to_string().contains("unknown template: nope"));

        let io_err = SimulatorConfig::load_from_file("/nonexistent/bacnet-sim-missing.yaml").unwrap_err();
        assert!(matches!(io_err, ConfigError::Io(_)));
        assert!(io_err.to_string().contains("io error:"));

        let yaml_err = serde_yaml_bw::from_str::<SimulatorConfig>("not: [valid")
            .map_err(ConfigError::Yaml)
            .unwrap_err();
        assert!(yaml_err.to_string().contains("yaml error:"));
    }

    #[test]
    fn config_file_helpers_create_overwrite_and_round_trip() {
        let dir = std::env::temp_dir().join(format!("bacnet-cfg-io-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let nested = dir.join("sub").join("config.yaml");

        assert!(SimulatorConfig::ensure_config_file(&nested).unwrap());
        assert!(!SimulatorConfig::ensure_config_file(&nested).unwrap());
        let loaded = SimulatorConfig::load_from_file(nested.to_str().unwrap()).unwrap();
        assert!(!loaded.instances.is_empty());

        let custom = sample_config();
        let custom_path = dir.join("custom").join("config.yaml");
        SimulatorConfig::write_config(&custom_path, &custom).unwrap();
        let round_tripped = SimulatorConfig::load_from_file(custom_path.to_str().unwrap()).unwrap();
        assert_eq!(round_tripped.building.name, "T");

        let default_path = dir.join("default").join("config.yaml");
        SimulatorConfig::write_default_config(&default_path).unwrap();
        assert!(default_path.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_config_expands_to_target_size_and_unique_ids() {
        let cfg = SimulatorConfig::load_from_file("config.yaml").expect("load real config");
        let devs = cfg.expand().expect("expand real config");
        let total_points: usize = devs.iter().map(|d| d.points.len()).sum();
        assert!((200..=320).contains(&devs.len()), "device count: {}", devs.len());
        assert!((1400..=1600).contains(&total_points), "point count: {total_points}");

        let mut device_ids = HashSet::new();
        let mut global_tuples = HashSet::new();
        for d in &devs {
            assert!(device_ids.insert(d.device_id), "duplicate device_id {}", d.device_id);
            for p in &d.points {
                assert!(
                    global_tuples.insert((p.object_type.clone(), p.instance)),
                    "duplicate ({}, {}) on device {}",
                    p.object_type,
                    p.instance,
                    d.device_id
                );
            }
        }
    }
}
