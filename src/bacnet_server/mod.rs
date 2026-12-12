mod apdu;
mod properties;
mod rpm;
mod whois_compat;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bacnet_rs::app::Apdu;
use bacnet_rs::network::Npdu;
use bacnet_rs::object::{Device, Segmentation};
use bacnet_rs::service::{ConfirmedServiceChoice, IAmRequest, UnconfirmedServiceChoice};
use log::{error, info, warn};
use tokio::net::UdpSocket;
use tokio::sync::Mutex;

use crate::app::log::AppLog;
use crate::app::metrics::AppMetrics;
use crate::simulation::Simulation;
use crate::simulation::registry::DeviceEntry;

/// BACnet vendor identifier assigned to this simulator.
pub const VENDOR_ID: u32 = 260;

/// Maximum APDU length (1476 = 1500 MTU − 14 Ethernet − 20 IP − 8 UDP − BVLC/NPDU overhead), the BACnet/IP single-segment ceiling.
pub const MAX_APDU_LENGTH: u32 = 1476;

pub struct BacnetServer {
    simulation: Arc<Mutex<Simulation>>,
    devices: Vec<DeviceEntry>,
    port: u16,
    metrics: Arc<AppMetrics>,
    app_log: Option<Arc<AppLog>>,
}

impl BacnetServer {
    pub fn new(
        simulation: Arc<Mutex<Simulation>>,
        devices: Vec<DeviceEntry>,
        port: u16,
        metrics: Arc<AppMetrics>,
        app_log: Option<Arc<AppLog>>,
    ) -> Self {
        Self {
            simulation,
            devices,
            port,
            metrics,
            app_log,
        }
    }

    fn log_info(&self, msg: impl Into<String>) {
        let msg = msg.into();
        if let Some(log) = &self.app_log {
            log.push(msg);
        } else {
            info!("{}", msg);
        }
    }

    fn log_warn(&self, msg: impl Into<String>) {
        let msg = msg.into();
        if let Some(log) = &self.app_log {
            log.push(format!("WARN: {msg}"));
        } else {
            warn!("{}", msg);
        }
    }

    fn log_error(&self, msg: impl Into<String>) {
        let msg = msg.into();
        if let Some(log) = &self.app_log {
            log.push(format!("ERROR: {msg}"));
        } else {
            error!("{}", msg);
        }
    }

    pub async fn run(self) {
        let addr = format!("0.0.0.0:{}", self.port);
        let socket = match UdpSocket::bind(&addr).await {
            Ok(s) => Arc::new(s),
            Err(e) => {
                self.log_error(format!("Failed to bind to {addr}: {e}"));
                self.metrics.set_listening(false);
                return;
            }
        };

        if let Err(e) = socket.set_broadcast(true) {
            self.log_warn(format!("Failed to set broadcast on socket: {e}"));
        }

        self.metrics.set_listening(true);
        self.log_info(format!("BACnet Simulator Server listening on {addr}"));

        // Dedicated tick task fires every second using Instant for accurate dt
        let sim_clone = Arc::clone(&self.simulation);
        let metrics = Arc::clone(&self.metrics);
        let app_log = self.app_log.clone();
        let devices = self.devices;
        let simulation = Arc::clone(&self.simulation);

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            let mut last_tick = Instant::now();
            loop {
                interval.tick().await;
                let elapsed = last_tick.elapsed().as_secs_f64();
                last_tick = Instant::now();
                let mut sim = sim_clone.lock().await;
                sim.update(elapsed);
            }
        });

        // 4096: headroom above MAX_APDU_LENGTH for BVLC/NPDU framing/padding
        let mut buf = [0u8; 4096];
        loop {
            match socket.recv_from(&mut buf).await {
                Ok((len, src)) => {
                    handle_datagram(
                        &socket,
                        &buf[..len],
                        src,
                        &simulation,
                        &devices,
                        &metrics,
                        &app_log,
                    )
                    .await;
                }
                Err(e) => {
                    // Windows ICMP-unreachable resets are harmless; ignore
                    if e.kind() == std::io::ErrorKind::ConnectionReset {
                        continue;
                    }
                    if let Some(log) = &app_log {
                        log.push(format!("WARN: Error receiving from socket: {e}"));
                    } else {
                        warn!("Error receiving from socket: {}", e);
                    }
                }
            }
        }
    }
}

