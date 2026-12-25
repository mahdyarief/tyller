use super::*;

fn fill(builder: &mut ResponseBuilder, id: u32, offset: u64, bytes: &[u8]) -> Option<usize> {
    builder.push_data_with(id, bytes.len(), |buf, max| {
        let n = bytes.len().min(max);
        buf.extend_from_slice(&bytes[..n]);
        Some((offset, n))
    })
}

#[test]
fn request_round_trips_many_acknowledgements() {
    let acks = [
        Ack { id: 1, bytes: 0 },
        Ack {
            id: u32::MAX,
            bytes: u64::MAX,
        },
        Ack { id: 7, bytes: 4096 },
    ];
    let body = encode_request(0xDEAD_BEEF_0123_4567, &acks);
    assert_eq!(body.len(), REQUEST_HEADER_LEN + 3 * ACK_ENTRY_LEN);
    let decoded = decode_request(&body).unwrap();
    assert_eq!(decoded.token, 0xDEAD_BEEF_0123_4567);
    assert_eq!(decoded.acks, acks);
    assert_eq!(decode_request(&encode_request(9, &[])).unwrap().acks, []);
}

#[test]
fn malformed_requests_are_errors_and_never_panic() {
    let good = encode_request(1, &[Ack { id: 2, bytes: 3 }]);
    assert_eq!(decode_request(&[]), Err(WireError::Truncated));
    assert_eq!(decode_request(&good[..11]), Err(WireError::Truncated));
    assert_eq!(
        decode_request(&good[..good.len() - 1]),
        Err(WireError::LengthMismatch)
    );
    let mut trailing = good.clone();
    trailing.push(0);
    assert_eq!(decode_request(&trailing), Err(WireError::LengthMismatch));
    let mut huge = good.clone();
    huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode_request(&huge), Err(WireError::TooManyAcks));
    let mut over = encode_request(1, &[]);
    over[8..12].copy_from_slice(&(MAX_ACKS_PER_REQUEST as u32 + 1).to_le_bytes());
    assert_eq!(decode_request(&over), Err(WireError::TooManyAcks));
    // Exhaustively truncated and bit-flipped prefixes must fail cleanly.
    for len in 0..good.len() {
        let _ = decode_request(&good[..len]);
    }
    for byte in 0..good.len() {
        for bit in 0..8 {
            let mut flipped = good.clone();
            flipped[byte] ^= 1 << bit;
            let _ = decode_request(&flipped);
        }
    }
}

#[test]
fn frames_round_trip_in_order_across_ptys() {
    let mut builder = ResponseBuilder::new();
    assert_eq!(fill(&mut builder, 3, 0, b"hello"), Some(5));
    assert_eq!(fill(&mut builder, 4, 100, b"\x1b[31mred"), Some(8));
    assert!(builder.push_sync(4));
    assert!(builder.push_failed(5, "reader failed: \u{2603}"));
    assert!(builder.push_exit(3, -1));
    let body = builder.into_body();
    let frames = decode_frames(&body).unwrap();
    assert_eq!(
        frames,
        [
            Frame::Data {
                id: 3,
                offset: 0,
                payload: b"hello"
            },
            Frame::Data {
                id: 4,
                offset: 100,
                payload: b"\x1b[31mred"
            },
            Frame::Sync { id: 4 },
            Frame::Failed {
                id: 5,
                reason: "reader failed: \u{2603}"
            },
            Frame::Exit { id: 3, code: -1 },
        ]
    );
}

#[test]
fn truncated_or_unknown_frames_do_not_decode() {
    let mut builder = ResponseBuilder::new();
    fill(&mut builder, 1, 0, b"abc");
    let body = builder.into_body();
    for len in 1..body.len() {
        assert!(decode_frames(&body[..len]).is_err(), "prefix {len}");
    }
    let mut unknown = body.clone();
    unknown[4] = 99;
    assert_eq!(decode_frames(&unknown), Err(WireError::UnknownKind));
}

#[test]
fn data_frames_are_capped_and_split_at_the_frame_limit() {
    let mut builder = ResponseBuilder::new();
    let payload = vec![7u8; MAX_FRAME_PAYLOAD * 3];
    let mut written = 0;
    while written < payload.len() {
        let Some(n) = builder.push_data_with(1, payload.len() - written, |buf, max| {
            let n = (payload.len() - written).min(max);
            buf.extend_from_slice(&payload[written..written + n]);
            Some((written as u64, n))
        }) else {
            break;
        };
        assert!(n <= MAX_FRAME_PAYLOAD);
        written += n;
    }
    assert_eq!(written, payload.len());
    let body = builder.into_body();
    assert_eq!(decode_frames(&body).unwrap().len(), 3);
}

#[test]
fn response_never_exceeds_the_cap_and_defers_the_rest() {
    let mut builder = ResponseBuilder::new();
    let chunk = vec![1u8; MAX_FRAME_PAYLOAD];
    let mut frames = 0;
    while builder
        .push_data_with(1, chunk.len(), |buf, max| {
            buf.extend_from_slice(&chunk[..max]);
            Some((0, max))
        })
        .is_some()
    {
        frames += 1;
        assert!(builder.len() <= RESPONSE_CAP);
    }
    assert!(builder.len() <= RESPONSE_CAP - CONTROL_RESERVE);
    assert!(builder.len() > RESPONSE_CAP - CONTROL_RESERVE - 2 * MAX_FRAME_PAYLOAD);
    assert!((14..=16).contains(&frames), "{frames} frames");
    // The reserve still takes control frames, up to the hard cap.
    while builder.push_exit(2, 0) {}
    assert!(builder.len() <= RESPONSE_CAP);
    assert!(builder.len() + FRAME_HEADER_LEN + 4 > RESPONSE_CAP);
}

#[test]
fn a_take_that_yields_nothing_leaves_no_header_behind() {
    let mut builder = ResponseBuilder::new();
    assert_eq!(builder.push_data_with(1, 10, |_, _| None), None);
    assert!(builder.is_empty());
    assert_eq!(builder.push_data_with(1, 0, |_, _| Some((0, 0))), None);
    assert!(builder.is_empty());
}

#[test]
fn failure_reasons_are_truncated_on_a_character_boundary() {
    let mut builder = ResponseBuilder::new();
    let long = "\u{1F600}".repeat(200);
    assert!(builder.push_failed(1, &long));
    let body = builder.into_body();
    let Frame::Failed { reason, .. } = &decode_frames(&body).unwrap()[0] else {
        unreachable!()
    };
    assert!(reason.len() <= MAX_REASON_BYTES);
    assert!(reason.chars().all(|c| c == '\u{1F600}'));
}
