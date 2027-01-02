use crate::{DriverStatus, FrameSource, Interval, RuntimeStatus, queue::Receiver};
use std::io::{self, ErrorKind};

pub(crate) const CAPACITY: usize = 512;
pub(crate) const HEADER: usize = 20;
pub(crate) const SAMPLE: usize = 8;
pub(crate) const COMMAND: usize = 8;
pub(crate) const BUFFER: usize = HEADER + CAPACITY * SAMPLE;
const SDK: u32 = u32::from_le_bytes(*b"FPP2");
const SDK_FRAME_GENERATION: u32 = u32::from_le_bytes(*b"FPF2");
const ADDON: u32 = u32::from_le_bytes(*b"FPA2");
const GRAPHICS: u32 = u32::from_le_bytes(*b"FPG2");
const DX11: u32 = u32::from_le_bytes(*b"FP11");
const DX12: u32 = u32::from_le_bytes(*b"FP12");
const RUNTIME: u32 = u32::from_le_bytes(*b"FPR2");

impl DriverStatus {
    // A single atomic publication prevents mixed API and multiplier updates.
    // SDK reports occupy 0..=8, which never has a renderer identifier.
    pub(crate) fn pack(self) -> u32 {
        if !matches!(self.api, 11 | 12) || self.multiplier > 8 {
            return 0;
        }
        (self.api << 8)
            | (self.multiplier << 3)
            | (u32::from(self.dynamic) << 2)
            | (u32::from(self.low_latency) << 1)
            | u32::from(self.game_sleep)
    }

    fn unpack(value: u32, source: FrameSource) -> Option<Self> {
        use FrameSource::*;
        let api = value >> 8;
        let multiplier = (value >> 3) & 15;
        if multiplier > 8
            || !matches!(
                (api, source),
                (11, Direct3D11 | Direct3D11Dll)
                    | (12, Direct3D12 | Direct3D12Dll)
                    | (11 | 12, DxgiInjection | DxgiProxy)
            )
        {
            return None;
        }
        Some(Self {
            api,
            multiplier,
            dynamic: value & 4 != 0,
            low_latency: value & 2 != 0,
            game_sleep: value & 1 != 0,
        })
    }
}

pub(crate) fn valid(rate: u32) -> bool {
    rate == 0 || (10_000..=1_000_000).contains(&rate)
}

fn read(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn write(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Startup uses a separate, fixed-size message with no reply or payload.
/// The last three words are reserved and must remain zero.
pub(crate) fn runtime_header(code: u32) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    write(&mut header, 0, RUNTIME);
    write(&mut header, 4, code);
    header
}

pub(crate) fn runtime_status(header: &[u8; HEADER]) -> Option<RuntimeStatus> {
    if read(header, 0) != RUNTIME || header[8..].iter().any(|&byte| byte != 0) {
        return None;
    }
    match read(header, 4) {
        1 => Some(RuntimeStatus::Starting),
        2 => Some(RuntimeStatus::WaitingForFrames),
        3 => Some(RuntimeStatus::NoRenderer),
        4 => Some(RuntimeStatus::AddonDeclined),
        5 => Some(RuntimeStatus::NonBlocking),
        6 => Some(RuntimeStatus::LimiterUnavailable),
        7 => Some(RuntimeStatus::DxgiUnavailable),
        8 => Some(RuntimeStatus::DxgiSurfaceUnavailable),
        9 => Some(RuntimeStatus::DxgiIncompatible),
        _ => None,
    }
}

pub(crate) fn command(request: u32) -> [u8; COMMAND] {
    let mut bytes = [0; COMMAND];
    write(&mut bytes, 0, SDK);
    write(&mut bytes, 4, request);
    bytes
}

pub(crate) fn parse_command(bytes: &[u8; COMMAND]) -> io::Result<u32> {
    let rate = read(bytes, 4);
    if read(bytes, 0) != SDK || !valid(rate) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(rate)
}

/// Incoming packets contain only fixed-width little-endian integers. In the
/// add-on format the SDK ceiling field is replaced by a known graphics API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) source: FrameSource,
    pub(crate) ceiling: u32,
    pub(crate) multiplier: u32,
    pub(crate) driver: Option<DriverStatus>,
    pub(crate) acknowledged: u32,
    pub(crate) count: usize,
    pub(crate) dropped: u32,
}