async fn handle_datagram(
    socket: &UdpSocket,
    data: &[u8],
    src: SocketAddr,
    simulation: &Arc<Mutex<Simulation>>,
    devices: &[DeviceEntry],
    metrics: &Arc<AppMetrics>,
    app_log: &Option<Arc<AppLog>>,
) {
        let Some(apdu_bytes) = extract_apdu(data) else {
            return;
        };

        let apdu = match Apdu::decode(&apdu_bytes) {
            Ok(apdu) => apdu,
            Err(_) => return,
        };

        if apdu::is_unconfirmed_whois(&apdu) {
            if let Apdu::UnconfirmedRequest { service_data, .. } = apdu {
                handle_whois(
                    service_data,
                    socket,
                    src,
                    simulation,
                    metrics,
                    app_log,
                )
                .await;
            }
            return;
        }

        if let Apdu::ConfirmedRequest {
            invoke_id,
            service_choice,
            service_data,
            ..
        } = apdu
        {
            handle_confirmed_request(
                socket,
                src,
                invoke_id,
                service_choice,
                &service_data,
                simulation,
                devices,
                metrics,
                app_log,
            )
            .await;
        }
}

async fn handle_confirmed_request(
    socket: &UdpSocket,
    src: SocketAddr,
    invoke_id: u8,
    service_choice: ConfirmedServiceChoice,
    service_data: &[u8],
    simulation: &Arc<Mutex<Simulation>>,
    devices: &[DeviceEntry],
    metrics: &Arc<AppMetrics>,
    app_log: &Option<Arc<AppLog>>,
) {
    let sim = simulation.lock().await;
    let response = match service_choice {
        ConfirmedServiceChoice::ReadProperty => {
            metrics.record_read_property(src);
            properties::handle_read_property(service_data, devices, &sim)
                .map(|ack| apdu::build_complex_ack(invoke_id, service_choice, ack))
        }
        ConfirmedServiceChoice::ReadPropertyMultiple => {
            metrics.record_read_property_multiple(src);
            rpm::handle_read_property_multiple(service_data, devices, &sim)
                .map(|ack| apdu::build_complex_ack(invoke_id, service_choice, ack))
        }
        _ => {
            let msg = format!("Unsupported confirmed service {service_choice:?} from {src}");
            if let Some(log) = app_log {
                log.push(msg);
            } else {
                info!("{}", msg);
            }
            None
        }
    };
    drop(sim);

    let Some(apdu_bytes) = response else {
        let error = apdu::build_error_pdu(invoke_id, service_choice, 0, 31);
        if let Some(packet) = wrap_unicast_npdu(&error).ok() {
            let _ = socket.send_to(&packet, src).await;
        }
        return;
    };

    if let Some(packet) = wrap_unicast_npdu(&apdu_bytes).ok() {
        if let Err(e) = socket.send_to(&packet, src).await {
            let msg = format!("Failed to send confirmed ack to {src}: {e}");
            if let Some(log) = app_log {
                log.push(format!("ERROR: {msg}"));
            } else {
                error!("{}", msg);
            }
        }
    }
}

async fn handle_whois(
    service_data: Vec<u8>,
    socket: &UdpSocket,
    src: SocketAddr,
    simulation: &Arc<Mutex<Simulation>>,
    metrics: &Arc<AppMetrics>,
    app_log: &Option<Arc<AppLog>>,
) {
    metrics.record_who_is(src);
    let whois = whois_compat::decode_whois(&service_data);

    let responses: Vec<(u32, Vec<u8>)> = {
        let sim = simulation.lock().await;
        sim.devices
            .iter()
            .filter(|device| whois.matches(device.device_id))
            .filter_map(|device| {
                create_iam_response(device.device_id, &device.name)
                    .ok()
                    .map(|bytes| (device.device_id, bytes))
            })
            .collect()
    };

    let msg = format!(
        "Responding to Who-Is from {src}: {} device(s)",
        responses.len()
    );
    if let Some(log) = app_log {
        log.push(msg);
    } else {
        info!("{}", msg);
    }

    for (device_id, response) in responses {
        if let Err(e) = socket.send_to(&response, src).await {
            let msg = format!("Failed to send I-Am for device {device_id}: {e}");
            if let Some(log) = app_log {
                log.push(format!("ERROR: {msg}"));
            } else {
                error!("{}", msg);
            }
        }
        tokio::time::sleep(Duration::from_micros(500)).await;
    }
}

