//! LSP base protocol framing: `Content-Length` headers, a blank line, then the JSON body.

use std::io::{self, BufRead};

/// One framed message: its exact bytes (headers included), for forwarding unchanged, and its body.
pub struct Frame {
    pub raw: Vec<u8>,
    pub body: Vec<u8>,
}

/// Reads the next frame, or `None` at a clean end of input.
pub fn read(r: &mut impl BufRead) -> io::Result<Option<Frame>> {
    let mut raw = Vec::new();
    let mut len = None;
    loop {
        let start = raw.len();
        let n = r.read_until(b'\n', &mut raw)?;
        if n == 0 {
            return if raw.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "input ended inside headers",
                ))
            };
        }
        let line = String::from_utf8_lossy(&raw[start..]);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            len = Some(value.trim().parse::<usize>().map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("bad Content-Length: {e}"),
                )
            })?);
        }
    }
    let len = len.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "frame without Content-Length")
    })?;
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    raw.extend_from_slice(&body);
    Ok(Some(Frame { raw, body }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_consecutive_frames_and_keeps_their_bytes() -> io::Result<()> {
        let input =
            b"Content-Length: 2\r\n\r\n{}Content-Type: x\r\ncontent-length: 4\r\n\r\nnull".to_vec();
        let mut r = io::Cursor::new(input);
        let a = read(&mut r)?.ok_or_else(|| io::Error::other("first frame missing"))?;
        assert_eq!(a.body, b"{}");
        assert_eq!(a.raw, b"Content-Length: 2\r\n\r\n{}");
        let b = read(&mut r)?.ok_or_else(|| io::Error::other("second frame missing"))?;
        assert_eq!(b.body, b"null");
        assert_eq!(b.raw, b"Content-Type: x\r\ncontent-length: 4\r\n\r\nnull");
        assert!(read(&mut r)?.is_none());
        Ok(())
    }

    #[test]
    fn a_truncated_frame_is_an_error() {
        let mut r = io::Cursor::new(b"Content-Length: 10\r\n\r\n{}".to_vec());
        assert!(read(&mut r).is_err());
        let mut r = io::Cursor::new(b"Content-Length: 2\r\n".to_vec());
        assert!(read(&mut r).is_err());
    }
}