pub(crate) fn prepare(
    buffer: &mut [u8; BUFFER],
    samples: &mut Receiver,
    source: FrameSource,
    ceiling: u32,
    multiplier: u32,
    (acknowledged, generation): (u32, u32),
) -> usize {
    let (tag, field) = if let Some(status) = DriverStatus::unpack(multiplier, source) {
        // 5 bits for the source, 7 for the observation, 20 for milli-FPS.
        (
            if status.api == 11 { DX11 } else { DX12 },
            ((source as u32) << 27) | ((multiplier & 127) << 20) | ceiling,
        )
    } else if let Some(api) = source.graphics_api() {
        // The maximum ceiling fits in 20 bits. The top byte carries the API.
        (GRAPHICS, (api << 24) | ceiling)
    } else if source == FrameSource::Sdk && (1..=8).contains(&multiplier) {
        // Preserve FPP2 byte-for-byte for callers that have no FG data.
        (SDK_FRAME_GENERATION, (multiplier << 24) | ceiling)
    } else if source == FrameSource::Sdk {
        (SDK, ceiling)
    } else {
        (ADDON, source as u32)
    };
    write(buffer, 0, tag);
    write(buffer, 4, field);
    write(buffer, 8, acknowledged);
    let mut end = HEADER;
    // Limit the number of pops too, even if a producer is concurrently
    // filling the queue with intervals from a superseded command.
    for _ in 0..CAPACITY {
        let Some((sample_generation, sample)) = samples.pop() else {
            break;
        };
        if sample_generation == generation {
            write(buffer, end, sample.duration_us);
            write(buffer, end + 4, sample.wait_us);
            end += SAMPLE;
        }
    }
    write(buffer, 12, ((end - HEADER) / SAMPLE) as u32);
    write(buffer, 16, samples.take_drops(generation));
    end
}

impl Report {
    pub(crate) fn decode(header: &[u8; HEADER], expected: u32) -> io::Result<Self> {
        let field = read(header, 4);
        let mut multiplier = 0;
        let mut driver = None;
        let (source, ceiling) = match read(header, 0) {
            tag @ (DX11 | DX12) if valid(field & 0x000f_ffff) => {
                let api = if tag == DX11 { 11 } else { 12 };
                let ceiling = field & 0x000f_ffff;
                let source = match field >> 27 {
                    11 if ceiling == 0 => FrameSource::Direct3D11,
                    12 if ceiling == 0 => FrameSource::Direct3D12,
                    21 => FrameSource::Direct3D11Dll,
                    22 => FrameSource::Direct3D12Dll,
                    26 if ceiling == 0 => FrameSource::DxgiProxy,
                    27 if ceiling == 0 => FrameSource::DxgiInjection,
                    _ => return Err(ErrorKind::InvalidData.into()),
                };
                let value = (api << 8) | ((field >> 20) & 127);
                driver = Some(DriverStatus::unpack(value, source).ok_or(ErrorKind::InvalidData)?);
                (source, ceiling)
            }
            SDK if valid(field) => (FrameSource::Sdk, field),
            SDK_FRAME_GENERATION
                if valid(field & 0x00ff_ffff) && (1..=8).contains(&(field >> 24)) =>
            {
                multiplier = field >> 24;
                (FrameSource::Sdk, field & 0x00ff_ffff)
            }
            GRAPHICS if valid(field & 0x00ff_ffff) => (
                FrameSource::graphics_dll(field >> 24).ok_or(ErrorKind::InvalidData)?,
                field & 0x00ff_ffff,
            ),
            ADDON => (
                match field {
                    9 => FrameSource::Direct3D9,
                    10 => FrameSource::Direct3D10,
                    11 => FrameSource::Direct3D11,
                    12 => FrameSource::Direct3D12,
                    13 => FrameSource::OpenGL,
                    14 => FrameSource::Vulkan,
                    15 => FrameSource::VulkanLayer,
                    24 => FrameSource::GodotD3D12,
                    25 => FrameSource::GodotOpenGl,
                    26 => FrameSource::DxgiProxy,
                    27 => FrameSource::DxgiInjection,
                    28 => FrameSource::D3d8Injection,
                    29 => FrameSource::D3d9Injection,
                    30 => FrameSource::OpenGlInjection,
                    31 => FrameSource::DirectDrawInjection,
                    _ => return Err(ErrorKind::InvalidData.into()),
                },
                0,
            ),
            _ => return Err(ErrorKind::InvalidData.into()),
        };
        let acknowledged = read(header, 8);
        let count = read(header, 12) as usize;
        if !valid(acknowledged) || acknowledged != expected || count > CAPACITY {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(Self {
            source,
            ceiling,
            multiplier,
            driver,
            acknowledged,
            count,
            dropped: read(header, 16),
        })
    }

    pub(crate) fn decode_samples<'a>(
        &self,
        bytes: &[u8],
        out: &'a mut [Interval; CAPACITY],
    ) -> io::Result<&'a [Interval]> {
        if bytes.len() != self.count * SAMPLE {
            return Err(ErrorKind::InvalidData.into());
        }
        for (slot, pair) in out.iter_mut().zip(bytes.as_chunks::<SAMPLE>().0) {
            let duration_us = read(pair, 0);
            let wait_us = read(pair, 4);
            if duration_us == 0
                || wait_us > duration_us
                || (self.ceiling == 0 && self.acknowledged == 0 && wait_us != 0)
            {
                return Err(ErrorKind::InvalidData.into());
            }
            *slot = Interval {
                duration_us,
                wait_us,
            };
        }
        Ok(&out[..self.count])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue;

