use super::*;
use std::path::Path;

fn search(test: Test) -> Request {
    Request::Search(SearchRequest {
        folder: Place {
            drive: 'C',
            serial: 0xABCD_1234,
            folder: 21 | (1 << 48),
        },
        deep: true,
        test,
    })
}

fn read(json: &str) -> io::Result<Request> {
    let mut wire = u32::try_from(json.len()).unwrap().to_le_bytes().to_vec();
    wire.extend_from_slice(json.as_bytes());
    read_request(&mut wire.as_slice())
}

#[test]
fn requests_round_trip() {
    let test = Test::All(vec![
        Test::Any(vec![Test::Word("été".into()), Test::Text("y".into()), Test::anything()]),
        Test::Like("*.pdf".into()),
        Test::Extension(vec!["jpg".into(), "png".into()]),
        Test::File,
        Test::Folder,
        Test::Size(0, u64::MAX),
        Test::Modified(i64::MIN, i64::MAX),
    ]);
    for request in [Request::Status, search(test)] {
        let mut wire = Vec::new();
        write_request(&mut wire, &request).unwrap();
        assert_eq!(read_request(&mut wire.as_slice()).unwrap(), request);
    }
}

#[test]
fn a_request_that_is_not_one_is_refused() {
    let folder = r#""folder":{"drive":"C","serial":1,"folder":5}"#;
    assert!(read(&format!(r#"{{"search":{{{folder},"deep":true,"test":"file"}}}}"#)).is_ok());
    for json in [
        "",
        "{}",
        "null",
        r#""update""#,
        r#"{"status":1}"#,
        // A condition the service doesn't know can't be passed over: the answer would be another one.
        &format!(r#"{{"search":{{{folder},"deep":true,"test":{{"owner":"me"}}}}}}"#),
        &format!(r#"{{"search":{{{folder},"deep":true,"test":"file","also":1}}}}"#),
        &format!(r#"{{"search":{{{folder},"test":"file"}}}}"#),
    ] {
        assert_eq!(read(json).unwrap_err().kind(), io::ErrorKind::InvalidData, "{json}");
    }
}

#[test]
fn a_test_nested_too_deep_is_refused_and_ends_no_thread() {
    let deep = |levels: usize| {
        format!(
            r#"{{"search":{{"folder":{{"drive":"C","serial":1,"folder":5}},"deep":true,"test":{}"file"{}}}}}"#,
            r#"{"all":["#.repeat(levels),
            "]}".repeat(levels)
        )
    };
    assert!(read(&deep(10)).is_ok());
    assert_eq!(read(&deep(20_000)).unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[test]
fn hits_and_messages_round_trip_in_frames() {
    let mut frame = vec![0; FRAME_HEAD];
    encode_hit(&mut frame, r"me\été.pdf".as_bytes(), false);
    encode_hit(&mut frame, b"Reports", true);
    // A name with an unpaired surrogate, which the disk may hold, comes over as it is.
    encode_hit(&mut frame, b"x\xED\xA0\x80", false);
    let mut wire = Vec::new();
    write_frame(&mut wire, FRAME_HITS, &mut frame).unwrap();
    write_message(&mut wire, &Message::Done { count: 3 }).unwrap();
    write_message(&mut wire, &Message::Status(Status::default())).unwrap();
    write_message(&mut wire, &Message::Reading { done: 1, total: 2 }).unwrap();
    write_message(&mut wire, &Message::Elsewhere("why".into())).unwrap();

    let mut reader = wire.as_slice();
    let (kind, payload) = read_frame(&mut reader).unwrap().unwrap();
    let hits = decode_hits(&payload).unwrap();
    assert_eq!((kind, hits.len()), (FRAME_HITS, 3));
    let pdf = Hit {
        path: r"me\été.pdf".into(),
        dir: false,
    };
    assert_eq!(hits[0], pdf);
    assert_eq!((hits[1].path.as_path(), hits[1].dir), (Path::new("Reports"), true));
    assert_eq!(
        wtf8::Wtf8Buf::from_wide(&units(&hits[2].path)).as_bytes(),
        b"x\xED\xA0\x80"
    );
    for expected in [
        Message::Done { count: 3 },
        Message::Status(Status::default()),
        Message::Reading { done: 1, total: 2 },
        Message::Elsewhere("why".into()),
    ] {
        let (kind, json) = read_frame(&mut reader).unwrap().unwrap();
        assert_eq!((kind, serde_json::from_slice(&json).unwrap()), (FRAME_JSON, expected));
    }
    assert!(read_frame(&mut reader).unwrap().is_none());
    // Every cut of the hits is refused, or is the hits before it.
    for cut in 0..payload.len() {
        assert!(decode_hits(&payload[..cut]).is_none_or(|some| some == hits[..some.len()]));
    }
}

fn units(path: &Path) -> Vec<u16> {
    std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).collect()
}

/// A frame cut short is `UnexpectedEof`, and one too long or without a kind is `InvalidData` before its payload is
/// read.
#[test]
fn frames_that_are_not_whole_are_refused() {
    let frame = |len: usize, payload: &[u8]| {
        let mut wire = u32::try_from(len).unwrap().to_le_bytes().to_vec();
        wire.push(FRAME_HITS);
        wire.extend_from_slice(payload);
        wire
    };
    let kind = |wire: &[u8]| read_frame(&mut { wire }).unwrap_err().kind();
    assert_eq!(kind(&frame(100, &[7; 10])), io::ErrorKind::UnexpectedEof);
    assert_eq!(kind(&frame(MAX_FRAME + 1, &[])), io::ErrorKind::InvalidData);
    assert_eq!(kind(&frame(0, &[])), io::ErrorKind::InvalidData);
    // Ending before a frame is the end; ending inside its head is a connection cut short.
    assert!(read_frame(&mut [0u8; 0].as_slice()).unwrap().is_none());
    assert_eq!(kind(&[9, 0]), io::ErrorKind::UnexpectedEof);
}

#[test]
fn a_frame_that_arrives_in_pieces_is_read() {
    /// A reader that gives at most two bytes per read, as a pipe may.
    struct Chunked<'a>(&'a [u8]);
    impl Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(2).min(self.0.len());
            let (taken, rest) = self.0.split_at(n);
            buf[..n].copy_from_slice(taken);
            self.0 = rest;
            Ok(n)
        }
    }
    let mut wire = Vec::new();
    write_frame(&mut wire, FRAME_HITS, &mut [7; FRAME_HEAD + 100]).unwrap();
    let (kind, payload) = read_frame(&mut Chunked(&wire)).unwrap().unwrap();
    assert_eq!((kind, payload), (FRAME_HITS, vec![7; 100]));
}

#[test]
fn what_a_reader_would_refuse_is_never_written() {
    let mut wire = Vec::new();
    let refused = io::ErrorKind::InvalidInput;
    assert_eq!(
        write_frame(&mut wire, FRAME_HITS, &mut [0; 4]).unwrap_err().kind(),
        refused
    );
    assert!(write_frame(&mut wire, FRAME_HITS, &mut []).is_err());
    let mut over = vec![0; MAX_FRAME + 5];
    assert_eq!(
        write_frame(&mut wire, FRAME_HITS, &mut over).unwrap_err().kind(),
        refused
    );
    let long = search(Test::Word("x".repeat(MAX_REQUEST)));
    assert_eq!(write_request(&mut wire, &long).unwrap_err().kind(), refused);
    assert!(wire.is_empty(), "nothing of it was written");
    // The longest ones go out and read back.
    write_frame(&mut wire, FRAME_HITS, &mut over[..MAX_FRAME + 4]).unwrap();
    assert_eq!(
        read_frame(&mut wire.as_slice()).unwrap().unwrap().1.len(),
        MAX_FRAME - 1
    );
    let mut wire = Vec::new();
    let fits = search(Test::Word("x".repeat(MAX_REQUEST - 200)));
    write_request(&mut wire, &fits).unwrap();
    assert_eq!(read_request(&mut wire.as_slice()).unwrap(), fits);
    // A length past the limit is refused before anything is read into memory for it.
    let huge = u32::MAX.to_le_bytes();
    assert_eq!(
        read_request(&mut huge.as_slice()).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}
