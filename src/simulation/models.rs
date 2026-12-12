use std::collections::HashMap;

use bacnet_rs::object::ObjectType;
use bacnet_rs::property::PropertyValue;

use crate::config::{DeviceSpec, PointSpec};
use crate::simulation::profiles::{PointValue, ProfileState, TickCtx};

#[derive(Debug, Clone)]
pub struct SimulatedPoint {
    pub label: String,
    pub object_type: ObjectType,
    pub instance: u32,
    pub units: u32,
    pub value: PointValue,
    pub profile: ProfileState,
}

impl SimulatedPoint {
    pub fn from_spec(spec: &PointSpec) -> Option<Self> {
        let object_type = object_type_from_str(&spec.object_type)?;
        let profile = ProfileState::from_spec(&spec.profile);
        let value = profile.initial_value();
        Some(SimulatedPoint {
            label: spec.label.clone(),
            object_type,
            instance: spec.instance,
            units: units_from_str(spec.units.as_deref()),
            value,
            profile,
        })
    }

    pub fn present_value_property(&self) -> PropertyValue {
        match self.value {
            PointValue::Real(v) => PropertyValue::Real(v),
            PointValue::Boolean(b) => PropertyValue::Boolean(b),
            PointValue::Unsigned(u) => PropertyValue::Unsigned(u as u64),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimulatedDevice {
    pub device_id: u32,
    pub name: String,
    pub points: Vec<SimulatedPoint>,
}

impl SimulatedDevice {
    pub fn from_spec(spec: &DeviceSpec) -> Self {
        let points = spec
            .points
            .iter()
            .filter_map(SimulatedPoint::from_spec)
            .collect();
        SimulatedDevice {
            device_id: spec.device_id,
            name: spec.name.clone(),
            points,
        }
    }

    pub fn tick(&mut self, dt: f32, now_secs: f64, occupancy: f32, outside_temp: f32) {
        let mut siblings: HashMap<String, f32> = HashMap::with_capacity(self.points.len());
        // Pre-seed so unticked DerivedConstant/Integrator refs get a start
        for p in &self.points {
            if let Some(v) = p.value.as_f32() {
                siblings.insert(p.label.clone(), v);
            }
        }
        for p in &mut self.points {
            let ctx = TickCtx {
                dt,
                now_secs,
                occupancy,
                outside_temp,
                siblings: &siblings,
            };
            let new_value = p.profile.tick(&ctx);
            p.value = new_value;
            if let Some(v) = new_value.as_f32() {
                siblings.insert(p.label.clone(), v);
            }
        }
    }

    pub fn find_point(&self, object_type: ObjectType, instance: u32) -> Option<&SimulatedPoint> {
        self.points
            .iter()
            .find(|p| p.object_type == object_type && p.instance == instance)
    }
}

pub fn object_type_from_str(value: &str) -> Option<ObjectType> {
    match value.trim().to_ascii_lowercase().as_str() {
        "analog_input" => Some(ObjectType::AnalogInput),
        "analog_output" => Some(ObjectType::AnalogOutput),
        "analog_value" => Some(ObjectType::AnalogValue),
        "binary_input" => Some(ObjectType::BinaryInput),
        "binary_output" => Some(ObjectType::BinaryOutput),
        "binary_value" => Some(ObjectType::BinaryValue),
        "multi_state_input" => Some(ObjectType::MultiStateInput),
        "multi_state_output" => Some(ObjectType::MultiStateOutput),
        "multi_state_value" => Some(ObjectType::MultiStateValue),
        _ => None,
    }
}

pub fn units_from_str(value: Option<&str>) -> u32 {
    // BACnet engineering-units enumeration (ANSI/ASHRAE Std 135).
    match value.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("degrees_celsius") => 62,
        Some("degrees_fahrenheit") => 64,
        Some("degrees_kelvin") => 63,
        Some("percent") => 98,
        Some("percent_relative_humidity") => 29,
        Some("parts_per_million") => 96,
        Some("parts_per_billion") => 97,
        Some("watts") => 47,
        Some("kilowatts") => 48,
        Some("kilovolt_amperes") => 49,
        Some("kilovolt_amperes_reactive") => 52,
        Some("watt_hours") => 18,
        Some("kilowatt_hours") => 19,
        Some("volts") => 5,
        Some("amperes") => 3,
        Some("hertz") => 27,
        Some("pascals") => 53,
        Some("kilopascals") => 54,
        Some("bar") => 55,
        Some("cubic_feet_per_minute") => 84,
        Some("liters_per_second") => 87,
        Some("cubic_meters_per_hour") => 135,
        Some("cubic_meters") => 80,
        Some("liters") => 82,
        Some("meters_per_second") => 74,
        Some("minutes") => 72,
        Some("hours") => 71,
        Some("seconds") => 73,
        Some("no_units") | None => 95,
        Some(_) => 95,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DeviceSpec, PointSpec};
    use crate::simulation::profiles::ProfileSpec;

    #[test]
    fn object_type_from_str_parses_known_trimmed_case_insensitive_and_rejects_unknown() {
        let cases = [
            ("analog_input", Some(ObjectType::AnalogInput)),
            ("analog_output", Some(ObjectType::AnalogOutput)),
            ("analog_value", Some(ObjectType::AnalogValue)),
            ("binary_input", Some(ObjectType::BinaryInput)),
            ("binary_output", Some(ObjectType::BinaryOutput)),
            ("binary_value", Some(ObjectType::BinaryValue)),
            ("multi_state_input", Some(ObjectType::MultiStateInput)),
            ("multi_state_output", Some(ObjectType::MultiStateOutput)),
            ("multi_state_value", Some(ObjectType::MultiStateValue)),
            ("  ANALOG_INPUT  ", Some(ObjectType::AnalogInput)),
            ("Analog_Input", Some(ObjectType::AnalogInput)),
            ("unknown_type", None),
            ("", None),
        ];
        for (input, expected) in cases {
            assert_eq!(object_type_from_str(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn units_from_str_maps_known_units_and_defaults_to_no_units() {
        let cases = [
            (Some("degrees_celsius"), 62),
            (Some("  DEGREES_CELSIUS "), 62),
            (Some("degrees_fahrenheit"), 64),
            (Some("degrees_kelvin"), 63),
            (Some("percent"), 98),
            (Some("percent_relative_humidity"), 29),
            (Some("parts_per_million"), 96),
            (Some("parts_per_billion"), 97),
            (Some("Watts"), 47),
            (Some("kilowatts"), 48),
            (Some("kilovolt_amperes"), 49),
            (Some("kilovolt_amperes_reactive"), 52),
            (Some("watt_hours"), 18),
            (Some("kilowatt_hours"), 19),
            (Some("volts"), 5),
            (Some("amperes"), 3),
            (Some("hertz"), 27),
            (Some("pascals"), 53),
            (Some("kilopascals"), 54),
            (Some("bar"), 55),
            (Some("cubic_feet_per_minute"), 84),
            (Some("liters_per_second"), 87),
            (Some("cubic_meters_per_hour"), 135),
            (Some("cubic_meters"), 80),
            (Some("liters"), 82),
            (Some("meters_per_second"), 74),
            (Some("minutes"), 72),
            (Some("hours"), 71),
            (Some("seconds"), 73),
            (Some("no_units"), 95),
            (Some("flux_capacitors"), 95),
            (Some(""), 95),
            (None, 95),
        ];
        for (input, expected) in cases {
            assert_eq!(units_from_str(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn simulated_point_converts_present_value_and_filters_unknown_types() {
        let cases = [
            (
                "analog_input",
                ProfileSpec::Constant { value: 22.5 },
                PropertyValue::Real(22.5),
            ),
            (
                "binary_value",
                ProfileSpec::ConstantBool { value: true },
                PropertyValue::Boolean(true),
            ),
            (
                "multi_state_value",
                ProfileSpec::ConstantState { value: 2 },
                PropertyValue::Unsigned(2),
            ),
        ];
        for (object_type, profile, expected) in cases {
            let point = SimulatedPoint::from_spec(&PointSpec {
                label: "p".into(),
                object_type: object_type.into(),
                units: None,
                instance: 1,
                profile,
            })
            .unwrap();
            assert_eq!(point.present_value_property(), expected);
        }

        let invalid = PointSpec {
            label: "bad".into(),
            object_type: "not_a_bacnet_type".into(),
            units: None,
            instance: 9,
            profile: ProfileSpec::Constant { value: 0.0 },
        };
        assert!(SimulatedPoint::from_spec(&invalid).is_none());
    }

    #[test]
    fn simulated_device_tick_preseeds_siblings_regardless_of_point_order() {
        // Place DerivedConstant before its source so pre-seeding is required on the first tick.
        let spec = DeviceSpec {
            device_id: 5001,
            name: "AHU".into(),
            points: vec![
                PointSpec {
                    label: "power_copy".into(),
                    object_type: "analog_value".into(),
                    units: None,
                    instance: 2,
                    profile: ProfileSpec::DerivedConstant {
                        from: "power".into(),
                    },
                },
                PointSpec {
                    label: "power".into(),
                    object_type: "analog_value".into(),
                    units: None,
                    instance: 1,
                    profile: ProfileSpec::Constant { value: 100.0 },
                },
                PointSpec {
                    label: "ignored".into(),
                    object_type: "invalid_type".into(),
                    units: None,
                    instance: 3,
                    profile: ProfileSpec::Constant { value: 1.0 },
                },
            ],
        };
        let mut device = SimulatedDevice::from_spec(&spec);
        assert_eq!(device.points.len(), 2);
        device.tick(1.0, 0.0, 0.0, 25.0);

        let copy = device.find_point(ObjectType::AnalogValue, 2).unwrap();
        assert_eq!(copy.value, PointValue::Real(100.0));
        assert!(device.find_point(ObjectType::AnalogValue, 99).is_none());
    }
}