fn extract_apdu(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 4 || data[0] != 0x81 {
        return None;
    }

    let bvlc_function = data[1];
    let bvlc_length = ((data[2] as u16) << 8) | (data[3] as u16);
    if data.len() != bvlc_length as usize {
        return None;
    }

    let npdu_start = match bvlc_function {
        0x0A | 0x0B => 4,
        0x04 => 10,
        _ => return None,
    };

    if data.len() <= npdu_start {
        return None;
    }

    let (_npdu, npdu_len) = Npdu::decode(&data[npdu_start..]).ok()?;
    let apdu_start = npdu_start + npdu_len;
    if data.len() <= apdu_start {
        return None;
    }

    Some(data[apdu_start..].to_vec())
}

fn create_iam_response(device_id: u32, name: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut device = Device::new(device_id, name.to_string());
    device.set_vendor_by_id(VENDOR_ID as u16)?;

    let iam = IAmRequest::new(
        device.identifier,
        MAX_APDU_LENGTH,
        Segmentation::Both,
        device.vendor_identifier,
    );

    let mut iam_buffer = Vec::new();
    iam.encode(&mut iam_buffer)?;

    let mut apdu = vec![0x10];
    apdu.push(UnconfirmedServiceChoice::IAm as u8);
    apdu.extend_from_slice(&iam_buffer);

    wrap_unicast_npdu(&apdu)
}

