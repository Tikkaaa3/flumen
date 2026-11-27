//! Serves one `.ics` file on `127.0.0.1`, for `scripts/check-calendars.ps1`.
//!   ics_server <file> [port]
//! It prints `port=<n>` once it listens, reads the file again for every
//! request, so a check can change it, and answers 304 when the ETag the
//! request sends still matches. It runs until it is stopped.

use std::io::{Read, Write};
use std::net::TcpListener;

fn main() {
    let mut args = std::env::args().skip(1);
    let file = args.next().expect("ics_server <file> [port]");
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("listen on 127.0.0.1");
    println!("port={}", listener.local_addr().unwrap().port());
    std::io::stdout().flush().unwrap();
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else {
            continue;
        };
        let mut buffer = [0u8; 8192];
        let n = stream.read(&mut buffer).unwrap_or(0);
        let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
        let body = std::fs::read(&file).unwrap_or_default();
        let etag = format!("\"{:08x}\"", crc(&body));
        let matched = request.lines().any(|line| {
            line.to_ascii_lowercase().starts_with("if-none-match:") && line.contains(&etag)
        });
        let head = if matched {
            format!(
                "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
        } else {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/calendar; charset=utf-8\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
        };
        let _ = stream.write_all(head.as_bytes());
        if !matched {
            let _ = stream.write_all(&body);
        }
        println!(
            "served status={} bytes={}",
            if matched { 304 } else { 200 },
            body.len()
        );
        let _ = std::io::stdout().flush();
    }
}

/// A small checksum of the file, as its ETag.
fn crc(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    for b in bytes {
        hash = (hash ^ u32::from(*b)).wrapping_mul(16_777_619);
    }
    hash
}
