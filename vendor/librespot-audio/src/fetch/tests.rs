use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Instant,
};

use librespot_core::SessionConfig;

use super::*;

const SIZE: usize = 600 * 1024;

fn byte(at: usize) -> u8 {
    (at % 251) as u8
}

/// Answers requests for parts of a made-up file. Request number `quiet` gets a third of its
/// answer and then nothing, and number `refused` gets an error.
fn serve(quiet: usize, refused: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let number = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let number = number.clone();
            thread::spawn(move || answer(stream, &number, quiet, refused));
        }
    });
    url
}

fn answer(mut stream: TcpStream, number: &AtomicUsize, quiet: usize, refused: usize) {
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
    let (mut from, mut to) = (0, 0);
    while let Some(Ok(line)) = lines.next() {
        if let Some(range) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            let (start, end) = range.split_once('-').unwrap();
            from = start.parse().unwrap();
            to = end.parse::<usize>().unwrap().min(SIZE - 1);
        }
        if !line.is_empty() {
            continue;
        }
        let n = number.fetch_add(1, Ordering::AcqRel);
        if n == refused {
            let _ = stream.write_all(b"HTTP/1.1 503 No\r\ncontent-length: 0\r\n\r\n");
            continue;
        }
        let body: Vec<u8> = (from..=to).map(byte).collect();
        let head = format!(
            "HTTP/1.1 206 Part\r\ncontent-length: {}\r\ncontent-range: bytes {from}-{to}/{SIZE}\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        if n == quiet {
            let _ = stream.write_all(&body[..body.len() / 3]);
            thread::sleep(Duration::from_secs(60));
            return;
        }
        let _ = stream.write_all(&body);
    }
}

async fn open(session: &Session, url: String) -> AudioFileStreaming {
    let (complete_tx, _) = oneshot::channel();
    AudioFileStreaming::open_url(session.clone(), &[url.as_str()], complete_tx, 40 * 1024)
        .await
        .unwrap()
}

/// One of the requests goes quiet and one is refused. The file still gets there by itself,
/// also with nobody reading it. Before, the first one blocked it for good.
#[test]
fn a_request_that_goes_quiet_is_made_again() {
    let _ = AudioFetchParams::set(AudioFetchParams {
        request_timeout: Duration::from_millis(400),
        retry_pause: Duration::from_millis(20),
        ..Default::default()
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let session = Session::new(SessionConfig::default(), None);
        for (quiet, refused) in [(1, 2), (2, 1), (0, 3)] {
            let file = open(&session, serve(quiet, refused)).await;
            let loader = AudioFile::Streaming(file);
            let controller = loader.get_stream_loader_controller().unwrap();
            controller.set_stream_mode();
            controller.ask(0, 1);
            let begin = Instant::now();
            while !controller.range_to_end_available() {
                assert!(begin.elapsed() < Duration::from_secs(20), "it stands still");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let read = tokio::task::spawn_blocking(move || {
                let mut all = Vec::new();
                let mut file = loader;
                file.read_to_end(&mut all).map(|_| all)
            });
            let read = read.await.unwrap().unwrap();
            assert_eq!(read.len(), SIZE);
            assert!(read.iter().enumerate().all(|(at, b)| *b == byte(at)));
        }
    });
}

/// What came is seen before the whole request is there, and only what is asked for comes.
#[test]
fn the_first_bytes_are_seen_at_once() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let session = Session::new(SessionConfig::default(), None);
        let file = AudioFile::Streaming(open(&session, serve(1, usize::MAX)).await);
        let controller = file.get_stream_loader_controller().unwrap();
        controller.ask(0, SIZE - 100_000);
        let begin = Instant::now();
        while controller.available_from(0) < 200 * 1024 {
            assert!(begin.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(controller.available_from(0) < SIZE - 100_000);
        assert_eq!(controller.available_from(SIZE - 10), 0);
    });
}
