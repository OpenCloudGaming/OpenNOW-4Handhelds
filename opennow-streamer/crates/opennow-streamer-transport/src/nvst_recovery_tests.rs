use super::*;

#[test]
fn multiple_reorder_gaps_do_not_revalidate_post_gap_references() {
    for fec in [false, true] {
        let mut config = config();
        config.reorder_window_packets = DEFAULT_REORDER_WINDOW;
        let crypto = test_srtp(&config);
        let mut receiver = NvstVideoReceiver::new(config);
        let now = Instant::now();
        let sequences = if fec {
            [0, 4, 2055, 2057]
        } else {
            [0, 2, 1028, 1029]
        };
        let mut result = Vec::new();
        for (index, (sequence, frame, keyframe)) in sequences
            .into_iter()
            .zip([0, 2, 100, 101])
            .zip([true, true, false, false])
            .map(|((sequence, frame), keyframe)| (sequence, frame, keyframe))
            .enumerate()
        {
            let plaintext = if fec {
                reference_fec_block(sequence, frame, 1, 100, keyframe).remove(0)
            } else {
                build_plaintext_rtp(
                    sequence,
                    FLAG_SOF | FLAG_EOF | FLAG_CONTAINS_PIC_DATA,
                    frame,
                    &[0, 0, 0, 1, if keyframe { 0x65 } else { 0x61 }, 0x88],
                )
            };
            let at = if index == 3 {
                now + MJOLNIR_REORDER_DEQUEUE_TIMEOUT + Duration::from_millis(1)
            } else {
                now
            };
            let events =
                receiver.process_datagram(peer(), &protect_for_test(&crypto, plaintext, 0), at);
            if index == 3 {
                result = events;
            }
        }
        assert!(matches!(
            result.first(),
            Some(NvstReceiveEvent::RecoveryNeeded(
                NvstRecovery::PacketGap { .. }
            ))
        ));
        let frames: Vec<_> = result
            .into_iter()
            .filter_map(|event| match event {
                NvstReceiveEvent::Frame(frame) => {
                    Some((frame.frame_index, frame.keyframe, frame.contiguous))
                }
                _ => None,
            })
            .collect();
        // The FEC queue reports each gap separately, so the keyframe between them is delivered.
        let between_gaps: &[(u32, bool, bool)] = if fec { &[(2, true, false)] } else { &[] };
        assert_eq!(
            frames,
            [between_gaps, &[(100, false, false), (101, false, true)]].concat(),
            "fec={fec}"
        );
        assert!(receiver.config.feedback.keyframe_request_pending());
    }
}

