use bacnet_services::rpm::{
    ReadAccessResult, ReadPropertyMultipleACK, ReadPropertyMultipleRequest, ReadResultElement,
};
use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;

use crate::simulation::Simulation;
use crate::simulation::registry::DeviceEntry;

use super::properties::{PropertyRead, encode_property_value_bytes, resolve_property_read};

// BACnet/IP single-segment APDU cap; oversized RPM ACKs return None -> Error
const RPM_ACK_MAX_BYTES: usize = 1400;

pub fn handle_read_property_multiple(
    service_data: &[u8],
    devices: &[DeviceEntry],
    simulation: &Simulation,
) -> Option<Vec<u8>> {
    let request = ReadPropertyMultipleRequest::decode(service_data).ok()?;
    let mut list_of_read_access_results = Vec::new();

    for spec in request.list_of_read_access_specs {
        let mut list_of_results = Vec::new();
        for reference in spec.list_of_property_references {
            let read = PropertyRead {
                object_identifier: types_to_rs_object_id(spec.object_identifier),
                property_identifier: types_to_rs_property(reference.property_identifier),
                property_array_index: reference.property_array_index,
            };
            let element = match resolve_property_read(&read, devices, simulation) {
                Some(value) => ReadResultElement {
                    property_identifier: reference.property_identifier,
                    property_array_index: reference.property_array_index,
                    property_value: encode_property_value_bytes(&value),
                    error: None,
                },
                None => ReadResultElement {
                    property_identifier: reference.property_identifier,
                    property_array_index: reference.property_array_index,
                    property_value: None,
                    error: Some((ErrorClass::OBJECT, ErrorCode::UNKNOWN_PROPERTY)),
                },
            };
            list_of_results.push(element);
        }
        list_of_read_access_results.push(ReadAccessResult {
            object_identifier: spec.object_identifier,
            list_of_results,
        });
    }

    let ack = ReadPropertyMultipleACK {
        list_of_read_access_results,
    };
    let mut buf = BytesMut::new();
    ack.encode(&mut buf);
    if buf.len() > RPM_ACK_MAX_BYTES {
        log::warn!(
            "RPM ACK size {} exceeds {} bytes; returning error (segmentation not supported)",
            buf.len(),
            RPM_ACK_MAX_BYTES
        );
        return None;
    }
    Some(buf.to_vec())
}

fn types_to_rs_object_id(identifier: ObjectIdentifier) -> bacnet_rs::object::ObjectIdentifier {
    bacnet_rs::object::ObjectIdentifier::new(
        bacnet_rs::object::ObjectType::from(identifier.object_type().to_raw()),
        identifier.instance_number(),
    )
}

fn types_to_rs_property(identifier: PropertyIdentifier) -> bacnet_rs::object::PropertyIdentifier {
    bacnet_rs::object::PropertyIdentifier::from(identifier.to_raw())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bacnet_services::common::PropertyReference;
    use bacnet_services::rpm::ReadAccessSpecification;
    use bacnet_types::enums::ObjectType;

    use crate::config::minimal::{MinimalConfigOptions, PresetSize};
    use crate::config::SimulatorConfig;
    use crate::simulation::registry::build_device_registry;

    fn make_sim() -> (Simulation, Vec<DeviceEntry>) {
        let cfg = SimulatorConfig::from_minimal(&MinimalConfigOptions {
            size: PresetSize::Small,
            include_plant: true,
            include_ahus: false,
            include_vavs: false,
            include_meters: false,
            ..Default::default()
        })
        .unwrap();
        let sim = Simulation::new(&cfg).unwrap();
        let registry = build_device_registry(&sim.devices);
        (sim, registry)
    }

    fn prop_ref(property_identifier: PropertyIdentifier, property_array_index: Option<u32>) -> PropertyReference {
        PropertyReference { property_identifier, property_array_index }
    }

    fn encode_rpm(specs: Vec<ReadAccessSpecification>) -> BytesMut {
        let mut buf = BytesMut::new();
        ReadPropertyMultipleRequest { list_of_read_access_specs: specs }.encode(&mut buf);
        buf
    }

    #[test]
    fn handle_rpm_returns_mixed_values_and_per_property_errors() {
        let (sim, registry) = make_sim();
        let dev = &registry[0];
        let pt = &dev.points[0];
        let req_buf = encode_rpm(vec![
            ReadAccessSpecification {
                object_identifier: ObjectIdentifier::new(ObjectType::DEVICE, dev.device_id).unwrap(),
                list_of_property_references: vec![
                    prop_ref(PropertyIdentifier::OBJECT_NAME, None),
                    prop_ref(PropertyIdentifier::OBJECT_LIST, Some(0)),
                    prop_ref(PropertyIdentifier::from_raw(9999), None),
                ],
            },
            ReadAccessSpecification {
                object_identifier: ObjectIdentifier::new(
                    ObjectType::from_raw(u32::from(pt.object_type)),
                    pt.instance,
                )
                .unwrap(),
                list_of_property_references: vec![prop_ref(PropertyIdentifier::PRESENT_VALUE, None)],
            },
        ]);

        let ack_bytes = handle_read_property_multiple(&req_buf, &registry, &sim).expect("RPM ACK");
        let ack = ReadPropertyMultipleACK::decode(&ack_bytes).expect("decode RPM ACK");
        assert_eq!(ack.list_of_read_access_results.len(), 2);

        let dev_results = &ack.list_of_read_access_results[0].list_of_results;
        assert!(dev_results[0].property_value.is_some() && dev_results[0].error.is_none());
        assert!(dev_results[1].property_value.is_some() && dev_results[1].error.is_none());
        assert_eq!(dev_results[2].error, Some((ErrorClass::OBJECT, ErrorCode::UNKNOWN_PROPERTY)));
        assert!(ack.list_of_read_access_results[1].list_of_results[0].property_value.is_some());
    }

    #[test]
    fn handle_rpm_rejects_malformed_and_oversized_responses() {
        let (sim, registry) = make_sim();
        assert!(handle_read_property_multiple(&[0xFF, 0xFE], &registry, &sim).is_none());

        // Repeat enough property references to exceed the 1400-byte single-segment cap.
        let req_buf = encode_rpm(vec![ReadAccessSpecification {
            object_identifier: ObjectIdentifier::new(ObjectType::DEVICE, registry[0].device_id).unwrap(),
            list_of_property_references: vec![prop_ref(PropertyIdentifier::OBJECT_NAME, None); 150],
        }]);
        assert!(handle_read_property_multiple(&req_buf, &registry, &sim).is_none());
    }
}
