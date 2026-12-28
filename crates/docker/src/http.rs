//! Just enough HTTP for Docker: one request for each connection, all of the answer at once.

use std::io::{self, BufRead, BufReader, Read, Write};

use serde::Deserialize;

use crate::{Error, Result};

/// A connection in both directions.
pub trait Stream: Read + Write + Send {}

impl<T: Read + Write + Send> Stream for T {}

/// Sends a request without a body. Any answer but success is an error.
pub fn request(mut stream: Box<dyn Stream>, method: &str, path: &str) -> Result<Vec<u8>> {
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: docker\r\nUser-Agent: grf\r\n\
         Connection: close\r\nContent-Length: 0\r\n\r\n"
    )?;
    stream.flush()?;
    let (status, body) = answer(&mut BufReader::new(stream))?;
    if (200..300).contains(&status) {
        return Ok(body);
    }
    #[derive(Deserialize)]
    struct Problem {
        message: String,
    }
    let message = match serde_json::from_slice::<Problem>(&body) {
        Ok(problem) => problem.message,
        Err(_) => String::from_utf8_lossy(&body).trim().to_owned(),
    };
    Err(Error::Refused { status, message })
}

fn answer(stream: &mut impl BufRead) -> Result<(u16, Vec<u8>)> {
    let status_line = line(stream)?;
    let status = status_line
        .strip_prefix("HTTP/1.")
        .and_then(|rest| rest.split(' ').nth(1)?.parse().ok())
        .ok_or_else(|| Error::Unexpected("not HTTP".to_owned()))?;
    let mut length = None;
    let mut is_chunked = false;
    loop {
        let header = line(stream)?;
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else { continue };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse().map_err(|_| Error::Unexpected("bad length".to_owned()))?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            is_chunked = value.eq_ignore_ascii_case("chunked");
        }
    }
    let mut body = Vec::new();
    if status == 204 {
        return Ok((status, body));
    }
    if is_chunked {
        loop {
            let size = line(stream)?;
            let size = size.split(';').next().unwrap_or_default().trim();
            let size = u64::from_str_radix(size, 16)
                .map_err(|_| Error::Unexpected("bad chunk".to_owned()))?;
            if size == 0 {
                break;
            }
            read_exactly(stream, size, &mut body)?;
            line(stream)?;
        }
    } else if let Some(length) = length {
        read_exactly(stream, length, &mut body)?;
    } else {
        stream.read_to_end(&mut body)?;
    }
    Ok((status, body))
}

/// Grows with what arrives, so a wrong size alone cannot use up the memory.
fn read_exactly(stream: &mut impl BufRead, size: u64, out: &mut Vec<u8>) -> io::Result<()> {
    match stream.take(size).read_to_end(out)? as u64 == size {
        true => Ok(()),
        false => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}

fn line(stream: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    stream.read_line(&mut line)?;
    // Also at the end of the stream, or a cut answer would look complete.
    let Some(text) = line.strip_suffix('\n') else {
        return Err(io::ErrorKind::UnexpectedEof.into());
    };
    Ok(text.trim_end_matches('\r').to_owned())
}

/// Makes a name fit into a path. Slashes and colons are part of image names.
pub fn escape(name: &str) -> String {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-._~/:@".contains(&byte);
    name.bytes()
        .map(|byte| match is_plain(byte) {
            true => char::from(byte).to_string(),
            false => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<(u16, Vec<u8>)> {
        answer(&mut text.as_bytes())
    }

    #[test]
    fn every_kind_of_body_is_read() {
        let body = |text: &str| String::from_utf8(read(text).unwrap().1).unwrap();
        assert_eq!(body("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}rest"), "{}");
        let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\nA;x\r\n0123456789\r\n0\r\n\r\n";
        assert_eq!(body(chunked), "abc0123456789");
        assert_eq!(body("HTTP/1.0 200 OK\r\n\r\nto the end"), "to the end");
        assert_eq!(read("HTTP/1.1 204 No Content\r\n\r\n").unwrap(), (204, vec![]));
    }

    #[test]
    fn cut_or_foreign_answers_are_errors() {
        for text in [
            "",
            "HTTP/1.1 200 OK\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nabc",
            "HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nabc",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
            "SSH-2.0-OpenSSH\r\n\r\n",
        ] {
            assert!(read(text).is_err(), "{text}");
        }
    }

    #[test]
    fn names_cannot_change_the_request() {
        assert_eq!(escape("host:5000/a/b:1.0"), "host:5000/a/b:1.0");
        assert_eq!(escape("a?force=1 b\r\n%"), "a%3Fforce%3D1%20b%0D%0A%25");
    }
}