fn reference_fec_block(
    base: u16,
    frame: u32,
    count: usize,
    percent: u32,
    keyframe: bool,
) -> Vec<Vec<u8>> {
    const NANORS_INVERSE: [u8; 256] = [
        0, 1, 142, 244, 71, 167, 122, 186, 173, 157, 221, 152, 61, 170, 93, 150, 216, 114, 192, 88,
        224, 62, 76, 102, 144, 222, 85, 128, 160, 131, 75, 42, 108, 237, 57, 81, 96, 86, 44, 138,
        112, 208, 31, 74, 38, 139, 51, 110, 72, 137, 111, 46, 164, 195, 64, 94, 80, 34, 207, 169,
        171, 12, 21, 225, 54, 95, 248, 213, 146, 78, 166, 4, 48, 136, 43, 30, 22, 103, 69, 147, 56,
        35, 104, 140, 129, 26, 37, 97, 19, 193, 203, 99, 151, 14, 55, 65, 36, 87, 202, 91, 185,
        196, 23, 77, 82, 141, 239, 179, 32, 236, 47, 50, 40, 209, 17, 217, 233, 251, 218, 121, 219,
        119, 6, 187, 132, 205, 254, 252, 27, 84, 161, 29, 124, 204, 228, 176, 73, 49, 39, 45, 83,
        105, 2, 245, 24, 223, 68, 79, 155, 188, 15, 92, 11, 220, 189, 148, 172, 9, 199, 162, 28,
        130, 159, 198, 52, 194, 70, 5, 206, 59, 13, 60, 156, 8, 190, 183, 135, 229, 238, 107, 235,
        242, 191, 175, 197, 100, 7, 123, 149, 154, 174, 182, 18, 89, 165, 53, 101, 184, 163, 158,
        210, 247, 98, 90, 133, 125, 168, 58, 41, 113, 200, 246, 249, 67, 215, 214, 16, 115, 118,
        120, 153, 10, 25, 145, 20, 63, 230, 240, 134, 177, 226, 241, 250, 116, 243, 180, 109, 33,
        178, 106, 227, 231, 181, 234, 3, 143, 211, 201, 66, 212, 232, 117, 127, 255, 126, 253,
    ];
    let parity_count = (count * percent as usize).div_ceil(100);
    let mut packets = Vec::new();
    for index in 0..count {
        let mut payload = vec![0x55; 1264];
        let mut flags = FLAG_CONTAINS_PIC_DATA;
        if index == 0 {
            flags |= FLAG_SOF;
            payload[..5].copy_from_slice(&[0, 0, 0, 1, if keyframe { 0x65 } else { 0x61 }]);
        }
        if index == count - 1 {
            flags |= FLAG_EOF;
        }
        let mut packet = build_plaintext_rtp(base + index as u16, flags, frame, &payload);
        let fec_word = (percent << 4) | ((index as u32) << 12) | ((count as u32) << 22);
        packet[28..32].copy_from_slice(&fec_word.to_le_bytes());
        packets.push(packet);
    }
    for parity_index in 0..parity_count {
        let mut parity = vec![0; 1296];
        for (data_index, data) in packets[..count].iter().enumerate() {
            let coefficient = NANORS_INVERSE[(parity_count + data_index) ^ parity_index];
            for (target, source) in parity.iter_mut().zip(data) {
                let mut value = *source;
                let mut multiplier = coefficient;
                while multiplier != 0 {
                    if multiplier & 1 != 0 {
                        *target ^= value;
                    }
                    let high_bit = value & 0x80 != 0;
                    value <<= 1;
                    if high_bit {
                        value ^= 0x1d;
                    }
                    multiplier >>= 1;
                }
            }
        }
        parity[..16].copy_from_slice(&packets[0][..16]);
        parity[2..4].copy_from_slice(&(base + (count + parity_index) as u16).to_be_bytes());
        parity[20..24].copy_from_slice(&frame.to_le_bytes());
        parity[27] = 0;
        let fec_word =
            (percent << 4) | (((count + parity_index) as u32) << 12) | ((count as u32) << 22);
        parity[28..32].copy_from_slice(&fec_word.to_le_bytes());
        packets.push(parity);
    }
    packets
}

#[test]
fn recovered_sof_is_delivered_as_data_before_its_late_original() {
    for (count, percent) in [(1, 200), (2, 100), (3, 66), (100, 20)] {
        let mut config = config();
        config.max_access_unit_bytes = DEFAULT_MAX_ACCESS_UNIT_BYTES;
        let feedback = config.feedback();
        let crypto = test_srtp(&config);
        let mut receiver = NvstVideoReceiver::new(config);
        let mut frames = Vec::new();
        let initial = reference_fec_block(10, 5, 1, 200, true);
        let reference = reference_fec_block(13, 6, count, percent, false);
        let expected_reference = reference[..count]
            .iter()
            .flat_map(|packet| packet[32..].iter().copied())
            .collect::<Vec<_>>();
        let successor = reference_fec_block(13 + reference.len() as u16, 7, 1, 200, false);
        let reordered_reference = reference[1..=count]
            .iter()
            .chain(std::iter::once(&reference[0]))
            .chain(reference[count + 1..].iter());
        for packet in initial.iter().chain(reordered_reference).chain(&successor) {
            let encrypted = protect_for_test(&crypto, packet.clone(), 0);
            for event in receiver.process_datagram(peer(), &encrypted, Instant::now()) {
                let NvstReceiveEvent::Frame(frame) = event else {
                    panic!("unexpected {count}-data FEC event: {event:?}");
                };
                assert!(frame.contiguous);
                frames.push(frame);
            }
        }
        assert_eq!(
            frames
                .iter()
                .map(|frame| frame.frame_index)
                .collect::<Vec<_>>(),
            [5, 6, 7]
        );
        assert_eq!(frames[1].bytes, expected_reference);
        assert_eq!(receiver.fec_repaired_packets, 1);
        assert!(!feedback.keyframe_request_pending());
        assert_eq!(feedback.network_metrics().unwrap().1, 0.0);
    }
}