    #[test]
    fn runtime_status_is_disjoint_from_frame_reports() {
        for status in [
            RuntimeStatus::Starting,
            RuntimeStatus::WaitingForFrames,
            RuntimeStatus::NoRenderer,
            RuntimeStatus::AddonDeclined,
            RuntimeStatus::NonBlocking,
            RuntimeStatus::LimiterUnavailable,
            RuntimeStatus::DxgiUnavailable,
            RuntimeStatus::DxgiSurfaceUnavailable,
            RuntimeStatus::DxgiIncompatible,
        ] {
            let header = runtime_header(status as u32);
            assert_eq!(runtime_status(&header), Some(status));
            assert!(Report::decode(&header, 0).is_err());
        }
        for code in [0, 10, 257, u32::MAX] {
            assert_eq!(runtime_status(&runtime_header(code)), None);
        }
        for i in 8..HEADER {
            let mut header = runtime_header(1);
            header[i] = 1;
            assert_eq!(runtime_status(&header), None);
            assert!(Report::decode(&header, 0).is_err());
        }
        let mut sdk = [0; HEADER];
        write(&mut sdk, 0, SDK);
        assert_eq!(runtime_status(&sdk), None);
        assert!(Report::decode(&sdk, 0).is_ok());
    }

    #[test]
    fn driver_packets_preserve_identity_rates_and_flags() {
        let (_, mut rx) = queue::channel();
        let mut packet = [0; BUFFER];
        for api in [11, 12] {
            for source in [
                FrameSource::DxgiProxy,
                FrameSource::DxgiInjection,
                FrameSource::graphics_dll(api).unwrap(),
                if api == 11 {
                    FrameSource::Direct3D11
                } else {
                    FrameSource::Direct3D12
                },
            ] {
                let ceiling = if source.graphics_api().is_some() {
                    1_000_000
                } else {
                    0
                };
                for multiplier in 0..=8 {
                    let driver = DriverStatus {
                        api,
                        multiplier,
                        dynamic: multiplier >= 3,
                        low_latency: true,
                        game_sleep: multiplier == 2,
                    };
                    prepare(
                        &mut packet,
                        &mut rx,
                        source,
                        ceiling,
                        driver.pack(),
                        (60_000, 1),
                    );
                    let report =
                        Report::decode(packet[..HEADER].try_into().unwrap(), 60_000).unwrap();
                    assert_eq!(
                        (
                            report.source,
                            report.ceiling,
                            report.driver,
                            report.multiplier
                        ),
                        (source, ceiling, Some(driver), 0)
                    );
                }
            }
        }
        let mut header = [0; HEADER];
        write(&mut header, 0, DX11);
        for (source, multiplier, ceiling) in [
            (0, 2, 0),
            (10, 1, 0),
            (12, 0, 0),
            (22, 3, 0),
            (21, 9, 0),
            (21, 1, 1),
            (21, 2, 1_000_001),
            (26, 2, 10_000),
        ] {
            write(
                &mut header,
                4,
                (source << 27) | (multiplier << 23) | ceiling,
            );
            assert!(Report::decode(&header, 0).is_err());
        }
    }

