//! Unit tests for the audio owner's PCM queue and reference buffer; a child module so it reaches private items.

use super::*;

#[test]
fn queue_bounds_and_rejects_partial_packets() {
    let mut queue = PcmQueue::new(8, 2, 48_000);
    assert!(queue.push_interleaved(&[0.0; 10]).is_err());
    assert!(queue.push_interleaved(&[0.0; 3]).is_err());
    assert!(queue.push_interleaved(&[0.0; 8]).is_ok());
    assert!(queue.push_interleaved(&[0.0; 2]).is_err());
}

#[test]
fn stereo_source_to_mono_device_mixes_both_channels() {
    let mut queue = PcmQueue::new(8, 2, 48_000);
    queue
        .push_interleaved(&[0.0, 1.0, 1.0, 0.0, 0.0, -1.0, -1.0, 0.0])
        .unwrap();
    let mut frame = [0.0_f32; 1];
    assert!(queue.next_frame(48_000, &mut frame));
    assert_eq!(frame, [0.5]);
    assert!(queue.next_frame(48_000, &mut frame));
    assert_eq!(frame, [0.5]);
    queue.clear();
    assert!(!queue.next_frame(48_000, &mut frame));
    assert_eq!(frame, [0.0]);
}

#[test]
fn mono_source_to_stereo_device_duplicates_the_channel() {
    let mut queue = PcmQueue::new(8, 1, 48_000);
    queue.push_interleaved(&[0.25, 0.5]).unwrap();
    let mut frame = [0.0_f32; 2];
    assert!(queue.next_frame(48_000, &mut frame));
    assert_eq!(frame, [0.25, 0.25]);
}

#[test]
fn queue_resamples_with_linear_interpolation() {
    let mut queue = PcmQueue::new(8, 1, 48_000);
    queue.push_interleaved(&[0.0, 1.0]).unwrap();
    let mut frame = [0.0_f32; 1];
    assert!(queue.next_frame(96_000, &mut frame));
    assert_eq!(frame, [0.0]);
    assert!(queue.next_frame(96_000, &mut frame));
    assert_eq!(frame, [0.5]);
    assert!(queue.next_frame(96_000, &mut frame));
    assert_eq!(frame, [1.0]);
}

#[test]
fn rendered_reference_is_bounded_and_unit_mono() {
    let mut reference = ReferenceBuffer::new(3, 48_000);
    for sample in [0.0, 0.25, 0.5, 0.75, 1.0] {
        reference.push(sample);
    }
    let snapshot = reference.snapshot();
    assert_eq!(snapshot.sample_rate_hz, 48_000);
    assert_eq!(snapshot.samples, vec![0.5, 0.75, 1.0]);
    assert_eq!(snapshot.next_sequence, 5);
}

#[test]
fn latency_is_reported_as_whole_milliseconds() {
    assert_eq!(
        latency_milliseconds(Duration::from_millis(12), Duration::from_millis(3)),
        15
    );
    assert_eq!(latency_milliseconds(Duration::ZERO, Duration::ZERO), 0);
}

#[test]
fn downsampling_pops_several_source_frames_per_device_frame() {
    // 40 kHz into 16 kHz steps 2.5 source frames per device frame, so one advance pops two or three frames.
    let mut queue = PcmQueue::new(8, 1, 40_000);
    // Squares, not a ramp: a queue that popped one frame per advance would land on different values.
    queue
        .push_interleaved(&[0.0, 1.0, 4.0, 9.0, 16.0, 25.0])
        .unwrap();
    let mut frame = [0.0_f32; 1];
    for expected in [0.0, 6.5, 25.0] {
        assert!(queue.next_frame(16_000, &mut frame));
        assert_eq!(frame, [expected]);
    }
    // The last advance ran past the queued audio: it is drained and the phase restarts for the next packet.
    assert!(queue.is_empty());
    assert!(!queue.next_frame(16_000, &mut frame));
    queue.push_interleaved(&[7.0, 8.0]).unwrap();
    assert!(queue.next_frame(16_000, &mut frame));
    assert_eq!(frame, [7.0]);
}