#[test]
fn rejected_picture_requires_a_new_keyframe_and_marks_the_next_frame_discontinuous() {
    let mut oversized = vec![0x55; 4097];
    oversized[..5].copy_from_slice(&[0, 0, 0, 1, 0x61]);
    for (flags, payload, reason) in [
        (
            FLAG_SOF | FLAG_EOF,
            oversized,
            NvstDropReason::AccessUnitTooLarge { limit: 4096 },
        ),
        (
            FLAG_SOF | FLAG_EOF,
            vec![0x55; 20],
            NvstDropReason::MissingAnnexBStartCode,
        ),
        (
            FLAG_EOF,
            vec![0x55; 20],
            NvstDropReason::AwaitingStartOfFrame,
        ),
    ] {
        let config = config();
        let feedback = config.feedback();
        let crypto = test_srtp(&config);
        let mut receiver = NvstVideoReceiver::new(config);
        let initial = protect_for_test(
            &crypto,
            build_plaintext_rtp(10, FLAG_SOF | FLAG_EOF, 5, &[0, 0, 0, 1, 0x65]),
            0,
        );
        assert!(
            matches!(receiver.process_datagram(peer(), &initial, Instant::now()).as_slice(), [NvstReceiveEvent::Frame(frame)] if frame.keyframe)
        );
        let rejected = protect_for_test(&crypto, build_plaintext_rtp(11, flags, 6, &payload), 0);
        assert_eq!(
            receiver.process_datagram(peer(), &rejected, Instant::now()),
            [NvstReceiveEvent::Dropped(reason)]
        );
        assert!(receiver.assembler.current_frame.is_none());
        assert!(feedback.keyframe_request_pending());
        let successor = protect_for_test(
            &crypto,
            build_plaintext_rtp(12, FLAG_SOF | FLAG_EOF, 7, &[0, 0, 0, 1, 0x61]),
            0,
        );
        assert!(
            matches!(receiver.process_datagram(peer(), &successor, Instant::now()).as_slice(), [NvstReceiveEvent::Frame(frame)] if !frame.contiguous && !frame.keyframe)
        );
        assert!(feedback.keyframe_request_pending());
        assert_eq!(feedback.network_metrics().unwrap().1, 0.0);
        let recovery = protect_for_test(
            &crypto,
            build_plaintext_rtp(13, FLAG_SOF | FLAG_EOF, 8, &[0, 0, 0, 1, 0x65]),
            0,
        );
        assert!(
            matches!(receiver.process_datagram(peer(), &recovery, Instant::now()).as_slice(), [NvstReceiveEvent::Frame(frame)] if frame.keyframe)
        );
        assert!(!feedback.keyframe_request_pending());
    }
}

#[test]
fn authenticated_unsupported_parity_and_replays_do_not_invalidate_picture_data() {
    let config = config();
    let feedback = config.feedback();
    let crypto = test_srtp(&config);
    let mut receiver = NvstVideoReceiver::new(config);
    let first = protect_for_test(
        &crypto,
        build_plaintext_rtp(10, FLAG_SOF, 5, &[0, 0, 0, 1, 0x65]),
        0,
    );
    assert!(
        receiver
            .process_datagram(peer(), &first, Instant::now())
            .is_empty()
    );
    assert_eq!(
        receiver.process_datagram(peer(), &first, Instant::now()),
        [NvstReceiveEvent::Dropped(NvstDropReason::ReplayRejected)]
    );
    let mut parity = build_plaintext_rtp(11, FLAG_CONTAINS_PIC_DATA, 5, &[0x55]);
    parity[28..32].copy_from_slice(&((100_u32 << 4) | (2_u32 << 12) | (1_u32 << 22)).to_le_bytes());
    let parity = protect_for_test(&crypto, parity, 0);
    assert_eq!(
        receiver.process_datagram(peer(), &parity, Instant::now()),
        [NvstReceiveEvent::Dropped(NvstDropReason::Unsupported(
            NvstUnsupportedFeature::FecRepair
        ))]
    );
    assert_eq!(receiver.assembler.current_frame, Some(5));
    assert!(!feedback.keyframe_request_pending());
}

