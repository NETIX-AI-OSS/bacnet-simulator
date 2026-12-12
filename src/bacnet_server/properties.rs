use std::collections::HashMap;

use bacnet_rs::object::{ObjectIdentifier, ObjectType, PropertyIdentifier};
use bacnet_rs::property::{self, PropertyValue};
use bacnet_rs::service::{ReadPropertyRequest, ReadPropertyResponse};

use crate::simulation::Simulation;
use crate::simulation::registry::{DeviceEntry, PointEntry};

use super::{MAX_APDU_LENGTH, VENDOR_ID};

/// A single property read operation, built either directly from `bacnet-types` values (by `rpm.rs`) or from a `ReadPropertyRequest`.
pub(super) struct PropertyRead {
    pub object_identifier: ObjectIdentifier,
    pub property_identifier: PropertyIdentifier,
    pub property_array_index: Option<u32>,
}

impl PropertyRead {
    pub fn from_request(request: &ReadPropertyRequest) -> Self {
        Self {
            object_identifier: request.object_identifier,
            property_identifier: request.property_identifier,
            property_array_index: request.property_array_index,
        }
    }
}

pub fn handle_read_property(
    service_data: &[u8],
    devices: &[DeviceEntry],
    simulation: &Simulation,
) -> Option<Vec<u8>> {
    let request = ReadPropertyRequest::decode(service_data).ok()?;
    let value = resolve_property_read(&PropertyRead::from_request(&request), devices, simulation)?;
    let response = ReadPropertyResponse {
        object_identifier: request.object_identifier,
        property_identifier: request.property_identifier,
        property_array_index: request.property_array_index,
        property_values: vec![value],
    };
    let mut ack = Vec::new();
    response.encode(&mut ack).ok()?;
    Some(ack)
}

/// Build an O(1) device-id index from a flat device slice, rebuilt once per request since 200-300 devices makes the allocation cheap.
fn index_devices_by_id(devices: &[DeviceEntry]) -> HashMap<u32, &DeviceEntry> {
    devices.iter().map(|d| (d.device_id, d)).collect()
}

pub fn resolve_property_read(
    read: &PropertyRead,
    devices: &[DeviceEntry],
    simulation: &Simulation,
) -> Option<PropertyValue> {
    let object_type = read.object_identifier.object_type;
    let instance = read.object_identifier.instance;

    if object_type == ObjectType::Device {
        // O(1) device lookup by id.
        let index = index_devices_by_id(devices);
        let device = index.get(&instance)?;
        return read_device_property(device, read.property_identifier, read.property_array_index);
    }

    // Point lookup scans all devices; could be a startup-built id map instead
    for device in devices {
        let Some(point) = device.find_point(object_type, instance) else {
            continue;
        };
        return read_point_property(
            simulation,
            device.device_id,
            &device.name,
            point,
            read.property_identifier,
        );
    }

    None
}

pub fn encode_property_value_bytes(value: &PropertyValue) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    property::encode_property_value(value, &mut bytes).ok()?;
    Some(bytes)
}

fn read_device_property(
    device: &DeviceEntry,
    property: PropertyIdentifier,
    array_index: Option<u32>,
) -> Option<PropertyValue> {
    match property {
        PropertyIdentifier::ObjectList => match array_index {
            Some(0) => Some(PropertyValue::Unsigned(device.object_list_len() as u64)),
            Some(index) => {
                let (object_type, instance) = device.object_list_entry(index)?;
                Some(PropertyValue::ObjectIdentifier(ObjectIdentifier::new(
                    object_type,
                    instance,
                )))
            }
            None => None,
        },
        PropertyIdentifier::ObjectName => Some(PropertyValue::CharacterString(device.name.clone())),
        PropertyIdentifier::ObjectIdentifier => Some(PropertyValue::ObjectIdentifier(
            ObjectIdentifier::new(ObjectType::Device, device.device_id),
        )),
        PropertyIdentifier::VendorIdentifier => Some(PropertyValue::Unsigned(VENDOR_ID as u64)),
        PropertyIdentifier::MaxApduLengthAccepted => {
            Some(PropertyValue::Unsigned(MAX_APDU_LENGTH as u64))
        }
        // 4 = NoSegmentation. Clients should chunk RPMs; the server does not segment.
        PropertyIdentifier::SegmentationSupported => Some(PropertyValue::Enumerated(4)),
        _ => None,
    }
}