    #[test]
    fn only_report_overflows_for_the_acknowledged_command() {
        let frame = Interval {
            duration_us: 500,
            wait_us: 0,
        };
        for (command, new_drops, expected) in [
            ((0, 1), 0, (CAPACITY, 1)),
            ((60_000, 2), 0, (0, 0)),
            ((60_000, 2), 2, (0, 2)),
            ((0, 3), 0, (0, 0)), // Same rate after reconnect.
        ] {
            let (tx, mut rx) = queue::channel();
            for _ in 0..=CAPACITY {
                tx.push(1, frame);
            }
            for _ in 0..new_drops {
                tx.push(command.1, frame);
            }
            let mut packet = [0; BUFFER];
            prepare(&mut packet, &mut rx, FrameSource::Sdk, 0, 0, command);
            let report = Report::decode(packet[..HEADER].try_into().unwrap(), command.0).unwrap();
            assert_eq!((report.count, report.dropped), expected);
        }
    }

    #[test]
    fn exact_bytes_for_legacy_v2_clients() {
        let (tx, mut rx) = queue::channel();
        let mut packet = [0; BUFFER];
        tx.push(
            1,
            Interval {
                duration_us: 16_667,
                wait_us: 5000,
            },
        );
        let n = prepare(
            &mut packet,
            &mut rx,
            FrameSource::Sdk,
            144_000,
            0,
            (60_000, 1),
        );
        assert_eq!(
            &packet[..n],
            b"FPP2\x80\x32\x02\0\x60\xea\0\0\x01\0\0\0\0\0\0\0\x1b\x41\0\0\x88\x13\0\0"
        );
        let n = prepare(&mut packet, &mut rx, FrameSource::Vulkan, 0, 0, (0, 2));
        assert_eq!(&packet[..n], b"FPA2\x0e\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
    }

    #[test]
    fn binary_compatibility_with_sdk_and_addons() {
        let (tx, mut rx) = queue::channel();
        let mut packet = [0; BUFFER];
        let mut decoded = [Interval::default(); CAPACITY];
        for source in [
            FrameSource::Sdk,
            FrameSource::Direct3D9,
            FrameSource::Direct3D10,
            FrameSource::Direct3D11,
            FrameSource::Direct3D12,
            FrameSource::OpenGL,
            FrameSource::Vulkan,
            FrameSource::VulkanLayer,
            FrameSource::GodotD3D12,
            FrameSource::GodotOpenGl,
            FrameSource::DxgiProxy,
            FrameSource::DxgiInjection,
            FrameSource::D3d8Injection,
            FrameSource::D3d9Injection,
            FrameSource::OpenGlInjection,
            FrameSource::DirectDrawInjection,
        ] {
            let ceiling = if source == FrameSource::Sdk {
                144_000
            } else {
                0
            };
            let frame = Interval {
                duration_us: 16_667,
                wait_us: 13_500,
            };
            tx.push(0, frame);
            tx.push(1, frame);
            let size = prepare(&mut packet, &mut rx, source, ceiling, 0, (60_000, 1));
            assert_eq!(size, 28);
            assert_eq!(&packet[..4], if ceiling == 0 { b"FPA2" } else { b"FPP2" });
            let report = Report::decode(packet[..HEADER].try_into().unwrap(), 60_000).unwrap();
            assert_eq!(report.source, source);
            assert_eq!(report.ceiling, ceiling);
            assert_eq!(report.count, 1);
            assert_eq!(report.dropped, 0);
            assert_eq!(
                report
                    .decode_samples(&packet[HEADER..size], &mut decoded)
                    .unwrap(),
                &[frame]
            );
        }
        assert_eq!(command(60_000), *b"FPP2\x60\xEA\0\0");
        assert_eq!(parse_command(&command(60_000)).unwrap(), 60_000);
        assert_eq!(parse_command(&command(0)).unwrap(), 0);
        assert!(parse_command(&command(1)).is_err());
        assert!(parse_command(&[0; COMMAND]).is_err());
    }

    #[test]
    fn graphics_packets_preserve_api_and_local_ceiling() {
        let (_, mut rx) = queue::channel();
        let mut packet = [0; BUFFER];
        for api in 9..=13 {
            let source = FrameSource::graphics_dll(api).unwrap();
            for ceiling in [0, 10_000, 144_000, 1_000_000] {
                prepare(&mut packet, &mut rx, source, ceiling, 0, (0, 1));
                assert_eq!(&packet[..4], b"FPG2");
                assert_eq!(packet[7], api as u8);
                let report = Report::decode(packet[..HEADER].try_into().unwrap(), 0).unwrap();
                assert_eq!((report.source, report.ceiling), (source, ceiling));
            }
        }
        let mut h = [0; HEADER];
        write(&mut h, 0, GRAPHICS);
        for invalid in [
            0,
            8 << 24,
            14 << 24,
            (12 << 24) | 9999,
            (13 << 24) | 1_000_001,
        ] {
            write(&mut h, 4, invalid);
            assert!(Report::decode(&h, 0).is_err());
        }
    }

    #[test]
    fn generated_frames_use_a_validated_sdk_extension() {
        let (_, mut rx) = queue::channel();
        let mut packet = [0; BUFFER];
        for multiplier in 1..=8 {
            prepare(
                &mut packet,
                &mut rx,
                FrameSource::Sdk,
                144_000,
                multiplier,
                (59_940, 1),
            );
            assert_eq!(&packet[..4], b"FPF2");
            let report = Report::decode(packet[..HEADER].try_into().unwrap(), 59_940).unwrap();
            assert_eq!(
                (report.source, report.ceiling, report.multiplier),
                (FrameSource::Sdk, 144_000, multiplier)
            );
        }
        for invalid in [0, 9 << 24, (1 << 24) | 9999, (8 << 24) | 1_000_001] {
            write(&mut packet, 4, invalid);
            assert!(Report::decode(packet[..HEADER].try_into().unwrap(), 59_940).is_err());
        }
    }

    #[test]
    fn rejects_inconsistent_headers_and_payloads() {
        let mut h = [0u8; HEADER];
        assert!(Report::decode(&h, 0).is_err());
        write(&mut h, 0, ADDON);
        for bad in [0, 8, 16, 20_000, u32::MAX] {
            write(&mut h, 4, bad);
            assert!(Report::decode(&h, 0).is_err());
        }
        write(&mut h, 0, SDK);
        for invalid in [1, 9999, 1_000_001] {
            write(&mut h, 4, invalid);
            assert!(Report::decode(&h, 0).is_err());
        }
        write(&mut h, 4, 0);
        assert!(Report::decode(&h, 60_000).is_err());
        write(&mut h, 12, 513);
        assert!(Report::decode(&h, 0).is_err());
        write(&mut h, 12, 1);
        let report = Report::decode(&h, 0).unwrap();
        let mut samples = [Interval::default(); CAPACITY];
        let mut payload = [0; SAMPLE];
        assert!(report.decode_samples(&payload[1..], &mut samples).is_err());
        assert!(report.decode_samples(&payload, &mut samples).is_err());
        write(&mut payload, 0, 1000);
        write(&mut payload, 4, 1001);
        assert!(report.decode_samples(&payload, &mut samples).is_err());
        write(&mut payload, 4, 1);
        assert!(report.decode_samples(&payload, &mut samples).is_err());
        write(&mut payload, 4, 0);
        assert!(report.decode_samples(&payload, &mut samples).is_ok());
    }
}