#[test]
fn conflicting_fec_layout_invalidates_only_discarded_picture_data() {
    for parity in [false, true] {
        let config = config();
        let feedback = config.feedback();
        let crypto = test_srtp(&config);
        let mut receiver = NvstVideoReceiver::new(config);
        let block = reference_fec_block(10, 5, 2, 100, false);
        let first = protect_for_test(&crypto, block[0].clone(), 0);
        assert!(
            receiver
                .process_datagram(peer(), &first, Instant::now())
                .is_empty()
        );
        let conflicting = reference_fec_block(10, 5, 3, 66, false);
        let packet = protect_for_test(&crypto, conflicting[if parity { 3 } else { 1 }].clone(), 0);
        assert_eq!(
            receiver.process_datagram(peer(), &packet, Instant::now()),
            [NvstReceiveEvent::Dropped(NvstDropReason::Unsupported(
                NvstUnsupportedFeature::FecRepair
            ))]
        );
        assert_eq!(feedback.keyframe_request_pending(), !parity);
        assert_eq!(receiver.next_frame_contiguous, parity);
    }
}

/// One frame as a single FEC block of two data packets; its parity packet (index `3 * frame
/// + 2`) is never sent, so a frame that loses a data packet cannot be reconstructed.
fn fec_frame_pair(frame: u32, keyframe: bool) -> [Vec<u8>; 2] {
    let nal = if keyframe { 0x65 } else { 0x41 };
    let header = [0_u8, 0, 0, 1, nal, 0x88];
    [(0_u16, FLAG_SOF, &header[..]), (1, FLAG_EOF, &[0x99])].map(|(shard, flag, media)| {
        let flags = flag | FLAG_CONTAINS_PIC_DATA;
        let mut packet = build_plaintext_rtp((frame * 3) as u16 + shard, flags, frame, media);
        let fec_word = (50_u32 << 4) | (u32::from(shard) << 12) | (2 << 22);
        packet[28..32].copy_from_slice(&fec_word.to_le_bytes());
        packet
    })
}

fn gaps(events: &[NvstReceiveEvent]) -> Vec<(u64, u64)> {
    events
        .iter()
        .filter_map(|event| match event {
            NvstReceiveEvent::RecoveryNeeded(NvstRecovery::PacketGap {
                first_missing_index,
                last_missing_index,
            }) => Some((*first_missing_index, *last_missing_index)),
            _ => None,
        })
        .collect()
}