fn read_point_property(
    simulation: &Simulation,
    device_id: u32,
    device_name: &str,
    point: &PointEntry,
    property: PropertyIdentifier,
) -> Option<PropertyValue> {
    match property {
        PropertyIdentifier::ObjectName => Some(PropertyValue::CharacterString(format!(
            "{} {}",
            device_name,
            point.label.replace('_', " ")
        ))),
        PropertyIdentifier::Description => {
            Some(PropertyValue::CharacterString(point.label.clone()))
        }
        PropertyIdentifier::PresentValue => {
            simulation.present_value(device_id, point.object_type, point.instance)
        }
        PropertyIdentifier::Units => Some(PropertyValue::Enumerated(point.units)),
        PropertyIdentifier::ObjectIdentifier => Some(PropertyValue::ObjectIdentifier(
            ObjectIdentifier::new(point.object_type, point.instance),
        )),
        PropertyIdentifier::ObjectType => {
            let raw: u32 = point.object_type.into();
            Some(PropertyValue::Enumerated(raw))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        AssetInstanceSpec, AssetTemplate, BuildingConfig, IdPolicy, SeasonalityConfig,
        SimulatorConfig, TemplatePointSpec, WeeklySchedule,
    };
    use crate::simulation::Simulation;
    use crate::simulation::profiles::ProfileSpec;
    use crate::simulation::registry::build_device_registry;
    use std::collections::HashMap;

    fn tp(label: &str, object_type: &str, units: Option<&str>, profile: ProfileSpec) -> TemplatePointSpec {
        TemplatePointSpec {
            label: label.into(),
            object_type: object_type.into(),
            units: units.map(str::to_string),
            profile,
        }
    }

    fn fixture() -> (Simulation, Vec<DeviceEntry>) {
        let templates = HashMap::from([(
            "tpl".to_string(),
            AssetTemplate {
                description: String::new(),
                points: vec![
                    tp("supply_air_temp", "analog_input", Some("degrees_celsius"), ProfileSpec::Constant { value: 42.0 }),
                    tp("fan_status", "binary_input", None, ProfileSpec::ConstantBool { value: true }),
                    tp("mode", "multi_state_value", None, ProfileSpec::ConstantState { value: 3 }),
                ],
            },
        )]);
        let cfg = SimulatorConfig {
            building: BuildingConfig { name: "Test Building".into(), location: None, timezone: None },
            seasonality: SeasonalityConfig {
                weekly_schedule: WeeklySchedule { weekday_occupancy: vec![], weekend_occupancy: vec![] },
            },
            id_policy: IdPolicy { device_id_base: 1000, per_template_block: 100 },
            templates,
            instances: vec![AssetInstanceSpec { template: "tpl".into(), name_prefix: "DEV".into(), zone: None, count: 1 }],
        };
        let sim = Simulation::new(&cfg).expect("simulation");
        let registry = build_device_registry(&sim.devices);
        (sim, registry)
    }

    fn read_prop(
        oid: ObjectIdentifier,
        prop: PropertyIdentifier,
        index: Option<u32>,
        registry: &[DeviceEntry],
        sim: &Simulation,
    ) -> Option<PropertyValue> {
        resolve_property_read(
            &PropertyRead { object_identifier: oid, property_identifier: prop, property_array_index: index },
            registry,
            sim,
        )
    }

    #[test]
    fn resolve_device_properties_and_object_list() {
        let (sim, registry) = fixture();
        let dev_oid = ObjectIdentifier::new(ObjectType::Device, registry[0].device_id);
        let ai1 = ObjectIdentifier::new(ObjectType::AnalogInput, 1);

        let cases = [
            (PropertyIdentifier::ObjectName, None, Some(PropertyValue::CharacterString("DEV-001".into()))),
            (PropertyIdentifier::ObjectIdentifier, None, Some(PropertyValue::ObjectIdentifier(dev_oid))),
            (PropertyIdentifier::VendorIdentifier, None, Some(PropertyValue::Unsigned(VENDOR_ID as u64))),
            (PropertyIdentifier::MaxApduLengthAccepted, None, Some(PropertyValue::Unsigned(MAX_APDU_LENGTH as u64))),
            (PropertyIdentifier::SegmentationSupported, None, Some(PropertyValue::Enumerated(4))),
            (PropertyIdentifier::ObjectList, Some(0), Some(PropertyValue::Unsigned(3))),
            (PropertyIdentifier::ObjectList, Some(1), Some(PropertyValue::ObjectIdentifier(ai1))),
            (PropertyIdentifier::ObjectList, Some(99), None),
            (PropertyIdentifier::ObjectList, None, None),
            (PropertyIdentifier::from(9999u32), None, None),
        ];
        for (prop, idx, expected) in cases {
            assert_eq!(read_prop(dev_oid, prop, idx, &registry, &sim), expected, "{prop:?} idx {idx:?}");
        }

        let unknown = ObjectIdentifier::new(ObjectType::Device, 99999);
        assert!(read_prop(unknown, PropertyIdentifier::ObjectName, None, &registry, &sim).is_none());
    }

    #[test]
    fn resolve_point_properties_and_missing_point() {
        let (sim, registry) = fixture();
        let ai = ObjectIdentifier::new(ObjectType::AnalogInput, 1);
        let bi = ObjectIdentifier::new(ObjectType::BinaryInput, 1);
        let msv = ObjectIdentifier::new(ObjectType::MultiStateValue, 1);
        let missing = ObjectIdentifier::new(ObjectType::AnalogInput, 999);

        let cases = [
            (ai, PropertyIdentifier::ObjectName, Some(PropertyValue::CharacterString("DEV-001 supply air temp".into()))),
            (ai, PropertyIdentifier::Description, Some(PropertyValue::CharacterString("supply_air_temp".into()))),
            (ai, PropertyIdentifier::PresentValue, Some(PropertyValue::Real(42.0))),
            (ai, PropertyIdentifier::Units, Some(PropertyValue::Enumerated(62))),
            (ai, PropertyIdentifier::ObjectIdentifier, Some(PropertyValue::ObjectIdentifier(ai))),
            (ai, PropertyIdentifier::ObjectType, Some(PropertyValue::Enumerated(0))),
            (ai, PropertyIdentifier::from(9999u32), None),
            (bi, PropertyIdentifier::PresentValue, Some(PropertyValue::Boolean(true))),
            (msv, PropertyIdentifier::PresentValue, Some(PropertyValue::Unsigned(3))),
            (missing, PropertyIdentifier::PresentValue, None),
        ];
        for (oid, prop, expected) in cases {
            assert_eq!(read_prop(oid, prop, None, &registry, &sim), expected, "{oid:?} {prop:?}");
        }
    }

    #[test]
    fn handle_read_property_round_trips_and_rejects_invalid_requests() {
        let (sim, registry) = fixture();
        let req = ReadPropertyRequest::new(
            ObjectIdentifier::new(ObjectType::AnalogInput, 1),
            PropertyIdentifier::PresentValue,
        );
        let mut req_bytes = Vec::new();
        req.encode(&mut req_bytes).unwrap();

        let ack = handle_read_property(&req_bytes, &registry, &sim).expect("valid RP ack");
        let resp = ReadPropertyResponse::decode(&ack).expect("decode RP ack");
        assert_eq!(resp.object_identifier, req.object_identifier);
        assert_eq!(resp.property_identifier, PropertyIdentifier::PresentValue);
        assert_eq!(resp.property_values, vec![PropertyValue::Real(42.0)]);

        assert!(handle_read_property(&[0xFF, 0x00], &registry, &sim).is_none());

        let mut unknown_bytes = Vec::new();
        ReadPropertyRequest::new(
            ObjectIdentifier::new(ObjectType::AnalogInput, 999),
            PropertyIdentifier::PresentValue,
        )
        .encode(&mut unknown_bytes)
        .unwrap();
        assert!(handle_read_property(&unknown_bytes, &registry, &sim).is_none());
    }
}