fn wrap_unicast_npdu(apdu: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut npdu = Npdu::new();
    npdu.control.priority = 0;
    let mut message = npdu.encode();
    message.extend_from_slice(apdu);

    let mut bvlc_message = vec![0x81, 0x0A, 0x00, 0x00];
    bvlc_message.extend_from_slice(&message);
    let total_len = bvlc_message.len() as u16;
    bvlc_message[2] = (total_len >> 8) as u8;
    bvlc_message[3] = (total_len & 0xFF) as u8;
    Ok(bvlc_message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::minimal::{MinimalConfigOptions, PresetSize};
    use crate::config::SimulatorConfig;
    use crate::simulation::registry::build_device_registry;
    use bacnet_rs::app::{MaxApduSize, MaxSegments};
    use bacnet_rs::object::{ObjectIdentifier, ObjectType, PropertyIdentifier};
    use bacnet_rs::service::{ReadPropertyRequest, ReadPropertyResponse, WhoIsRequest};
    use bacnet_services::common::PropertyReference;
    use bacnet_services::rpm::{
        ReadAccessSpecification, ReadPropertyMultipleACK, ReadPropertyMultipleRequest,
    };
    use bytes::BytesMut;

    fn bvlc_frame(function: u8, payload: &[u8]) -> Vec<u8> {
        let total = 4 + payload.len();
        let mut frame = vec![0x81, function, (total >> 8) as u8, (total & 0xFF) as u8];
        frame.extend_from_slice(payload);
        frame
    }

    fn minimal_npdu_apdu(apdu: &[u8]) -> Vec<u8> {
        let mut v = vec![0x01, 0x00];
        v.extend_from_slice(apdu);
        v
    }

    #[test]
    fn extract_apdu_accepts_valid_bvlc_functions_and_round_trips_wrap() {
        let apdu = &[0x10, 0x08];
        let npdu_apdu = minimal_npdu_apdu(apdu);
        let mut forwarded = vec![0u8; 6];
        forwarded.extend_from_slice(&npdu_apdu);

        for frame in [
            bvlc_frame(0x0A, &npdu_apdu),
            bvlc_frame(0x0B, &npdu_apdu),
            bvlc_frame(0x04, &forwarded),
            wrap_unicast_npdu(apdu).unwrap(),
        ] {
            assert_eq!(extract_apdu(&frame).as_deref(), Some(&apdu[..]));
        }
    }

    #[test]
    fn extract_apdu_rejects_malformed_frames() {
        let npdu_apdu = minimal_npdu_apdu(&[0x10, 0x08]);
        let mut bad_magic = bvlc_frame(0x0A, &npdu_apdu);
        bad_magic[0] = 0x82;
        let mut bad_len = bvlc_frame(0x0A, &npdu_apdu);
        bad_len[3] += 1;

        let invalid_frames = [
            vec![],
            vec![0x81, 0x0A, 0x00],                 // too short
            bad_magic,                              // non-0x81 magic
            bad_len,                                // length mismatch
            bvlc_frame(0xFF, &npdu_apdu),           // unknown BVLC function
            vec![0x81, 0x0A, 0x00, 0x04],           // empty after BVLC header
            bvlc_frame(0x04, &[0u8; 6]),            // forwarded header with no NPDU
            bvlc_frame(0x0A, &[0x01, 0x00]),        // NPDU with no APDU bytes
            bvlc_frame(0x0A, &[0x99, 0xFF, 0x00]),  // invalid NPDU version
        ];
        for frame in invalid_frames {
            assert!(extract_apdu(&frame).is_none(), "expected None for {frame:02X?}");
        }
    }

    #[test]
    fn create_iam_response_encodes_decodable_iam_frame() {
        let frame = create_iam_response(10101, "CH-001").unwrap();
        let apdu_bytes = extract_apdu(&frame).expect("valid BVLC+NPDU");
        let apdu = Apdu::decode(&apdu_bytes).expect("valid APDU");
        match apdu {
            Apdu::UnconfirmedRequest {
                service_choice: UnconfirmedServiceChoice::IAm,
                service_data,
            } => {
                let iam = IAmRequest::decode(&service_data).expect("valid I-Am");
                assert_eq!(iam.device_identifier.instance, 10101);
                assert_eq!(iam.max_apdu_length_accepted, MAX_APDU_LENGTH);
                assert_eq!(u32::from(iam.vendor_identifier), VENDOR_ID);
            }
            other => panic!("unexpected APDU: {other:?}"),
        }
    }

    fn confirmed_frame(
        invoke_id: u8,
        service_choice: ConfirmedServiceChoice,
        service_data: Vec<u8>,
    ) -> Vec<u8> {
        let apdu = Apdu::ConfirmedRequest {
            segmented: false,
            more_follows: false,
            segmented_response_accepted: false,
            max_segments: MaxSegments::Unspecified,
            max_response_size: MaxApduSize::Up1476,
            invoke_id,
            sequence_number: None,
            proposed_window_size: None,
            service_choice,
            service_data,
        }
        .encode();
        wrap_unicast_npdu(&apdu).unwrap()
    }

    #[tokio::test]
    async fn handle_datagram_serves_whois_rp_rpm_and_errors_over_udp() {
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
        let devices = build_device_registry(&sim.devices);
        let target_dev = devices[0].device_id;
        let sim_arc = Arc::new(Mutex::new(sim));
        let metrics = Arc::new(AppMetrics::new());
        let app_log = Some(Arc::new(AppLog::new()));

        let server_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client_addr = client_sock.local_addr().unwrap();
        let mut recv_buf = [0u8; 2048];

        // 1. Ranged Who-Is -> I-Am for single matched device
        let mut whois_data = Vec::new();
        WhoIsRequest::for_device(target_dev).encode(&mut whois_data).unwrap();
        let mut whois_apdu = vec![0x10, UnconfirmedServiceChoice::WhoIs as u8];
        whois_apdu.extend_from_slice(&whois_data);
        let whois_frame = wrap_unicast_npdu(&whois_apdu).unwrap();
        handle_datagram(&server_sock, &whois_frame, client_addr, &sim_arc, &devices, &metrics, &app_log).await;
        let (n, _) = client_sock.recv_from(&mut recv_buf).await.unwrap();
        assert!(matches!(
            Apdu::decode(&extract_apdu(&recv_buf[..n]).unwrap()).unwrap(),
            Apdu::UnconfirmedRequest { service_choice: UnconfirmedServiceChoice::IAm, .. }
        ));
        assert_eq!(metrics.who_is_count(), 1);

        // 2. Confirmed ReadProperty -> ComplexAck
        let mut rp_data = Vec::new();
        ReadPropertyRequest::new(
            ObjectIdentifier::new(ObjectType::Device, target_dev),
            PropertyIdentifier::ObjectName,
        )
        .encode(&mut rp_data)
        .unwrap();
        let rp_frame = confirmed_frame(7, ConfirmedServiceChoice::ReadProperty, rp_data);
        handle_datagram(&server_sock, &rp_frame, client_addr, &sim_arc, &devices, &metrics, &app_log).await;
        let (n, _) = client_sock.recv_from(&mut recv_buf).await.unwrap();
        let Apdu::ComplexAck { invoke_id: 7, service_choice: ConfirmedServiceChoice::ReadProperty, service_data, .. } =
            Apdu::decode(&extract_apdu(&recv_buf[..n]).unwrap()).unwrap()
        else {
            panic!("expected ReadProperty ComplexAck");
        };
        assert_eq!(ReadPropertyResponse::decode(&service_data).unwrap().object_identifier.instance, target_dev);
        assert_eq!(metrics.read_property_count(), 1);

        // 3. Confirmed ReadPropertyMultiple -> ComplexAck
        let mut rpm_data = BytesMut::new();
        ReadPropertyMultipleRequest {
            list_of_read_access_specs: vec![ReadAccessSpecification {
                object_identifier: bacnet_types::primitives::ObjectIdentifier::new(
                    bacnet_types::enums::ObjectType::DEVICE,
                    target_dev,
                )
                .unwrap(),
                list_of_property_references: vec![PropertyReference {
                    property_identifier: bacnet_types::enums::PropertyIdentifier::OBJECT_NAME,
                    property_array_index: None,
                }],
            }],
        }
        .encode(&mut rpm_data);
        let rpm_frame = confirmed_frame(8, ConfirmedServiceChoice::ReadPropertyMultiple, rpm_data.to_vec());
        handle_datagram(&server_sock, &rpm_frame, client_addr, &sim_arc, &devices, &metrics, &app_log).await;
        let (n, _) = client_sock.recv_from(&mut recv_buf).await.unwrap();
        let Apdu::ComplexAck { invoke_id: 8, service_choice: ConfirmedServiceChoice::ReadPropertyMultiple, service_data, .. } =
            Apdu::decode(&extract_apdu(&recv_buf[..n]).unwrap()).unwrap()
        else {
            panic!("expected RPM ComplexAck");
        };
        assert_eq!(ReadPropertyMultipleACK::decode(&service_data).unwrap().list_of_read_access_results.len(), 1);
        assert_eq!(metrics.read_property_multiple_count(), 1);

        // 4. Unsupported confirmed service -> Error PDU
        let unsupported_frame = confirmed_frame(9, ConfirmedServiceChoice::WriteProperty, vec![]);
        handle_datagram(&server_sock, &unsupported_frame, client_addr, &sim_arc, &devices, &metrics, &app_log).await;
        let (n, _) = client_sock.recv_from(&mut recv_buf).await.unwrap();
        assert!(matches!(
            Apdu::decode(&extract_apdu(&recv_buf[..n]).unwrap()).unwrap(),
            Apdu::Error { invoke_id: 9, service_choice: ConfirmedServiceChoice::WriteProperty, error_class: 0, error_code: 31 }
        ));

        // 5. Invalid frames are silently ignored
        handle_datagram(&server_sock, &[0x00, 0x01], client_addr, &sim_arc, &devices, &metrics, &app_log).await;
        assert!(app_log.as_ref().unwrap().lines().len() >= 2);
    }
}