#[test]
fn consecutive_damaged_frames_share_one_nack_window() {
    let ms = Duration::from_millis;
    let mut cfg = config();
    cfg.reorder_window_packets = DEFAULT_REORDER_WINDOW;
    let feedback = cfg.feedback();
    let crypto = test_srtp(&cfg);
    let mut receiver = NvstVideoReceiver::new(cfg);
    let origin = Instant::now();
    let push_pkt = |receiver: &mut NvstVideoReceiver, pkt: Vec<u8>, after: Duration| {
        receiver.process_datagram(peer(), &protect_for_test(&crypto, pkt, 0), origin + after)
    };
    let delivered = |events: Vec<NvstReceiveEvent>| -> Vec<(u32, bool, bool)> {
        events
            .into_iter()
            .filter_map(|event| match event {
                NvstReceiveEvent::Frame(frame) => {
                    Some((frame.frame_index, frame.keyframe, frame.contiguous))
                }
                _ => None,
            })
            .collect()
    };

    for (frame, keyframe) in [(1, true), (2, false)] {
        let [first, last] = fec_frame_pair(frame, keyframe);
        assert!(push_pkt(&mut receiver, first, ms(0)).is_empty());
        assert_eq!(
            delivered(push_pkt(&mut receiver, last, ms(0))),
            [(frame, keyframe, true)]
        );
    }
    // Frames 3, 4 and 5 each lose a packet. Each loss is evident when the next frame starts.
    for (frame, at) in [(3, ms(0)), (4, ms(1))] {
        let [first, _] = fec_frame_pair(frame, false);
        assert!(push_pkt(&mut receiver, first, at).is_empty());
    }
    assert_eq!(feedback.take_nack(origin + ms(1), None), Some((10, 10)));
    let [first5, _] = fec_frame_pair(5, false);
    assert!(push_pkt(&mut receiver, first5, ms(2)).is_empty());
    for pkt in fec_frame_pair(6, false) {
        assert!(push_pkt(&mut receiver, pkt, ms(3)).is_empty());
    }
    // The other two are requested at once, ahead of the retry for the first.
    let now = origin + ms(5);
    assert_eq!(feedback.take_nack(now, None), Some((13, 13)));
    assert_eq!(feedback.take_nack(now, None), Some((16, 16)));
    assert_eq!(feedback.take_nack(now, None), Some((10, 10)));

    assert_eq!(MJOLNIR_REORDER_DEQUEUE_TIMEOUT, ms(52));
    assert!(receiver.poll_recovery(origin + MJOLNIR_REORDER_DEQUEUE_TIMEOUT).is_empty());
    assert_eq!(
        gaps(&receiver.poll_recovery(origin + MJOLNIR_REORDER_DEQUEUE_TIMEOUT + ms(1))),
        [(10, 10)]
    );
    // Serial waits would hold frame 6 until 158 ms.
    let events = receiver.poll_recovery(origin + MJOLNIR_REORDER_DEQUEUE_TIMEOUT + ms(3));
    assert_eq!(gaps(&events), [(13, 13), (16, 16)]);
    assert_eq!(delivered(events), [(6, false, false)]);
    assert_eq!(receiver.packet_gap_recoveries, 3);
}

#[test]
fn giving_up_on_a_gap_keeps_the_requests_for_later_gaps() {
    let ms = Duration::from_millis;
    let mut cfg = config();
    cfg.reorder_window_packets = DEFAULT_REORDER_WINDOW;
    let feedback = cfg.feedback();
    let crypto = test_srtp(&cfg);
    let mut receiver = NvstVideoReceiver::new(cfg);
    let origin = Instant::now();
    let push_pkt = |receiver: &mut NvstVideoReceiver, pkt: Vec<u8>, after: Duration| {
        receiver.process_datagram(peer(), &protect_for_test(&crypto, pkt, 0), origin + after)
    };

    for pkt in fec_frame_pair(1, true) {
        push_pkt(&mut receiver, pkt, ms(0));
    }
    let [first2, _] = fec_frame_pair(2, false);
    push_pkt(&mut receiver, first2, ms(0));
    for pkt in fec_frame_pair(3, false) {
        assert!(push_pkt(&mut receiver, pkt, ms(1)).is_empty());
    }
    let [first4, _] = fec_frame_pair(4, false);
    push_pkt(&mut receiver, first4, ms(30));
    for pkt in fec_frame_pair(5, false) {
        assert!(push_pkt(&mut receiver, pkt, ms(31)).is_empty());
    }
    let sent_at = origin + ms(31);
    assert_eq!(feedback.take_nack(sent_at, None), Some((7, 7)));
    assert_eq!(feedback.take_nack(sent_at, None), Some((13, 13)));

    assert_eq!(
        gaps(&receiver.poll_recovery(origin + MJOLNIR_REORDER_DEQUEUE_TIMEOUT + ms(1))),
        [(7, 7)]
    );
    let pending = feedback.pending_nacks.lock().unwrap();
    assert_eq!(
        pending.iter().map(|r| (r.first, r.last)).collect::<Vec<_>>(),
        [(13, 13)]
    );
    assert_eq!(pending[0].attempts, 1, "the request was not started over");
    assert_eq!(pending[0].last_sent_at, Some(sent_at));
}

impl FecReorderBuffer {
    /// Pushes packet `index` of a stream of one-block frames of `data` + `parity` packets.
    fn push_shard(&mut self, index: u64, data: usize, parity: usize, at: Instant) -> ReorderResult {
        let frame = (index / (data + parity) as u64) as u32;
        let plaintext = build_plaintext_rtp(index as u16, FLAG_SOF, frame, &[0x55]);
        let packet = RtpPacket {
            index,
            header: RtpHeader::parse(&plaintext).unwrap(),
            plaintext,
            origin: RtpPacketOrigin::Authenticated,
        };
        let layout = FecPacketLayout {
            frame_index: frame,
            block_index: 0,
            last_block_index: 0,
            shard_index: (index % (data + parity) as u64) as usize,
            data_shards: data,
            parity_shards: parity,
        };
        self.push(packet, layout, at)
    }
}

fn gap(first_missing_index: u64, last_missing_index: u64) -> Option<NvstRecovery> {
    Some(NvstRecovery::PacketGap {
        first_missing_index,
        last_missing_index,
    })
}

#[test]
fn fec_holes_wait_from_the_packet_that_revealed_them() {
    let now = Instant::now();
    let ms = Duration::from_millis;
    let mut reorder = FecReorderBuffer::new(48);
    let indices = |result: &ReorderResult| -> Vec<u64> {
        result.ready.iter().map(|packet| packet.index).collect()
    };
    // One data and one parity packet per block; blocks 1 and 3 are lost whole.
    assert_eq!(indices(&reorder.push_shard(0, 1, 1, now)), [0]);
    assert_eq!(reorder.push_shard(4, 1, 1, now).nack, Some((2, 3)));
    let second_hole = reorder.push_shard(8, 1, 1, now + ms(10));
    assert_eq!(second_hole.later_nacks, [(6, 7)]);
    assert!(second_hole.ready.is_empty());

    let at = now + MJOLNIR_REORDER_DEQUEUE_TIMEOUT;
    let first = reorder.poll_deadline(at);
    assert_eq!(first.recovery, gap(2, 3));
    assert_eq!(indices(&first), [4]);
    let waiting = reorder.poll_deadline(at + ms(10) - Duration::from_nanos(1));
    assert_eq!(waiting.recovery, None);
    assert_eq!(waiting.nack, Some((6, 7)));
    // The second hole was revealed 10 ms after the first and ends 10 ms after it, not 52.
    let second = reorder.poll_deadline(at + ms(10));
    assert_eq!(second.recovery, gap(6, 7));
    assert_eq!(indices(&second), [8]);
    assert!(reorder.blocks.is_empty());
}

#[test]
fn a_block_that_fills_a_hole_does_not_restart_the_wait() {
    let now = Instant::now();
    let mut reorder = FecReorderBuffer::new(48);
    // Two data packets and one parity packet per block: block `n` starts at index `3n`.
    reorder.push_shard(0, 2, 1, now);
    assert_eq!(reorder.push_shard(1, 2, 1, now).ready.len(), 2);
    // Block 1 is lost whole, then one of its packets is retransmitted 40 ms later.
    reorder.push_shard(6, 2, 1, now);
    assert_eq!(reorder.push_shard(7, 2, 1, now).nack, Some((3, 5)));
    let partial = reorder.push_shard(3, 2, 1, now + Duration::from_millis(40));
    assert_eq!(partial.nack, Some((4, 4)));
    assert!(partial.recovery.is_none());
    let just_before = now + MJOLNIR_REORDER_DEQUEUE_TIMEOUT - Duration::from_nanos(1);
    assert!(reorder.poll_deadline(just_before).recovery.is_none());
    let expired = reorder.poll_deadline(now + MJOLNIR_REORDER_DEQUEUE_TIMEOUT);
    assert_eq!(expired.recovery, gap(4, 4));
    assert_eq!(expired.ready.len(), 2);
}

#[test]
fn a_stalled_block_requests_every_run_it_needs_at_once() {
    let now = Instant::now();
    let mut reorder = FecReorderBuffer::new(48);
    // Six data packets and two parity packets per block: block `n` starts at index `8n`.
    let mut push = |index| reorder.push_shard(index, 6, 2, now);
    // Block 0 keeps data 0 and 3: it is four packets short, in two separate runs.
    push(0);
    push(3);
    // Block 1 keeps data 8, 11, 12, 13 and one parity packet: one more packet completes it.
    assert_eq!(push(8).later_nacks, [(1, 2), (4, 5)]);
    for index in [11, 12, 13, 14] {
        assert!(push(index).later_nacks.is_empty());
    }
    assert_eq!(push(16).later_nacks, [(9, 10)]);
}
